//! A cache of files on disk, addressed by content key. An entry carries a
//! header with its length and a checksum; anything that does not check out is
//! treated as absent and removed, so a torn write or a stale file can cost a
//! rebuild but never a wrong answer.
//!
//! The folder name carries what the contents depend on (adapter and driver,
//! for compiled pipelines), so a driver update starts from an empty cache
//! without any explicit invalidation step.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use crate::hash::checksum;

const MAGIC: &[u8; 8] = b"ORIONC1\0";
const HEADER: usize = 24;

#[derive(Debug, Default)]
pub struct DiskCache {
    dir: Option<PathBuf>,
    hits: AtomicU64,
    misses: AtomicU64,
    rejected: AtomicU64,
    stored: AtomicU64,
    bytes_read: AtomicU64,
    bytes_written: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    /// Entries found damaged or foreign, removed and rebuilt.
    pub rejected: u64,
    pub stored: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
}

fn key_is_safe(key: &str) -> bool {
    !key.is_empty() && key.len() <= 96 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl DiskCache {
    /// A cache in `dir`, created on first write. `None` keeps nothing.
    pub fn new(dir: Option<&Path>) -> Self {
        Self { dir: dir.map(Path::to_owned), ..Default::default() }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    fn path(&self, kind: &str, key: &str) -> Option<PathBuf> {
        (key_is_safe(kind) && key_is_safe(key)).then(|| self.dir.as_ref().map(|d| d.join(format!("{kind}-{key}.bin")))).flatten()
    }

    pub fn get(&self, kind: &str, key: &str) -> Option<Vec<u8>> {
        let path = self.path(kind, key)?;
        let Ok(data) = fs::read(&path) else {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        let sound = data.len() >= HEADER
            && &data[..8] == MAGIC
            && u64::from_le_bytes(data[8..16].try_into().expect("eight bytes")) == (data.len() - HEADER) as u64
            && u64::from_le_bytes(data[16..24].try_into().expect("eight bytes")) == checksum(&data[HEADER..]);
        if !sound {
            self.rejected.fetch_add(1, Ordering::Relaxed);
            let _ = fs::remove_file(&path);
            return None;
        }
        self.hits.fetch_add(1, Ordering::Relaxed);
        self.bytes_read.fetch_add(data.len() as u64, Ordering::Relaxed);
        Some(data[HEADER..].to_vec())
    }

    /// Stores an entry. A failure to write is not an error for the caller: the
    /// cache is an optimisation.
    pub fn put(&self, kind: &str, key: &str, payload: &[u8]) -> bool {
        let Some(path) = self.path(kind, key) else { return false };
        let Some(dir) = path.parent() else { return false };
        let temporary = path.with_extension(format!("tmp{}", std::process::id()));
        let written = fs::create_dir_all(dir).is_ok()
            && fs::File::create(&temporary)
                .and_then(|mut file| {
                    file.write_all(MAGIC)?;
                    file.write_all(&(payload.len() as u64).to_le_bytes())?;
                    file.write_all(&checksum(payload).to_le_bytes())?;
                    file.write_all(payload)?;
                    file.sync_data()
                })
                .is_ok()
            // The entry appears whole or not at all.
            && fs::rename(&temporary, &path).is_ok();
        if written {
            self.stored.fetch_add(1, Ordering::Relaxed);
            self.bytes_written.fetch_add((payload.len() + HEADER) as u64, Ordering::Relaxed);
        } else {
            let _ = fs::remove_file(&temporary);
        }
        written
    }

    /// Drops an entry the consumer found unusable (a blob the driver refused).
    pub fn reject(&self, kind: &str, key: &str) {
        if let Some(path) = self.path(kind, key) {
            let _ = fs::remove_file(path);
            self.rejected.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            rejected: self.rejected.load(Ordering::Relaxed),
            stored: self.stored.load(Ordering::Relaxed),
            bytes_read: self.bytes_read.load(Ordering::Relaxed),
            bytes_written: self.bytes_written.load(Ordering::Relaxed),
        }
    }
}

/// A folder name made of the given parts, safe on any file system.
pub fn scope_name(parts: &[&str]) -> String {
    let mut name = String::new();
    for part in parts {
        if !name.is_empty() {
            name.push('_');
        }
        name.extend(part.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '-' }));
    }
    name.truncate(120);
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orion-cache-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn an_entry_comes_back_exactly_and_damage_reads_as_absent() {
        let dir = scratch("roundtrip");
        let cache = DiskCache::new(Some(&dir));
        assert_eq!(cache.get("blob", "k1"), None);
        assert!(cache.put("blob", "k1", b"payload"));
        assert_eq!(cache.get("blob", "k1").as_deref(), Some(&b"payload"[..]));

        let path = dir.join("blob-k1.bin");
        let mut data = fs::read(&path).unwrap();
        *data.last_mut().unwrap() ^= 1;
        fs::write(&path, &data).unwrap();
        assert_eq!(cache.get("blob", "k1"), None);
        assert!(!path.exists(), "a damaged entry is removed");

        fs::write(&path, b"short").unwrap();
        assert_eq!(cache.get("blob", "k1"), None);
        let stats = cache.stats();
        assert_eq!((stats.hits, stats.misses, stats.rejected, stats.stored), (1, 1, 2, 1));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keys_cannot_name_a_path_and_no_folder_means_no_cache() {
        let dir = scratch("keys");
        let cache = DiskCache::new(Some(&dir));
        assert!(!cache.put("blob", "../escape", b"x"));
        assert!(!cache.put("a/b", "k", b"x"));
        assert!(!dir.exists());
        let none = DiskCache::new(None);
        assert!(!none.put("blob", "k", b"x"));
        assert_eq!(none.get("blob", "k"), None);
        assert_eq!(scope_name(&["AMD Radeon RX 7600", "32.0.1/2"]), "AMD-Radeon-RX-7600_32.0.1-2");
    }
}
