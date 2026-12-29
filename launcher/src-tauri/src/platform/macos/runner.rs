//! Runs the Windows engine with a runner the player already has: CrossOver, or
//! a Wine with Apple's D3DMetal. Orion neither downloads nor ships either one.
//!
//! CrossOver goes through its own `bin/wine --bottle`, which keeps its licence
//! check and the settings of the bottle. The variables for a plain Wine follow
//! vodka-macos (GPL-3.0, https://github.com/mathiash98/vodka-macos), which plays
//! the title on Apple silicon with an engine changed for it. Orion's engine has
//! none of those changes.
use super::{Environment, Install, facts};
use crate::{config::Config, process::Kind, settings::Values};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Runner {
    #[default]
    Crossover,
    Wine,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Options {
    pub runner: Runner,
    /// CrossOver.app. Empty looks in the Applications folders.
    pub crossover: PathBuf,
    pub bottle: String,
    pub wine: PathBuf,
    pub wine_prefix: PathBuf,
    pub game_file: PathBuf,
    /// Effective automatic paths shown to shared UI consumers. Cleared on disk.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub automatic: std::collections::BTreeMap<String, PathBuf>,
    /// Only the settings of `PIN_KEYS`. Missing means inherit.
    pub pins: Values,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            runner: Runner::Crossover,
            crossover: Default::default(),
            bottle: Default::default(),
            wine: Default::default(),
            wine_prefix: Default::default(),
            game_file: Default::default(),
            automatic: Default::default(),
            pins: Values::from([("frame_generation".into(), "off".into())]),
        }
    }
}
impl Options {
    pub(crate) fn overrides(&self) -> Result<Vec<(&'static str, String)>> {
        super::pin_overrides(&self.pins)
    }
    pub(super) fn prefix(&self, env: &Environment) -> Result<PathBuf> {
        if self.wine_prefix.as_os_str().is_empty() {
            env.resolved(&env.data()?.join("wine"))
        } else {
            env.resolved(&self.wine_prefix)
        }
    }
}

/// CrossOver's command inside its application.
pub(super) fn crossover_wine(app: &Path) -> Result<PathBuf> {
    let wine = app.join("Contents/SharedSupport/CrossOver/bin/wine");
    ensure!(wine.is_file(), "Select the CrossOver application");
    Ok(wine)
}

struct Guest {
    wine: PathBuf,
    /// What goes before the program.
    before: Vec<OsString>,
    prefix: Option<PathBuf>,
}

impl Guest {
    fn find(options: &Options, env: &Environment) -> Result<Self> {
        match options.runner {
            Runner::Crossover => {
                let wine = if options.crossover.as_os_str().is_empty() {
                    [PathBuf::from("/Applications"), env.home()?.join("Applications")]
                        .iter()
                        .find_map(|dir| crossover_wine(&dir.join("CrossOver.app")).ok())
                        .context("CrossOver was not found. Install it yourself or choose where it is. Orion does not download or include it.")?
                } else {
                    crossover_wine(&env.expand(&options.crossover)?)?
                };
                ensure!(
                    facts::bottle_name(&options.bottle),
                    "Write the name of a CrossOver bottle that has D3DMetal turned on"
                );
                let bottles = env
                    .home()?
                    .join("Library/Application Support/CrossOver/Bottles");
                ensure!(
                    env.value("CX_BOTTLE_PATH").is_some() || bottles.join(&options.bottle).is_dir(),
                    "CrossOver has no bottle with this name: {}",
                    options.bottle
                );
                Ok(Self {
                    wine,
                    before: vec!["--bottle".into(), options.bottle.clone().into()],
                    prefix: None,
                })
            }
            Runner::Wine => {
                ensure!(
                    !options.wine.as_os_str().is_empty(),
                    "Select the Wine executable"
                );
                let wine = env.expand(&options.wine)?;
                ensure!(wine.is_file(), "Select the Wine executable");
                ensure!(
                    !wine
                        .canonicalize()?
                        .to_string_lossy()
                        .contains("/SharedSupport/CrossOver"),
                    "This Wine belongs to CrossOver. Choose CrossOver as the runner to use it."
                );
                Ok(Self {
                    wine,
                    before: Vec::new(),
                    prefix: Some(options.prefix(env)?),
                })
            }
        }
    }

