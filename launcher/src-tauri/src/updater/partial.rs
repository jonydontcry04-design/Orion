//! The update archive on its way down. It is kept on disk under the checksum
//! it has to match, so a lost connection or a closed launcher costs only what
//! had not arrived yet. Nothing here is trusted until the whole file, read back
//! from disk, matches that checksum.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};

use super::MAX_RELEASE_ZIP;

/// Attempts in a row that may bring nothing before giving up.
const FRUITLESS: u32 = 4;

/// What the server answered to "from this byte on".
pub(super) struct Reply<R> {
    pub status: u16,
    /// `Content-Range`, only on a 206.
    pub range: Option<String>,
    pub length: Option<u64>,
    pub body: R,
}

pub(super) struct Partial {
    file: File,
    path: PathBuf,
}

fn is_checksum(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `bytes 100-199/200` as (first byte, whole size).
fn parse_range(value: &str) -> Option<(u64, Option<u64>)> {
    let (span, whole) = value.trim().strip_prefix("bytes ")?.split_once('/')?;
    let first = span.split_once('-')?.0.parse().ok()?;
    match whole {
        "*" => Some((first, None)),
        size => Some((first, Some(size.parse().ok()?))),
    }
}

impl Partial {
    /// Opens what is already here for this archive, and drops the leftovers of
    /// any other one.
    pub(super) fn open(dir: &Path, sha256: &str) -> Result<Self> {
        ensure!(is_checksum(sha256), "Invalid update checksum");
        fs::create_dir_all(dir).with_context(|| format!("Creating {}", dir.display()))?;
        let name = format!("{}.part", sha256.to_ascii_lowercase());
        for entry in fs::read_dir(dir)?.flatten() {
            let other = entry.file_name();
            let Some(stem) = other.to_str().and_then(|n| n.strip_suffix(".part")) else { continue };
            if is_checksum(stem) && other != *name && entry.file_type().is_ok_and(|t| t.is_file()) {
                let _ = fs::remove_file(entry.path());
            }
        }
        let path = dir.join(name);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            ensure!(meta.is_file(), "{} is not a regular file", path.display());
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("Opening {}", path.display()))?;
        file.try_lock().context("Another Orion window is already downloading this update")?;
        Ok(Self { file, path })
    }

    fn restart(&mut self) -> Result<()> {
        self.file.set_len(0).context("Clearing the partial update")
    }

    /// Brings the rest of the archive and checks it whole.
    pub(super) fn fetch<R: Read>(
        &mut self,
        sha256: &str,
        size: Option<u64>,
        mut ask: impl FnMut(u64) -> Result<Reply<R>>,
        mut progress: impl FnMut(u64, Option<u64>),
        mut wait: impl FnMut(Duration),
    ) -> Result<()> {
        ensure!(size.is_none_or(|n| n <= MAX_RELEASE_ZIP), "Update archive exceeds size limit");
        let mut total = size;
        let mut have = self.file.metadata()?.len();
        if have > total.unwrap_or(MAX_RELEASE_ZIP) {
            self.restart()?;
            have = 0;
        }
        let mut fruitless = 0;
        // Without a published size only a finished answer says it is complete.
        let mut finished = total == Some(have) && have > 0;
        while !finished {
            let before = have;
            let failure = match self.piece(&mut have, &mut total, size, &mut ask, &mut progress)? {
                None => {
                    finished = true;
                    continue;
                }
                Some(failure) => failure,
            };
            fruitless = if have > before { 0 } else { fruitless + 1 };
            if fruitless >= FRUITLESS {
                return Err(failure.context(
                    "The download was interrupted. What already arrived is kept, so trying again continues from there",
                ));
            }
            wait(Duration::from_secs(1 << fruitless));
        }
        self.verify(sha256)
    }

    /// One request. `Ok(Some)` is an interruption worth another attempt.
    fn piece<R: Read>(
        &mut self,
        have: &mut u64,
        total: &mut Option<u64>,
        size: Option<u64>,
        ask: &mut impl FnMut(u64) -> Result<Reply<R>>,
        progress: &mut impl FnMut(u64, Option<u64>),
    ) -> Result<Option<anyhow::Error>> {
        let mut reply = match ask(*have) {
            Ok(reply) => reply,
            Err(error) => return Ok(Some(error)),
        };
        match reply.status {
            206 => {
                let range = reply.range.as_deref().and_then(parse_range);
                let Some((first, whole)) = range.filter(|(first, _)| *first == *have) else {
                    self.restart()?;
                    *have = 0;
                    return Ok(Some(anyhow::anyhow!("The server answered with a different part of the update")));
                };
                debug_assert_eq!(first, *have);
                *total = size.or(whole);
            }
            // The whole file again: the server does not continue downloads.
            200 => {
                self.restart()?;
                *have = 0;
                *total = size.or(reply.length);
            }
            416 => {
                self.restart()?;
                *have = 0;
                return Ok(Some(anyhow::anyhow!("The server has no such part of the update")));
            }
            status @ (408 | 429 | 500..=599) => {
                return Ok(Some(anyhow::anyhow!("Update download returned HTTP {status}")));
            }
            status => bail!("Update download returned HTTP {status}"),
        }
        let limit = total.unwrap_or(MAX_RELEASE_ZIP);
        ensure!(limit <= MAX_RELEASE_ZIP, "Update archive exceeds size limit");
        self.file.seek(SeekFrom::Start(*have))?;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let n = match reply.body.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Ok(Some(anyhow::Error::new(e).context("Reading update archive"))),
            };
            if *have + n as u64 > limit {
                self.restart()?;
                bail!("Release size differs from the published metadata");
            }
            self.file.write_all(&buffer[..n]).context("Writing update archive")?;
            *have += n as u64;
            progress(*have, *total);
        }
        if total.is_some_and(|n| *have < n) {
            return Ok(Some(anyhow::anyhow!("The connection closed before the update was complete")));
        }
        Ok(None)
    }

    /// Reads the archive back from disk: earlier pieces may be days old.
    fn verify(&mut self, sha256: &str) -> Result<()> {
        self.file.sync_all().context("Saving update archive")?;
        self.file.seek(SeekFrom::Start(0))?;
        let mut hasher = Sha256::new();
        std::io::copy(&mut self.file, &mut hasher).context("Reading update archive")?;
        if let Err(error) = super::verify_checksum(hasher, sha256) {
            self.restart()?;
            return Err(error);
        }
        self.file.seek(SeekFrom::Start(0))?;
        Ok(())
    }

    /// The same open file from its start. Readers share one position, so they
    /// go one after another.
    pub(super) fn reader(&self) -> Result<File> {
        let mut file = self.file.try_clone().context("Reopening downloaded update archive")?;
        file.seek(SeekFrom::Start(0))?;
        Ok(file)
    }

    /// Removes the archive once it has been unpacked.
    pub(super) fn discard(self) {
        let Self { file, path } = self;
        drop(file);
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    fn sha(data: &[u8]) -> String {
        format!("{:x}", Sha256::digest(data))
    }

    fn archive() -> Vec<u8> {
        (0..300_000u32).map(|i| (i * 31 >> 3) as u8).collect()
    }

    /// Hands over `data` and then ends as told.
    struct Body {
        data: Vec<u8>,
        at: usize,
        end: Option<ErrorKind>,
    }

    impl Read for Body {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let n = out.len().min(self.data.len() - self.at);
            if n == 0 && let Some(kind) = self.end {
                return Err(Error::from(kind));
            }
            out[..n].copy_from_slice(&self.data[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
    }

    fn part(all: &[u8], from: u64, to: usize, end: Option<ErrorKind>) -> Reply<Body> {
        Reply {
            status: 206,
            range: Some(format!("bytes {from}-{}/{}", all.len() - 1, all.len())),
            length: Some(all.len() as u64 - from),
            body: Body { data: all[from as usize..to].to_vec(), at: 0, end },
        }
    }

    fn whole(all: &[u8], to: usize, end: Option<ErrorKind>) -> Reply<Body> {
        Reply {
            status: 200,
            range: None,
            length: Some(all.len() as u64),
            body: Body { data: all[..to].to_vec(), at: 0, end },
        }
    }

    fn content(partial: &Partial) -> Vec<u8> {
        let mut out = Vec::new();
        partial.reader().unwrap().read_to_end(&mut out).unwrap();
        out
    }

    #[test]
    fn a_dropped_connection_continues_where_it_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let all = archive();
        for end in [Some(ErrorKind::ConnectionReset), Some(ErrorKind::TimedOut), None] {
            let mut partial = Partial::open(dir.path(), &sha(&all)).unwrap();
            partial.restart().unwrap();
            let mut asked = Vec::new();
            partial
                .fetch(&sha(&all), Some(all.len() as u64), |from| {
                    asked.push(from);
                    Ok(if from == 0 { whole(&all, 100_000, end) } else { part(&all, from, all.len(), None) })
                }, |_, _| {}, |_| {})
                .unwrap();
            assert_eq!(asked, [0, 100_000]);
            assert_eq!(content(&partial), all);
        }
    }

    #[test]
    fn a_later_start_reuses_what_an_earlier_one_left() {
        let dir = tempfile::tempdir().unwrap();
        let all = archive();
        let mut partial = Partial::open(dir.path(), &sha(&all)).unwrap();
        let error = partial
            .fetch(&sha(&all), Some(all.len() as u64), |from| {
                if from == 0 { Ok(whole(&all, 70_000, Some(ErrorKind::ConnectionReset))) } else { bail!("no network") }
            }, |_, _| {}, |_| {})
            .unwrap_err();
        assert!(format!("{error:#}").contains("no network"), "{error:#}");
        drop(partial);

        let mut partial = Partial::open(dir.path(), &sha(&all)).unwrap();
        let mut asked = Vec::new();
        let mut seen = Vec::new();
        partial
            .fetch(&sha(&all), Some(all.len() as u64), |from| {
                asked.push(from);
                Ok(part(&all, from, all.len(), None))
            }, |have, total| seen.push((have, total)), |_| {})
            .unwrap();
        assert_eq!(asked, [70_000]);
        assert!(seen.iter().all(|(have, total)| *have > 70_000 && *total == Some(300_000)));
        assert_eq!(content(&partial), all);
        partial.discard();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_complete_archive_is_checked_without_asking_again() {
        let dir = tempfile::tempdir().unwrap();
        let all = archive();
        fs::write(dir.path().join(format!("{}.part", sha(&all))), &all).unwrap();
        let mut partial = Partial::open(dir.path(), &sha(&all)).unwrap();
        partial
            .fetch(&sha(&all), Some(all.len() as u64), |_| -> Result<Reply<Body>> { panic!("asked again") }, |_, _| {}, |_| {})
            .unwrap();
    }

    #[test]
    fn a_damaged_piece_is_refused_and_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let all = archive();
        fs::write(dir.path().join(format!("{}.part", sha(&all))), vec![7u8; 50_000]).unwrap();
        let mut partial = Partial::open(dir.path(), &sha(&all)).unwrap();
        let run = |partial: &mut Partial| {
            partial.fetch(&sha(&all), Some(all.len() as u64), |from| {
                Ok(if from == 0 { whole(&all, all.len(), None) } else { part(&all, from, all.len(), None) })
            }, |_, _| {}, |_| {})
        };
        let error = run(&mut partial).unwrap_err();
        assert!(error.to_string().contains("SHA-256 mismatch"), "{error:#}");
        assert_eq!(content(&partial), b"");
        run(&mut partial).unwrap();
        assert_eq!(content(&partial), all);
    }

    #[test]
    fn a_server_that_cannot_continue_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        let all = archive();
        // The whole file, a part nobody asked for, and "no such part".
        for first in 0..3 {
            fs::write(dir.path().join(format!("{}.part", sha(&all))), &all[..90_000]).unwrap();
            let mut partial = Partial::open(dir.path(), &sha(&all)).unwrap();
            let mut calls = 0;
            partial
                .fetch(&sha(&all), Some(all.len() as u64), |_| {
                    calls += 1;
                    Ok(match (calls, first) {
                        (1, 1) => part(&all, 5, all.len(), None),
                        (1, 2) => Reply { status: 416, ..whole(&all, 0, None) },
                        _ => whole(&all, all.len(), None),
                    })
                }, |_, _| {}, |_| {})
                .unwrap();
            assert_eq!(content(&partial), all);
        }
    }

    #[test]
    fn it_gives_up_only_after_attempts_that_bring_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let all = archive();
        let mut partial = Partial::open(dir.path(), &sha(&all)).unwrap();
        let (mut calls, mut waits) = (0, Vec::new());
        partial
            .fetch(&sha(&all), Some(all.len() as u64), |_| -> Result<Reply<Body>> { calls += 1; bail!("offline") }, |_, _| {}, |t| waits.push(t.as_secs()))
            .unwrap_err();
        assert_eq!((calls, waits), (4, vec![2, 4, 8]));
        // Many short connections still get there.
        let mut calls = 0;
        partial
            .fetch(&sha(&all), Some(all.len() as u64), |from| {
                calls += 1;
                let to = (from as usize + 20_000).min(all.len());
                Ok(if from == 0 { whole(&all, to, None) } else { part(&all, from, to, None) })
            }, |_, _| {}, |_| {})
            .unwrap();
        assert_eq!(calls, 15);
    }

    #[test]
    fn refusals_and_oversized_answers_stop_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let all = archive();
        let mut partial = Partial::open(dir.path(), &sha(&all)).unwrap();
        for status in [403, 404] {
            let mut calls = 0;
            let error = partial
                .fetch(&sha(&all), Some(all.len() as u64), |_| { calls += 1; Ok(Reply { status, ..whole(&all, 0, None) }) }, |_, _| {}, |_| {})
                .unwrap_err();
            assert_eq!(calls, 1);
            assert!(error.to_string().contains(&status.to_string()));
        }
        let error = partial
            .fetch(&sha(&all), Some(1000), |_| Ok(whole(&all, all.len(), None)), |_, _| {}, |_| {})
            .unwrap_err();
        assert!(error.to_string().contains("size differs"), "{error:#}");
        assert_eq!(content(&partial), b"");
        assert!(partial.fetch(&sha(&all), Some(MAX_RELEASE_ZIP + 1), |_| Ok(whole(&all, 0, None)), |_, _| {}, |_| {}).is_err());
    }

    #[test]
    fn only_our_own_leftovers_are_removed_and_two_windows_do_not_share_one() {
        let dir = tempfile::tempdir().unwrap();
        let old = format!("{}.part", sha(b"old release"));
        for name in [old.as_str(), "notes.part", "saves.zip"] {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        let partial = Partial::open(dir.path(), &sha(b"new release")).unwrap();
        assert!(!dir.path().join(&old).exists());
        assert!(dir.path().join("notes.part").exists() && dir.path().join("saves.zip").exists());
        assert!(Partial::open(dir.path(), &sha(b"new release")).is_err());
        drop(partial);
        assert!(Partial::open(dir.path(), "../../saves").is_err());
    }

    #[test]
    fn content_range_is_read_strictly() {
        assert_eq!(parse_range("bytes 100-199/200"), Some((100, Some(200))));
        assert_eq!(parse_range("bytes 0-9/*"), Some((0, None)));
        for bad in ["", "bytes */200", "items 0-9/10", "bytes 5/10", "bytes a-9/10", "bytes 0-9/x"] {
            assert_eq!(parse_range(bad), None, "{bad}");
        }
    }
}
