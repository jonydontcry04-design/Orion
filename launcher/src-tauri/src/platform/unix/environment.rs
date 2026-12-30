//! The host's environment, folders and saved paths, shared by Linux and macOS.
use crate::{
    config::{Config, GAME_EXE},
    platform::SYSTEM,
    settings::{SETTINGS, Values},
};
use anyhow::{Context, Result, ensure};
#[cfg(target_os = "linux")]
use std::process::Command;
use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub(crate) struct Environment(pub(in crate::platform) BTreeMap<OsString, OsString>);
impl Environment {
    pub(crate) fn capture() -> Self {
        let mut vars: BTreeMap<_, _> = env::vars_os()
            .filter(|(key, _)| {
                let name = key.to_string_lossy();
                !matches!(
                    &*name,
                    "BASH_ENV" | "ENV" | "SHELLOPTS" | "BASHOPTS" | "CDPATH" | "GLOBIGNORE"
                ) && !name.starts_with("BASH_FUNC_")
            })
            .collect();
        let path = env::split_paths(
            vars.get(OsStr::new("PATH"))
                .cloned()
                .unwrap_or_default()
                .as_os_str(),
        )
        .filter(|p| p.is_absolute())
        .chain([PathBuf::from("/usr/bin"), PathBuf::from("/bin")])
        .collect::<Vec<_>>();
        vars.insert("PATH".into(), env::join_paths(path).unwrap_or_default());
        Self(vars)
    }
    pub(in crate::platform) fn value(&self, key: &str) -> Option<&OsStr> {
        self.0
            .get(OsStr::new(key))
            .filter(|v| !v.is_empty())
            .map(AsRef::as_ref)
    }
    pub(in crate::platform) fn path(&self, key: &str) -> Option<PathBuf> {
        self.value(key).map(PathBuf::from)
    }
    pub(in crate::platform) fn home(&self) -> Result<PathBuf> {
        self.path("HOME")
            .filter(|p| p.is_absolute())
            .with_context(|| format!("Set HOME to an absolute {SYSTEM} path"))
    }
    #[cfg(target_os = "linux")]
    pub(in crate::platform) fn xdg(&self, key: &str, default: &str) -> Result<PathBuf> {
        let home = self.home()?;
        Ok(self
            .path(key)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(default)))
    }
    pub(in crate::platform) fn data(&self) -> Result<PathBuf> {
        #[cfg(target_os = "linux")]
        return Ok(self.xdg("XDG_DATA_HOME", ".local/share")?.join("orion"));
        #[cfg(target_os = "macos")]
        Ok(self.home()?.join("Library/Application Support/Orion"))
    }
    fn cache(&self) -> Result<PathBuf> {
        #[cfg(target_os = "linux")]
        return Ok(self.xdg("XDG_CACHE_HOME", ".cache")?.join("orion"));
        #[cfg(target_os = "macos")]
        Ok(self.home()?.join("Library/Caches/Orion"))
    }
    pub(in crate::platform) fn expand(&self, p: &Path) -> Result<PathBuf> {
        let p = if let Ok(rel) = p.strip_prefix("~") {
            self.home()?.join(rel)
        } else {
            p.to_owned()
        };
        ensure!(
            p.is_absolute() && !p.to_string_lossy().contains(['\r', '\n', '\\', ':']),
            "Use an absolute {SYSTEM} path without colons, backslashes or newlines: {}",
            p.display()
        );
        Ok(p)
    }
    #[cfg(target_os = "linux")]
    pub(in crate::platform) fn resolved(&self, p: &Path) -> Result<PathBuf> {
        // Match common.sh linux_path, including dangling aliases and missing leaves.
        let out = Command::new("/usr/bin/realpath")
            .args(["-mz", "--"])
            .arg(self.expand(p)?)
            .output()?;
        ensure!(out.status.success(), "Cannot resolve {}", p.display());
        self.expand(Path::new(
            std::str::from_utf8(&out.stdout)?
                .strip_suffix('\0')
                .context("Invalid path")?,
        ))
    }
    /// The same answer without GNU realpath: resolve the deepest folder that
    /// exists and keep the missing rest.
    #[cfg(target_os = "macos")]
    pub(in crate::platform) fn resolved(&self, p: &Path) -> Result<PathBuf> {
        let path = self.expand(p)?;
        for known in path.ancestors() {
            match known.canonicalize() {
                Ok(real) => {
                    let rest = path.strip_prefix(known)?;
                    ensure!(
                        rest.components()
                            .all(|c| matches!(c, std::path::Component::Normal(_))),
                        "Cannot resolve {}",
                        p.display()
                    );
                    let whole = if rest.as_os_str().is_empty() {
                        real
                    } else {
                        real.join(rest)
                    };
                    return self.expand(&whole);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("Cannot resolve {}", p.display())),
            }
        }
        anyhow::bail!("Cannot resolve {}", p.display())
    }
    pub(crate) fn game(&self, input: &Path) -> Result<PathBuf> {
        let p = self.expand(input)?;
        let file = if p.is_dir() {
            if p.join(GAME_EXE).is_file() {
                p.join(GAME_EXE)
            } else {
                p.join("game").join(GAME_EXE)
            }
        } else {
            p
        };
        ensure!(
            file.is_file()
                && file
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
            "Choose the game executable or its folder"
        );
        self.resolved(&file)
    }
    pub(crate) fn populate(&self, c: &mut Config) -> Result<()> {
        let p = &mut c.paths;
        let game_auto = p.game_dir.as_os_str().is_empty();
        let data_auto = p.data_dir.as_os_str().is_empty();
        let cache_auto = p.cache_dir.as_os_str().is_empty();
        if game_auto {
            p.game_dir = self
                .path("LARP_GAME_EXE")
                .or_else(|| self.path("LARP_GAME_DIR"))
                .unwrap_or_default();
        }
        if !p.game_dir.as_os_str().is_empty()
            && let Ok(file) = self.game(&p.game_dir)
        {
            p.game_dir = file.parent().unwrap().to_owned();
            if file.file_name() != Some(OsStr::new(GAME_EXE)) {
                c.linux.game_file = file;
            }
        }
        self.resolve_state(p)?;
        let automatic = &mut c.linux.automatic;
        automatic.clear();
        for (key, auto, value) in [
            ("gameDir", game_auto, &p.game_dir),
            ("dataDir", data_auto, &p.data_dir),
            ("cacheDir", cache_auto, &p.cache_dir),
        ] {
            if auto && !value.as_os_str().is_empty() {
                automatic.insert(key.into(), value.clone());
            }
        }
        Ok(())
    }
    pub(crate) fn resolve_state(&self, p: &mut crate::config::Paths) -> Result<()> {
        if p.data_dir.as_os_str().is_empty() {
            p.data_dir = self
                .path("LARP_LINUX_DATA")
                .or_else(|| self.path("LARP_DATA_DIR"))
                .unwrap_or(self.data()?.join("data"));
        }
        if p.cache_dir.as_os_str().is_empty() {
            p.cache_dir = self
                .path("LARP_LINUX_CACHE")
                .or_else(|| self.path("LARP_CACHE_DIR"))
                .unwrap_or(self.cache()?);
        }
        p.data_dir = self.resolved(&p.data_dir)?;
        p.cache_dir = self.resolved(&p.cache_dir)?;
        Ok(())
    }
}