    fn metal_version(&self) -> Option<String> {
        let root = self
            .wine
            .canonicalize()
            .ok()?
            .parent()?
            .parent()?
            .to_owned();
        ["lib64/apple_gptk", "lib"]
            .iter()
            .map(|lib| {
                root.join(lib)
                    .join("external/D3DMetal.framework/Versions/A/Resources/Info.plist")
            })
            .find(|plist| plist.is_file())
            .and_then(|plist| {
                let out = Command::new("/usr/bin/plutil")
                    .args(["-extract", "CFBundleShortVersionString", "raw"])
                    .arg(plist)
                    .output()
                    .ok()?;
                out.status
                    .success()
                    .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            })
    }
}

fn check_metal(version: Option<&str>) -> Result<()> {
    let version =
        version.context("This runner has no D3DMetal, the part that runs Direct3D 12 on a Mac")?;
    ensure!(
        facts::metal_is_enough(version) == Some(true),
        "D3DMetal {version} is too old for the engine. It needs 4.0 beta 3 or newer."
    );
    Ok(())
}

pub(crate) struct LaunchContext {
    env: Environment,
    install: Install,
    guest: Guest,
    pub(crate) game: PathBuf,
}

impl LaunchContext {
    pub(crate) fn new(c: &mut Config, kind: Kind) -> Result<Self> {
        ensure!(kind != Kind::Profile, "Driver profiles require Windows");
        if let Some(reason) = facts::blocked(super::hardware::mac()) {
            anyhow::bail!(reason);
        }
        let env = Environment::capture();
        let install = Install::resolve(&env, &c.paths.shader_replace)?;
        let guest = Guest::find(&c.linux, &env)?;
        check_metal(guest.metal_version().as_deref())?;
        Self::resolve(c, env, install, guest)
    }

    fn resolve(
        c: &mut Config,
        mut env: Environment,
        install: Install,
        guest: Guest,
    ) -> Result<Self> {
        install.validate(&c.paths.larp_exe)?;
        c.paths.larp_exe = install.core.clone();
        c.paths.shader_replace = install.shaders.clone();
        let game = env.selected_game(c)?;
        c.paths.game_dir = game.parent().unwrap().to_owned();
        if game.file_name() != Some(OsStr::new(crate::config::GAME_EXE)) {
            c.linux.game_file = game.clone();
        }
        // The launch plan picks the hooks that fit the current settings.
        for key in [
            "LARP_OWNED",
            "LARP_MFG_UNLOCKER",
            "LARP_DLSS_INT8_FG",
            "LARP_DLSS_INT8",
            "LARP_DLSS_PRESET",
            "LARP_RR_PRESET",
        ] {
            env.0.remove(OsStr::new(key));
        }
        env.resolve_state(&mut c.paths)?;
        let mut set = |key: &str, value: OsString| env.0.insert(key.into(), value);
        // Rosetta translates AVX2 but does not announce it on its own.
        set("ROSETTA_ADVERTISE_AVX", "1".into());
        if let Some(prefix) = &guest.prefix {
            set("WINEPREFIX", prefix.into());
            set("WINEMSYNC", "1".into());
            set("D3DM_SUPPORT_DXR", "1".into());
            set(
                "WINEDLLOVERRIDES",
                "mscoree,mshtml=;winemenubuilder.exe=d;d3d12,d3d12core,dxgi=b;d3dcompiler_47=n,b"
                    .into(),
            );
        }
        for (key, value) in c.linux.overrides()? {
            set(key, value.into());
        }
        Ok(Self {
            env,
            install,
            guest,
            game,
        })
    }

