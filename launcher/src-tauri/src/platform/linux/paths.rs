use super::{Environment, locale, unpack_once};
use crate::config::Config;
use anyhow::{Context, Result, ensure};
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(crate) fn base_dir(launcher: &Path, _: impl FnOnce() -> Result<PathBuf>) -> Result<PathBuf> {
    let default = Environment::capture()
        .xdg("XDG_CONFIG_HOME", ".config")?
        .join("orion");
    Ok(launcher
        .parent()
        .filter(|dir| crate::portable_directory(dir))
        .map(Path::to_owned)
        .unwrap_or(default))
}
/// Not on a mounted network share, which can block without end when its
/// server is gone.
pub(crate) fn fixed_drive(path: &Path) -> bool {
    // Without the list nobody can tell.
    let Ok(mounts) = std::fs::read_to_string("/proc/self/mounts") else {
        return false;
    };
    // Desktops mount removable drives here.
    let removable = ["/media", "/run/media"].iter().any(|dir| path.starts_with(dir));
    path.is_absolute() && !removable && !on_share(&mounts, path)
}

fn on_share(mounts: &str, path: &Path) -> bool {
    const SHARES: [&str; 11] = [
        "nfs", "nfs4", "cifs", "smb3", "smbfs", "9p", "afs", "ceph", "autofs", "fuse.sshfs", "fuse.rclone",
    ];
    mounts
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(' ').skip(1);
            let point = fields.next()?.replace("\\040", " ");
            Some((point, fields.next()?))
        })
        // The deepest mount holds the path, the later of two on one point.
        .filter(|(point, _)| path.starts_with(point))
        .max_by_key(|(point, _)| point.len())
        .is_some_and(|(_, kind)| SHARES.contains(&kind))
}

pub(crate) fn save_candidates() -> Vec<(PathBuf, String)> {
    let env = Environment::capture();
    [
        env.data().map(|d| d.join("data")),
        env.xdg("XDG_CONFIG_HOME", ".config")
            .map(|d| d.join("app.skuza.vodka/data")),
        env.xdg("XDG_DATA_HOME", ".local/share")
            .map(|d| d.join("larp/data")),
    ]
    .into_iter()
    .flatten()
    .map(|d| (d, "Previous Linux install".into()))
    .collect()
}
pub(crate) fn initial(_: &Path) -> Config {
    let env = Environment::capture();
    let mut c = Config::default();
    if env.value("ORION_RUNNER") == Some(OsStr::new("wine")) {
        c.linux.runner = super::Runner::Wine;
    }
    let _ = env.populate(&mut c);
    if let Ok(install) = Install::resolve(&env, &c.paths.shader_replace) {
        c.paths.larp_exe = install.core;
    }
    c
}

/// The .deb keeps the engine in a folder of its own beside the launcher. The
/// archive has it right beside the launcher and runs it there.
fn system_package(beside: &Path) -> bool {
    beside.join("engine/orion.exe").is_file()
}
pub(super) fn archive() -> &'static str {
    let deb = env::current_exe().is_ok_and(|exe| exe.parent().is_some_and(system_package));
    if deb { "orion-linux-amd64.deb" } else { "orion-linux-x86_64.tar.gz" }
}