impl Environment {
    pub(in crate::platform) fn selected_game(&self, c: &Config) -> Result<PathBuf> {
        let env = self;
        let opts = &c.linux;
        let input = if opts.game_file.parent() == Some(c.paths.game_dir.as_path()) {
            &opts.game_file
        } else {
            &c.paths.game_dir
        };
        if input.as_os_str().is_empty() {
            let fallback = env
                .path("LARP_GAME_EXE")
                .or_else(|| env.path("LARP_GAME_DIR"))
                .context("Choose the game executable or its folder")?;
            env.game(&fallback)
        } else {
            env.game(input)
        }
    }
}

pub(in crate::platform) const PIN_KEYS: [&str; 5] = [
    "frame_rate",
    "display_mode",
    "upscaler",
    "upscaler_mode",
    "frame_generation",
];

pub(in crate::platform) fn pin_overrides(pins: &Values) -> Result<Vec<(&'static str, String)>> {
    pins.iter()
        .map(|(k, v)| {
            ensure!(
                PIN_KEYS.contains(&k.as_str()),
                "Unknown graphics override {k}"
            );
            let def = SETTINGS
                .iter()
                .find(|d| d.key == k)
                .context("Unknown setting")?;
            let choice = def
                .choices
                .iter()
                .find(|c| c.text == v)
                .with_context(|| format!("Invalid {k}"))?;
            let value = if k == "upscaler_mode" {
                format!("{:?}", choice.value)
            } else {
                v.clone()
            };
            Ok((def.env.context("Unsupported override")?, value))
        })
        .collect()
}