    pub(crate) fn child(&self, _: &Config, _: &Path, kind: Kind) -> Command {
        let mut cmd = Command::new(&self.guest.wine);
        cmd.env_clear()
            .envs(&self.env.0)
            .args(&self.guest.before)
            .arg(guest(&self.install.core));
        if kind == Kind::Shaders {
            for key in [
                "LARP_MODS_DIR",
                "LARP_MNK_BINDINGS",
                "LARP_NO_MODS",
                "LARP_RAIN_FIX",
            ] {
                cmd.env_remove(key);
            }
        }
        cmd
    }

    pub(crate) fn play(&self, cmd: &mut Command, _: &Config) {
        cmd.arg("run").arg(guest(&self.game)).arg("--execute");
    }

    pub(crate) fn preflight(&self, _: &Command, _: bool) -> Result<String> {
        let compiler = self.install.core.with_file_name(COMPILER);
        ensure!(
            is_compiler(&compiler),
            "The Microsoft shader compiler is missing. Use Install shader compiler."
        );
        Ok(String::new())
    }

    pub(crate) fn inherited(&self, key: &str) -> Option<&OsStr> {
        self.env.value(key)
    }
    pub(crate) fn settings_changes(&self, c: &Config, mut changes: Values) -> Values {
        changes.retain(|key, _| !c.linux.pins.contains_key(key));
        changes
    }
    pub(crate) fn warp(&self) -> Option<OsString> {
        self.inherited("LARP_WARP").map(Into::into)
    }
    pub(crate) fn mouse_override(&self) -> Option<OsString> {
        self.env.0.get(OsStr::new("LARP_MOUSE_RAW_THREAD")).cloned()
    }
}

fn guest(path: &Path) -> String {
    facts::guest_path(&path.to_string_lossy())
}

pub(crate) fn prepare(cmd: &mut Command, c: &Config, translate: bool) {
    cmd.arg(if translate {
        "translate"
    } else {
        "prepare-shaders"
    })
    .arg(guest(&c.paths.game_dir));
}

pub(crate) fn validate_runtime(exe: &Path) -> Result<()> {
    Install::resolve(&Environment::capture(), Path::new(""))?.validate(exe)
}

/// The last step before the runner starts: make its folders and give the
/// engine the paths as Windows sees them.
pub(in crate::platform) fn seal(mut cmd: Command) -> Result<Command> {
    let folder = |key: &str| {
        cmd.get_envs()
            .find(|(name, _)| *name == key)
            .and_then(|(_, value)| value)
            .map(PathBuf::from)
    };
    let data = folder("LARP_DATA_DIR");
    for dir in [&data, &folder("LARP_CACHE_DIR"), &folder("WINEPREFIX")]
        .into_iter()
        .flatten()
    {
        fs::create_dir_all(dir).with_context(|| format!("Creating {}", dir.display()))?;
    }
    for (key, value) in guest_env(&cmd) {
        cmd.env(key, value);
    }
    if let Some(data) = data {
        cmd.current_dir(data);
    }
    Ok(cmd)
}

/// Every folder or file the engine reads from a variable.
fn guest_env(cmd: &Command) -> Vec<(OsString, String)> {
    cmd.get_envs()
        .filter(|(key, _)| {
            key.to_str().is_some_and(|key| {
                key.starts_with("LARP_")
                    && (["_DIR", "_PATH", "_FILE"]
                        .iter()
                        .any(|end| key.ends_with(end))
                        || matches!(
                            key,
                            "LARP_SHADER_REPLACE" | "LARP_MNK_BINDINGS" | "LARP_MFG_UNLOCKER"
                        ))
            })
        })
        .filter_map(|(key, value)| {
            let path = Path::new(value?);
            path.is_absolute().then(|| (key.to_owned(), guest(path)))
        })
        .collect()
}

const COMPILER: &str = "d3dcompiler_47.dll";

fn has_digest(path: &Path, digest: &str) -> bool {
    fs::read(path).is_ok_and(|bytes| format!("{:x}", Sha256::digest(bytes)) == digest)
}