#[derive(Debug)]
pub(crate) struct Install {
    pub(super) scripts: PathBuf,
    pub(crate) core: PathBuf,
    pub(crate) shaders: PathBuf,
}
impl Install {
    pub(crate) fn resolve(env: &Environment, pack: &Path) -> Result<Self> {
        let exe = env::current_exe()?;
        let dev = cfg!(debug_assertions)
            .then(|| env.path("ORION_DEV_ROOT"))
            .flatten();
        let beside = exe.parent().context("Missing launcher directory")?;
        let root = match &dev {
            Some(root) => root.clone(),
            None if system_package(beside) => {
                let root = env.data()?.join("engine");
                unpack_once(&beside.join("engine"), &root)?;
                root
            }
            None => beside.to_owned(),
        };
        Self::at(env, &root, pack, dev.is_some())
    }
    fn at(env: &Environment, root: &Path, pack: &Path, dev: bool) -> Result<Self> {
        let root = env.expand(root)?.canonicalize()?;
        let scripts = root.join("linux");
        for name in ["run.sh", "setup.sh", "common.sh"] {
            let file = scripts.join(name);
            ensure!(
                file.is_file() && file.canonicalize()? == file,
                "Missing or linked launcher script: {}",
                file.display()
            );
        }
        ensure!(
            dev || root.join("orion.exe").is_file(),
            "Extract the complete Linux package beside the launcher"
        );
        let mut install = Self {
            scripts,
            core: PathBuf::new(),
            shaders: PathBuf::new(),
        };
        let mut cmd = install.script(env, "setup.sh");
        if !pack.as_os_str().is_empty() {
            cmd.env("LARP_SHADER_REPLACE", env.expand(pack)?);
        }
        let output = cmd.arg("--print-layout").output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut paths = std::str::from_utf8(&output.stdout)?.split_terminator('\0');
        install.core = env.expand(Path::new(paths.next().context("Missing runtime path")?))?;
        install.shaders = env.expand(Path::new(paths.next().context("Missing shader path")?))?;
        ensure!(
            paths.next().is_none()
                && install.core.canonicalize()? == install.core
                && (dev || install.core == root.join("orion.exe")),
            "The runtime is outside this installation"
        );
        if !dev && pack.as_os_str().is_empty() && env.value("LARP_SHADER_REPLACE").is_none() {
            ensure!(
                install.shaders == root.join("shader-replace"),
                "The bundled shader directory escapes this installation"
            );
        }
        Ok(install)
    }
    pub(super) fn script(&self, env: &Environment, name: &str) -> Command {
        let mut cmd = Command::new("/bin/bash");
        cmd.env_clear()
            .envs(&env.0)
            .current_dir(&self.scripts)
            .stdin(Stdio::null())
            .arg(self.scripts.join(name))
            .env_remove("ORION_EXPECTED_CORE");
        if !self.core.as_os_str().is_empty() {
            cmd.env("ORION_EXPECTED_CORE", &self.core);
        }
        cmd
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

pub(crate) fn system_language() -> Option<String> {
    locale(
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|k| env::var(k).ok()),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_deepest_mount_decides_whether_a_path_is_on_a_share() {
        let mounts = "/dev/sda1 / ext4 rw 0 0\nnas:/a /mnt/my\\040nas nfs4 rw 0 0\n/dev/sdb1 /mnt/my\\040nas/disk btrfs rw 0 0\n";
        for (path, share) in [
            ("/home/player", false),
            ("/mnt", false),
            ("/mnt/my nas/data", true),
            ("/mnt/my nas/disk/data", false),
            ("/mnt/my nasty", false),
        ] {
            assert_eq!(on_share(mounts, Path::new(path)), share, "{path}");
        }
        assert!(!fixed_drive(Path::new("relative")));
    }
    #[test]
    fn no_ancestor_discovery_or_escaping_scripts() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let scripts = r.join("linux");
        std::fs::create_dir(&scripts).unwrap();
        for n in ["run.sh", "setup.sh"] {
            std::fs::write(scripts.join(n), "touch executed").unwrap();
        }
        std::os::unix::fs::symlink("/bin/true", scripts.join("common.sh")).unwrap();
        let env = Environment::capture();
        assert!(Install::at(&env, &scripts, Path::new(""), true).is_err());
        assert!(Install::at(&env, r, Path::new(""), true).is_err());
        assert!(!scripts.join("executed").exists());
    }

    #[test]
    fn check_path_validates_wine_proton_fsr_and_empty_values() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let wine_bin = root.join("wine");
        std::fs::write(&wine_bin, b"").unwrap();
        let proton_dir = root.join("GE-Proton");
        std::fs::create_dir(&proton_dir).unwrap();
        let fsr_dir = root.join("fsr");
        std::fs::create_dir(&fsr_dir).unwrap();

        for key in ["wine", "proton", "fsr", "protonPrefix", "winePrefix"] {
            check_path(key, Path::new("")).unwrap();
        }
        let err = check_path("larpExe", Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Check the Orion core"), "{err}");

        check_path("wine", &wine_bin).unwrap();
        let err = check_path("wine", &fsr_dir).unwrap_err().to_string();
        assert!(err.contains("Select the Wine executable"), "{err}");

        let err = check_path("proton", &proton_dir).unwrap_err().to_string();
        assert!(err.contains("Choose a Proton installation"), "{err}");
        std::fs::write(proton_dir.join("proton"), b"").unwrap();
        check_path("proton", &proton_dir).unwrap();

        check_path("fsr", &fsr_dir).unwrap();
        let err = check_path("fsr", &wine_bin).unwrap_err().to_string();
        assert!(err.contains("Choose the FSR runtime folder"), "{err}");

        for key in ["protonPrefix", "winePrefix"] {
            check_path(key, &fsr_dir).unwrap();
            assert!(check_path(key, &wine_bin).is_err(), "{key}");
        }
    }
}

pub(crate) fn shader_dir(root: &Path) -> Option<PathBuf> {
    let env = Environment::capture();
    if env.value("LARP_SHADER_REPLACE").is_none() && root.join("shader-replace").is_dir() {
        return Some(root.join("shader-replace"));
    }
    let install = Install::resolve(&env, Path::new("")).ok()?;
    (install.core.parent() == Some(root) && install.shaders.is_dir()).then_some(install.shaders)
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
        "proton" | "wine" | "protonPrefix" | "winePrefix" | "fsr" => {
            if !path.as_os_str().is_empty() {
                let p = env.expand(path)?;
                match key {
                    "wine" => ensure!(p.is_file(), "Select the Wine executable"),
                    "proton" => ensure!(p.join("proton").is_file(), "Choose a Proton installation"),
                    "fsr" => ensure!(p.is_dir(), "Choose the FSR runtime folder"),
                    _ => {
                        crate::config::writable_dir(&env.resolved(&p)?)?;
                    }
                }
            }
        }
        _ => crate::config::validate_path(key, path)?,
    }
    Ok(())
}

/// When a package is moved, refresh a missing core from the trusted layout.
/// A still-present external selection requires explicit user resolution.
pub(crate) fn migrate_core(paths: &mut crate::config::Paths, _: Option<&Path>) -> bool {
    if paths.larp_exe.is_file() {
        return false;
    }
    if let Ok(install) = Install::resolve(&Environment::capture(), &paths.shader_replace) {
        paths.larp_exe = install.core;
    }
    // Resolve for this session without rewriting settings at startup.
    false
}
