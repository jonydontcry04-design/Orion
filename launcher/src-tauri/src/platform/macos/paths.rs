use super::{Environment, facts::bottle_name, unpack_once};
use crate::config::Config;
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
};

/// Always the player's Library: the application folder may be read-only, and
/// writing into a bundle breaks its signature.
pub(crate) fn base_dir(_: &Path, _: impl FnOnce() -> Result<PathBuf>) -> Result<PathBuf> {
    Environment::capture().data()
}

/// Other disks and network shares are mounted here. A share can block without
/// end when its server is gone.
pub(crate) fn fixed_drive(path: &Path) -> bool {
    path.is_absolute()
        && !["/Volumes", "/Network"]
            .iter()
            .any(|dir| path.starts_with(dir))
}

/// No earlier version ran on macOS.
pub(crate) fn save_candidates() -> Vec<(PathBuf, String)> {
    Vec::new()
}

pub(crate) fn initial(_: &Path) -> Config {
    let env = Environment::capture();
    let mut config = Config::default();
    let _ = env.populate(&mut config);
    if let Ok(install) = Install::resolve(&env, &config.paths.shader_replace) {
        config.paths.larp_exe = install.core;
    }
    config
}

/// The folder the engine runs from. It downloads components beside itself, so
/// it cannot live inside the application.
pub(super) fn engine_dir(env: &Environment) -> Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(root) = env.path("ORION_DEV_ROOT") {
        return Ok(root);
    }
    Ok(env.data()?.join("engine"))
}

#[derive(Debug)]
pub(crate) struct Install {
    pub(crate) core: PathBuf,
    pub(crate) shaders: PathBuf,
}

impl Install {
    pub(crate) fn resolve(env: &Environment, pack: &Path) -> Result<Self> {
        let root = engine_dir(env)?;
        let bundled = std::env::current_exe()?
            .parent()
            .and_then(Path::parent)
            .map(|contents| contents.join("Resources/engine"))
            .context("Missing launcher directory")?;
        unpack_once(&bundled, &root)?;
        Self::at(env, &root, pack)
    }

    fn at(env: &Environment, root: &Path, pack: &Path) -> Result<Self> {
        ensure!(
            root.join("orion.exe").is_file(),
            "This package does not include the engine (orion.exe). Extract orion-win64.zip into this folder: {}",
            root.display()
        );
        let root = root.canonicalize()?;
        let shaders = if pack.as_os_str().is_empty() {
            root.join("shader-replace")
        } else {
            env.resolved(pack)?
        };
        ensure!(
            shaders.is_dir(),
            "The engine folder has no shader-replace folder. Extract the complete orion-win64.zip there."
        );
        Ok(Self {
            core: root.join("orion.exe"),
            shaders,
        })
    }

    pub(crate) fn validate(&self, exe: &Path) -> Result<()> {
        ensure!(
            exe.as_os_str().is_empty() || exe == self.core,
            "The selected core differs from this installation. Select {}.",
            self.core.display()
        );
        Ok(())
    }
}

pub(crate) fn shader_dir(root: &Path) -> Option<PathBuf> {
    Some(root.join("shader-replace")).filter(|dir| dir.is_dir())
}

pub(crate) fn check_path(key: &str, path: &Path) -> Result<()> {
    let env = Environment::capture();
    match key {
        "gameDir" => {
            env.game(path)?;
        }
        "larpExe" => {
            ensure!(
                !path.as_os_str().is_empty(),
                "Check the Orion core in Settings → Launcher → Folders."
            );
            super::validate_runtime(path)?;
        }
        "bottle" => ensure!(
            path.as_os_str().is_empty() || path.to_str().is_some_and(bottle_name),
            "Write the name of the bottle as CrossOver shows it"
        ),
        "crossover" | "wine" | "winePrefix" if !path.as_os_str().is_empty() => {
            let path = env.expand(path)?;
            match key {
                "crossover" => {
                    super::runner::crossover_wine(&path)?;
                }
                "wine" => ensure!(path.is_file(), "Select the Wine executable"),
                _ => {
                    crate::config::writable_dir(&env.resolved(&path)?)?;
                }
            }
        }
        "crossover" | "wine" | "winePrefix" => {}
        _ => crate::config::validate_path(key, path)?,
    }
    Ok(())
}

/// A missing core is refreshed for this session. A selection that still exists
/// is the player's to change.
pub(crate) fn migrate_core(paths: &mut crate::config::Paths, _: Option<&Path>) -> bool {
    if !paths.larp_exe.is_file()
        && let Ok(install) = Install::resolve(&Environment::capture(), &paths.shader_replace)
    {
        paths.larp_exe = install.core;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_folders_keep_their_name_under_the_real_parent() {
        let temp = tempfile::tempdir().unwrap();
        let env = Environment::capture();
        let real = temp.path().canonicalize().unwrap();
        assert_eq!(
            env.resolved(&temp.path().join("new/one")).unwrap(),
            real.join("new/one")
        );
        assert_eq!(env.resolved(temp.path()).unwrap(), real);
        assert!(env.resolved(&temp.path().join("new/../../x")).is_err());
        assert!(!fixed_drive(Path::new("/Volumes/Games")) && fixed_drive(Path::new("/Users/a")));
    }
}
