//! The launcher is native here. The engine is a Windows program, so playing
//! depends on a runner the player already has, and nobody has proven it yet.
pub(crate) mod checks;
mod desktop;
mod facts;
mod hardware;
pub(crate) mod instance;
mod paths;
mod runner;
pub(crate) mod shortcut;
pub(crate) use super::unix::*;
pub(crate) use desktop::{offer_previous, open, previous_failed, startup_error, system_language};
pub(crate) use hardware::{detect, primary_display, sysctl_number, sysctl_text};
pub(crate) use paths::*;
pub(crate) use runner::*;

use crate::config::Config;
use anyhow::{Result, bail};
use std::{path::Path, process::Command};

pub(crate) const SYSTEM: &str = "macOS";
pub(super) const UNPROVEN: &str = "Files and runner found, but the engine has not been adapted to macOS or tested on it. The game may not start.";

pub(crate) fn displays() -> Vec<crate::displays::Screen> {
    Vec::new()
}
pub(crate) fn command(path: impl AsRef<std::ffi::OsStr>) -> Command {
    Command::new(path)
}
pub(crate) fn run_nvprofile_elevated(_: &Path, _: &Path) -> bool {
    false
}
pub(crate) fn ensure_nvprofile(_: &Path, _: &Path, _: &mut crate::process::Output) {}
pub(crate) fn setup_preview(_: &str, _: bool, _: &Config) -> Result<serde_json::Value> {
    bail!("Reviewed PC changes are available on Windows only")
}
pub(crate) fn setup_apply(
    _: &str,
    _: bool,
    _: &str,
    _: &Config,
) -> Result<crate::pcsetup::pagefile::Outcome> {
    bail!("Reviewed PC changes are available on Windows only")
}
/// No earlier launcher ran on macOS, so there is nothing to import.
pub(crate) fn ready(_: &Path) -> Result<()> {
    Ok(())
}
pub(crate) fn accept(_: &Path, _: bool) -> Result<Config> {
    bail!("No pending settings import")
}
pub(crate) fn dry_check(c: Config) -> Result<String> {
    crate::process::dry_check(c)
}

pub(crate) fn host_facts(_: &Path, c: &Config, mut f: super::Capabilities) -> super::Capabilities {
    f.update_mode = "manual";
    f.archive = if cfg!(target_arch = "aarch64") {
        "Orion-macos-arm64.dmg"
    } else {
        "Orion-macos-x64.dmg"
    };
    f.profile = false;
    f.agility = false;
    f.shortcut = false;
    f.actions = vec![
        "play",
        "shaders",
        "checkSetup",
        "installCompiler",
        "releases",
    ];
    f.required_checks = vec!["gamefiles", "shaders", "shader-folder", "setup"];
    f.runner_choices = vec!["crossover", "wine"];
    f.default_pins = Options::default().pins;
    f.pickers = vec![
        ("gameDir", "fileOrDirectory"),
        ("crossover", "file"),
        ("wine", "file"),
        ("winePrefix", "directory"),
    ];
    f.key_hints = vec![("search", "⌘K")];
    let env = Environment::capture();
    let mut effective = c.paths.clone();
    if let Err(error) = env.resolve_state(&mut effective) {
        f.messages.push(("repairPaths", error.to_string()));
    } else {
        f.data_dir = effective.data_dir;
        f.cache_dir = effective.cache_dir;
    }
    f.prefixes = c
        .linux
        .prefix(&env)
        .ok()
        .map(|prefix| [prefix.clone(), prefix]);
    match Install::resolve(&env, &c.paths.shader_replace) {
        Ok(install) => {
            if let Err(error) = install.validate(&c.paths.larp_exe) {
                f.messages.push(("coreConflict", error.to_string()));
            }
            f.runtime_dir = install.core.parent().map(Path::to_owned);
            f.core = install.core;
            f.shader_dir = Some(install.shaders);
        }
        Err(error) => {
            f.runtime_dir = None;
            f.shader_dir = None;
            f.messages.push(("repairInstall", format!("{error:#}")));
        }
    }
    f
}
