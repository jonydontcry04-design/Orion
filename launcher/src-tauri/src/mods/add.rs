//! Adds a mod from a file the player chose: a `.dll`, an `.asi`, or a ZIP with them.
//!
//! What is added is off until the player turns it on, never replaces a file,
//! and is written whole or not at all: everything is unpacked in a folder of
//! its own inside the mods folder and then moved out of it, name by name.

use std::io::{Seek, Write};

use super::*;

/// The most one archive may unpack to, and the most entries it may have.
const MOST_BYTES: u64 = 1 << 30;
const MOST_ENTRIES: usize = 5_000;
/// Files beside a mod that it reads its settings from.
const SETTINGS: [&str; 4] = ["ini", "json", "toml", "cfg"];

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Added {
    /// The mods, by name. Off.
    pub mods: Vec<String>,
    /// Their settings files.
    pub settings: Vec<String>,
    /// What else the archive had, which is not copied.
    pub left_out: usize,
}

fn is_settings(name: &str) -> bool {
    SETTINGS.iter().any(|ext| ext_is(name, ext))
}

fn checked_mod_name(name: &str) -> Result<()> {
    ensure!(safe_name(name), "The archive has a file with an unsafe name");
    ensure!(!runtime_file(name), "This file belongs to the core or to Windows, not to a mod: {name}");
    Ok(())
}

/// The folder and the name of an archive's entry, `None` for a folder. Paths
/// that leave the archive are refused.
fn split(entry: &str) -> Result<Option<(String, String)>> {
    let entry = entry.replace('\\', "/");
    if entry.ends_with('/') {
        return Ok(None);
    }
    let mut parts: Vec<&str> = entry.split('/').collect();
    ensure!(parts.iter().all(|part| safe_name(part)), "The archive has a file with an unsafe name");
    let name = parts.pop().context("The archive has a file with an unsafe name")?.to_owned();
    Ok(Some((parts.join("/").to_lowercase(), name)))
}

/// Copies at most what is `left`, counted by what comes out rather than by
/// what the archive says.
fn copy(mut from: impl Read, to: &Path, left: &mut u64) -> Result<()> {
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    let copied = io::copy(&mut from.by_ref().take(*left + 1), &mut file)?;
    ensure!(copied <= *left, "The archive is too large");
    *left -= copied;
    file.flush()?;
    Ok(())
}

/// Unpacks into `staging` the mods of an archive and the settings beside them.
fn unpack(archive: impl Read + Seek, staging: &Path) -> Result<Added> {
    let mut zip = zip::ZipArchive::new(archive).context("Could not read the archive")?;
    ensure!(zip.len() <= MOST_ENTRIES, "The archive is too large");
    let mut files = Vec::new();
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index)?;
        if let Some((folder, name)) = split(&entry.name()?)? {
            files.push((index, folder, name));
        }
    }
    let mut folders = files.iter().filter(|(_, _, name)| native_kind(name).is_some()).map(|(_, folder, _)| folder);
    let home = folders.next().context("The archive has no .dll or .asi mod")?.clone();
    ensure!(
        folders.all(|folder| *folder == home),
        "The archive has mods in several folders. Unpack it and choose the file you want."
    );
    let (mut added, mut left) = (Added::default(), MOST_BYTES);
    for (index, folder, name) in files {
        let native = native_kind(&name).is_some();
        if folder != home || !(native || is_settings(&name)) {
            added.left_out += 1;
            continue;
        }
        checked_mod_name(&name)?;
        copy(zip.by_index(index)?, &staging.join(&name), &mut left)?;
        if native { added.mods.push(name) } else { added.settings.push(name) }
    }
    Ok(added)
}