fn is_compiler(path: &Path) -> bool {
    has_digest(
        path,
        "3e56c1a0867aa04cbca948b3664fcac5d51275865cd044a45a3fd6ce636ee914",
    )
}

/// The same Microsoft file, checked twice, that `linux/setup.sh` installs.
/// macOS brings `curl` and a `tar` that opens cabinets.
pub(crate) fn install_compiler(consent: bool) -> Result<String> {
    const URL: &str = "https://download.microsoft.com/download/38ab8f6d-3676-4860-ae84-3361308b9d7f/KIT_BUNDLE_WINDOWSSDK_MEDIACREATION/Installers/61d57a7a82309cd161a854a6f4619e52.cab";
    const MEMBER: &str = "fil3585cb2ea5db13cc0838f8d06b5c9679";
    ensure!(
        consent,
        "Review the Microsoft Windows SDK license and confirm the compiler download"
    );
    let install = Install::resolve(&Environment::capture(), Path::new(""))?;
    let root = install.core.parent().context("Missing installation")?;
    let _installation = crate::instance::lock_install(root)?;
    let target = root.join(COMPILER);
    if is_compiler(&target) {
        return Ok("The verified shader compiler is already present.".into());
    }
    ensure!(
        fs::symlink_metadata(&target).is_err(),
        "Refusing to replace {}",
        target.display()
    );
    let temp = tempfile::Builder::new()
        .prefix(".orion-compiler-")
        .tempdir_in(root)?;
    let cabinet = temp.path().join("sdk.cab");
    let run = |cmd: &mut Command| -> Result<()> {
        let out = cmd.output()?;
        ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
        Ok(())
    };
    run(Command::new("/usr/bin/curl")
        .args([
            "-q",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "-fsSL",
            "--retry",
            "2",
            "-o",
        ])
        .arg(&cabinet)
        .arg(URL))
    .context("Downloading the shader compiler from Microsoft")?;
    ensure!(
        has_digest(
            &cabinet,
            "d951f1eefc051643ed28a0ba8bee804097bb9d6e7ee309d5c1be04f8272c0486"
        ),
        "Microsoft SDK cabinet checksum mismatch. Nothing installed."
    );
    run(Command::new("/usr/bin/tar")
        .arg("-xf")
        .arg(&cabinet)
        .arg("-C")
        .arg(temp.path())
        .arg(MEMBER))
    .context("Opening the Microsoft cabinet")?;
    let member = temp.path().join(MEMBER);
    ensure!(
        is_compiler(&member),
        "Compiler checksum mismatch. Nothing installed."
    );
    // A hard link never replaces a file that appeared meanwhile.
    fs::hard_link(&member, &target).with_context(|| format!("Installing {}", target.display()))?;
    Ok(format!("Verified and installed {}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(root: &Path, runner: Runner) -> (Config, Environment, Install) {
        let mut config = Config::default();
        config.linux.runner = runner;
        config.linux.bottle = "Orion".into();
        config.linux.crossover = root.join("CrossOver.app");
        config.linux.wine = root.join("wine/bin/wine");
        config.paths.game_dir = root.join("My game");
        for file in [
            "CrossOver.app/Contents/SharedSupport/CrossOver/bin/wine",
            "wine/bin/wine",
            "My game/game_scarlett_master.exe",
            "engine/orion.exe",
        ] {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"fixture").unwrap();
        }
        fs::create_dir_all(root.join("engine/shader-replace")).unwrap();
        fs::create_dir_all(root.join("Library/Application Support/CrossOver/Bottles/Orion"))
            .unwrap();
        let env = Environment(
            [
                ("HOME".into(), root.as_os_str().to_owned()),
                ("LARP_DLSS_PRESET".into(), "L".into()),
            ]
            .into(),
        );
        let install = Install {
            core: root.join("engine/orion.exe"),
            shaders: root.join("engine/shader-replace"),
        };
        (config, env, install)
    }

    fn arguments(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn crossover_keeps_its_own_front_end_and_bottle() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (mut config, env, install) = fixture(&root, Runner::Crossover);
        let runner = Guest::find(&config.linux, &env).unwrap();
        let ctx = LaunchContext::resolve(&mut config, env, install, runner).unwrap();
        let mut cmd = ctx.child(&config, &root, Kind::Play);
        ctx.play(&mut cmd, &config);
        assert!(
            cmd.get_program()
                .to_string_lossy()
                .ends_with("SharedSupport/CrossOver/bin/wine")
        );
        let game = guest(&root.join("My game/game_scarlett_master.exe"));
        assert_eq!(
            arguments(&cmd),
            [
                "--bottle",
                "Orion",
                &guest(&root.join("engine/orion.exe")),
                "run",
                &game,
                "--execute"
            ]
        );
        let value = |key: &str| {
            cmd.get_envs()
                .find(|(name, _)| *name == key)
                .and_then(|(_, value)| value)
        };
        assert_eq!(value("ROSETTA_ADVERTISE_AVX"), Some(OsStr::new("1")));
        assert!(value("WINEPREFIX").is_none() && value("WINEDLLOVERRIDES").is_none());
        assert!(
            value("LARP_DLSS_PRESET").is_none(),
            "a stale hook does not reach the engine"
        );
        assert_eq!(value("LARP_FRAME_GENERATION"), Some(OsStr::new("off")));
    }

    #[test]
    fn a_plain_wine_gets_its_own_prefix_and_the_builtin_direct3d() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (mut config, env, install) = fixture(&root, Runner::Wine);
        let runner = Guest::find(&config.linux, &env).unwrap();
        assert!(runner.metal_version().is_none());
        let ctx = LaunchContext::resolve(&mut config, env, install, runner).unwrap();
        let mut cmd = ctx.child(&config, &root, Kind::Shaders);
        prepare(&mut cmd, &config, false);
        cmd.env("LARP_DATA_DIR", root.join("saves"))
            .env("LARP_CACHE_DIR", root.join("cache"));
        cmd.env("LARP_MODS_DIR", r"C:\mods").env("LARP_LOG", "info");
        let cmd = seal(cmd).unwrap();
        assert_eq!(
            arguments(&cmd),
            [
                guest(&root.join("engine/orion.exe")),
                "prepare-shaders".into(),
                guest(&root.join("My game"))
            ]
        );
        let value = |key: &str| {
            cmd.get_envs()
                .find(|(name, _)| *name == key)
                .and_then(|(_, v)| v)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(value("LARP_DATA_DIR"), guest(&root.join("saves")));
        assert_eq!(
            (value("LARP_MODS_DIR").as_str(), value("LARP_LOG").as_str()),
            (r"C:\mods", "info")
        );
        assert!(value("WINEDLLOVERRIDES").contains("d3d12,d3d12core,dxgi=b"));
        assert_eq!(cmd.get_current_dir(), Some(root.join("saves").as_path()));
        assert!(root.join("saves").is_dir() && root.join("cache").is_dir());
        assert!(root.join("Library/Application Support/Orion/wine").is_dir());
    }

    #[test]
    fn a_missing_runner_bottle_or_d3dmetal_says_which_one() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (config, env, _) = fixture(&root, Runner::Crossover);
        let error = |options: &Options| Guest::find(options, &env).err().unwrap().to_string();
        for (bottle, text) in [
            ("", "Write the name"),
            ("Other", "no bottle with this name: Other"),
        ] {
            assert!(
                error(&Options {
                    bottle: bottle.into(),
                    ..config.linux.clone()
                })
                .contains(text)
            );
        }
        let own = root.join("CrossOver.app/Contents/SharedSupport/CrossOver/bin/wine");
        assert!(
            error(&Options {
                runner: Runner::Wine,
                wine: own,
                ..config.linux.clone()
            })
            .contains("belongs to CrossOver")
        );
        assert!(check_metal(None).is_err());
        assert!(
            check_metal(Some("3.0"))
                .unwrap_err()
                .to_string()
                .contains("too old")
        );
        check_metal(Some("4.0b3")).unwrap();
    }
}