// Keep effective paths for shared save, backup and settings consumers, but
// persist only the paths the player actually chose. A UI edit breaks the
// equality with the bootstrap snapshot and becomes an explicit override.
pub(crate) fn for_storage(config: &Config) -> Config {
    let mut saved = config.clone();
    let automatic = std::mem::take(&mut saved.linux.automatic);
    let p = &mut saved.paths;
    if automatic.get("gameDir") == Some(&p.game_dir) {
        p.game_dir.clear();
        saved.linux.game_file.clear();
    }
    for (key, value) in [("dataDir", &mut p.data_dir), ("cacheDir", &mut p.cache_dir)] {
        if automatic.get(key) == Some(value) {
            value.clear();
        }
    }
    saved
}

pub(in crate::platform) fn locale(vars: impl Iterator<Item = String>) -> Option<String> {
    let value = vars.into_iter().find(|s| !s.is_empty())?;
    let name = value.split(['.', '@']).next()?.replace('_', "-");
    (!matches!(name.as_str(), "C" | "POSIX" | "")).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locale_stops_at_the_first_nonempty_category() {
        assert_eq!(
            locale(["", "C.UTF-8", "fr_FR"].map(String::from).into_iter()),
            None
        );
        assert_eq!(
            locale(["pt_BR.UTF-8@latin"].map(String::from).into_iter()).as_deref(),
            Some("pt-BR")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn expand_and_xdg_respect_home_and_reject_invalid_paths() {
        let env = Environment(
            [
                ("HOME".into(), "/home/tester".into()),
                ("XDG_DATA_HOME".into(), "/custom/data".into()),
                ("XDG_CACHE_HOME".into(), "relative/cache".into()),
            ]
            .into(),
        );
        assert_eq!(
            env.expand(Path::new("~")).unwrap(),
            Path::new("/home/tester")
        );
        assert_eq!(
            env.expand(Path::new("~/games")).unwrap(),
            Path::new("/home/tester/games")
        );
        assert_eq!(
            env.xdg("XDG_DATA_HOME", ".local/share").unwrap(),
            Path::new("/custom/data")
        );
        assert_eq!(
            env.xdg("XDG_CACHE_HOME", ".cache").unwrap(),
            Path::new("/home/tester/.cache")
        );
        assert_eq!(env.data().unwrap(), Path::new("/custom/data/orion"));
        for bad in [
            "relative/path",
            "~/bad:dir",
            "/games/a:b",
            r"/games/a\b",
            "/games/a\nb",
            "/games/a\rb",
        ] {
            let err = env.expand(Path::new(bad)).unwrap_err().to_string();
            assert!(
                err.contains("without colons, backslashes or newlines"),
                "{bad}: {err}"
            );
        }

        for bad_home in [
            Environment(BTreeMap::new()),
            Environment([("HOME".into(), "relative/home".into())].into()),
        ] {
            let err = bad_home.home().unwrap_err().to_string();
            assert!(err.contains("Set HOME to an absolute"), "{err}");
        }
    }

    #[test]
    fn game_accepts_exe_folder_and_parent_game_subfolder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let game_dir = root.join("game");
        std::fs::create_dir(&game_dir).unwrap();
        let exe = game_dir.join(GAME_EXE);
        std::fs::write(&exe, b"").unwrap();
        let upper = root.join("CUSTOM.EXE");
        std::fs::write(&upper, b"").unwrap();
        let not_exe = root.join("notes.txt");
        std::fs::write(&not_exe, b"").unwrap();

        let env = Environment([("HOME".into(), root.as_os_str().to_owned())].into());
        let expected = env.resolved(&exe).unwrap();
        assert_eq!(env.game(&exe).unwrap(), expected);
        assert_eq!(env.game(&game_dir).unwrap(), expected);
        assert_eq!(env.game(root).unwrap(), expected);
        assert_eq!(env.game(&upper).unwrap(), env.resolved(&upper).unwrap());

        for bad in [&not_exe, &root.join("missing.exe")] {
            let err = env.game(bad).unwrap_err().to_string();
            assert!(
                err.contains("Choose the game executable or its folder"),
                "{err}"
            );
        }
    }
}
