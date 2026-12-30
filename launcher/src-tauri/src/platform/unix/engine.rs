//! A package the system installs is read-only, and the engine downloads
//! components beside itself. It runs from the player's own copy instead.
use anyhow::{Context, Result};
use std::{fs, path::Path, sync::OnceLock};

/// Once for each start: the package does not change while the launcher runs.
pub(crate) fn unpack_once(bundled: &Path, root: &Path) -> Result<()> {
    static UNPACKED: OnceLock<Result<(), String>> = OnceLock::new();
    UNPACKED
        .get_or_init(|| unpack(bundled, root).map_err(|error| format!("{error:#}")))
        .clone()
        .map_err(anyhow::Error::msg)
}

/// Puts the engine of this package where it can run. A package without one
/// leaves the folder as it is, and so does an engine already in place.
/// Components downloaded beside it stay.
fn unpack(bundled: &Path, root: &Path) -> Result<()> {
    let source = bundled.join("orion.exe");
    if !source.is_file() {
        return Ok(());
    }
    let same = |a: &Path, b: &Path| -> std::io::Result<bool> {
        Ok(fs::metadata(a)?.len() == fs::metadata(b)?.len()
            && crate::updater::installed_build_id(a) == crate::updater::installed_build_id(b))
    };
    let core = root.join("orion.exe");
    if same(&source, &core).unwrap_or(false) && root.join("shader-replace").is_dir() {
        return Ok(());
    }
    fs::create_dir_all(root).with_context(|| format!("Creating {}", root.display()))?;
    let staged = tempfile::Builder::new()
        .prefix(".unpacking-")
        .tempdir_in(root)?;
    copy_tree(bundled, staged.path()).context("Copying the engine out of the application")?;
    // The program goes last: until then the next start tries again.
    let mut names = fs::read_dir(staged.path())?
        .map(|entry| Ok(entry?.file_name()))
        .collect::<Result<Vec<_>>>()?;
    names.sort_by_key(|name| name == "orion.exe");
    for name in names {
        let target = root.join(&name);
        if target.is_dir() {
            // Dropped with the staging folder.
            fs::rename(
                &target,
                staged
                    .path()
                    .join(format!("previous-{}", name.to_string_lossy())),
            )?;
        }
        fs::rename(staged.path().join(&name), &target)
            .with_context(|| format!("Installing {}", target.display()))?;
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_engine_replaces_the_old_one_and_keeps_downloaded_components() {
        let temp = tempfile::tempdir().unwrap();
        let (bundled, root) = (temp.path().join("bundle"), temp.path().join("engine"));
        unpack(&bundled, &root).unwrap();
        assert!(
            !root.exists(),
            "a package without an engine creates nothing"
        );
        fs::create_dir_all(bundled.join("shader-replace")).unwrap();
        fs::write(bundled.join("orion.exe"), b"first").unwrap();
        fs::write(bundled.join("shader-replace/a.dxil"), b"a").unwrap();
        unpack(&bundled, &root).unwrap();
        fs::write(root.join("sdl3.dll"), b"component").unwrap();
        fs::write(bundled.join("orion.exe"), b"second one").unwrap();
        fs::rename(
            bundled.join("shader-replace/a.dxil"),
            bundled.join("shader-replace/b.dxil"),
        )
        .unwrap();
        unpack(&bundled, &root).unwrap();
        assert_eq!(fs::read(root.join("orion.exe")).unwrap(), b"second one");
        assert_eq!(fs::read(root.join("sdl3.dll")).unwrap(), b"component");
        assert!(
            root.join("shader-replace/b.dxil").is_file()
                && !root.join("shader-replace/a.dxil").exists()
        );
        assert_eq!(
            fs::read_dir(&root).unwrap().count(),
            3,
            "nothing is left behind"
        );
    }
}