pub fn add(config: &Config, chosen: &Path) -> Result<Added> {
    let name = chosen.file_name().and_then(|name| name.to_str()).context("Choose a .dll, .asi or .zip file")?;
    ensure!(metadata(chosen)?.is_some_and(|meta| meta.is_file()), "Choose a .dll, .asi or .zip file");
    let folder = open_target(config, "default")?;
    ensure!(chosen.parent() != Some(folder.as_path()), "This file is in the mods folder already");
    // On the same drive, so that what is ready is moved and not copied. A scan skips folders.
    let staging = tempfile::Builder::new().prefix(".adding-").tempdir_in(&folder)?;
    let source = fs::File::open(chosen).with_context(|| format!("Opening {}", chosen.display()))?;
    let added = if ext_is(name, "zip") {
        unpack(source, staging.path())?
    } else {
        ensure!(native_kind(name).is_some(), "Choose a .dll, .asi or .zip file");
        checked_mod_name(name)?;
        copy(source, &staging.path().join(name), &mut MOST_BYTES.clone())?;
        Added { mods: vec![name.to_owned()], ..Added::default() }
    };
    let there: HashSet<String> = fs::read_dir(&folder)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().to_lowercase()))
        .map(|name: io::Result<String>| name.map(|name| loaded_name(&name).0.to_owned()))
        .collect::<io::Result<_>>()?;
    if let Some(name) = added.mods.iter().chain(&added.settings).find(|name| there.contains(&name.to_lowercase())) {
        bail!("{name} is in the mods folder already. Nothing was changed.");
    }
    let moves = added.settings.iter().map(|name| (name, name.clone()))
        .chain(added.mods.iter().map(|name| (name, format!("{name}.disabled"))));
    let mut moved: Vec<PathBuf> = Vec::new();
    for (name, target) in moves {
        let target = folder.join(target);
        if let Err(error) = move_file(&staging.path().join(name), &target) {
            // Only what this call put there.
            for path in &moved {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }
        moved.push(target);
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    fn fixture() -> (tempfile::TempDir, Config, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("runner");
        fs::create_dir(&root).unwrap();
        let mut config = Config::default();
        config.paths.larp_exe = root.join("orion.exe");
        fs::write(&config.paths.larp_exe, b"fixture").unwrap();
        (temp, config, root.join("mods"))
    }

    fn archive(at: &Path, files: &[(&str, &[u8])]) -> PathBuf {
        let path = at.join("mod.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for (name, bytes) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_mod_is_added_off_with_its_settings_and_without_the_rest() {
        let (temp, config, mods) = fixture();
        let zip = archive(temp.path(), &[
            ("Cool/Cool.asi", b"code"), ("Cool/cool.ini", b"a=1"), ("Cool/readme.txt", b"hi"), ("notes.json", b"{}"),
        ]);
        let added = add(&config, &zip).unwrap();
        assert_eq!(added, Added { mods: vec!["Cool.asi".into()], settings: vec!["cool.ini".into()], left_out: 2 });
        assert_eq!(names(&mods), ["Cool.asi.disabled", "cool.ini"], "and no folder left behind");
        let listed = list(&config);
        assert!(listed.mods.iter().any(|m| m.name == "Cool.asi" && !m.enabled));
        set_enabled(&config, &listed.mods[0].path, true).unwrap();
        assert_eq!(fs::read(mods.join("Cool.asi")).unwrap(), b"code");
    }

    #[test]
    fn nothing_there_is_replaced_and_nothing_is_half_added() {
        let (temp, config, mods) = fixture();
        fs::create_dir(&mods).unwrap();
        for there in ["b.dll", "B.DLL.disabled", "b.dll.off"] {
            fs::write(mods.join(there), b"mine").unwrap();
            let zip = archive(temp.path(), &[("a.dll", b"new"), ("b.dll", b"new")]);
            assert!(add(&config, &zip).unwrap_err().to_string().contains("already"));
            assert_eq!(names(&mods), [there]);
            assert_eq!(fs::read(mods.join(there)).unwrap(), b"mine");
            fs::remove_file(mods.join(there)).unwrap();
        }
    }

    #[test]
    fn archives_that_reach_outside_or_bring_the_cores_files_are_refused() {
        let (temp, config, mods) = fixture();
        for files in [
            &[("../a.dll", b"x" as &[u8])][..],
            &[("a/../../b.dll", b"x")],
            &[("C:/b.dll", b"x")],
            &[("x/nul.dll", b"x")],
            &[("sdl3.dll", b"x")],
            &[("nvngx_dlss.dll", b"x")],
            &[("a/a.dll", b"x"), ("b/b.dll", b"x")],
            &[("readme.txt", b"x")],
        ] {
            assert!(add(&config, &archive(temp.path(), files)).is_err(), "{:?}", files[0].0);
            assert!(names(&mods).is_empty());
            assert!(!temp.path().join("runner").join("a.dll").exists());
        }
    }

    #[test]
    fn a_single_file_is_added_and_other_kinds_are_not() {
        let (temp, config, mods) = fixture();
        let (dll, exe, zip) = (temp.path().join("One.dll"), temp.path().join("setup.exe"), temp.path().join("bad.zip"));
        for path in [&dll, &exe, &zip] {
            fs::write(path, b"code").unwrap();
        }
        assert_eq!(add(&config, &dll).unwrap().mods, ["One.dll"]);
        assert!(add(&config, &dll).is_err(), "twice");
        assert!(add(&config, &exe).is_err());
        assert!(add(&config, &zip).is_err());
        assert_eq!(names(&mods), ["One.dll.disabled"]);
        assert_eq!(fs::read(&dll).unwrap(), b"code", "the player's own file stays");
    }

    #[test]
    fn what_comes_out_is_counted_and_not_what_the_archive_says() {
        let temp = tempfile::tempdir().unwrap();
        assert!(copy(&b"12345"[..], &temp.path().join("a"), &mut 4).is_err());
        let mut left = 5;
        copy(&b"12345"[..], &temp.path().join("b"), &mut left).unwrap();
        assert_eq!(left, 0);
    }
}
