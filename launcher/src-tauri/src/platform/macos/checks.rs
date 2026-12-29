use super::{Environment, Install, facts, hardware};
use crate::{
    config::Config,
    pcsetup::{Check, Status, check_game_files, check_shader_replace, shaders},
};
use anyhow::{Result, ensure};
use std::path::Path;

fn memory(cache: &Path) -> Check {
    let gb = |bytes: u64| bytes as f64 / 1073741824.0;
    let ram = hardware::sysctl_number("hw.memsize").map(gb);
    let free = cache
        .ancestors()
        .find(|p| p.is_absolute() && p.is_dir())
        .and_then(|p| rustix::fs::statvfs(p).ok())
        .map(|s| gb(s.f_bavail * s.f_frsize));
    let status = if ram.is_some_and(|n| n < 15.) || free.is_some_and(|n| n < 20.) {
        Status::Warn
    } else {
        Status::Info
    };
    let text = |n: Option<f64>| n.map_or_else(|| "?".into(), |n| format!("{n:.0}"));
    Check::new(
        "memory",
        "Memory and disk",
        status,
        format!(
            "{} GB RAM. {} GB free for the shader cache.",
            text(ram),
            text(free)
        ),
    )
}

pub(crate) fn run_checks(config: &Config, root: &Path, _: &str, _: &str) -> Vec<Check> {
    let mac = hardware::mac();
    let cards: Vec<_> = hardware::cards()
        .iter()
        .map(|card| card.name.as_str())
        .collect();
    let mut checks = vec![
        Check::new(
            "gpu",
            "Graphics card",
            Status::Info,
            match cards.as_slice() {
                [] => mac.chip.clone(),
                [card] if mac.apple_silicon => {
                    format!("{card} shares the RAM, so it has no VRAM figure of its own.")
                }
                cards => cards.join(", "),
            },
        ),
        memory(&config.paths.cache_dir),
    ];
    let env = Environment::capture();
    checks.push(match env.selected_game(config) {
        Ok(exe) => crate::pcsetup::check_game_executable(&exe),
        Err(_) => check_game_files(&config.paths.game_dir),
    });
    // Without an engine the setup row already says so.
    if let Ok(install) = Install::resolve(&env, &config.paths.shader_replace)
        && install.core.parent() == Some(root)
    {
        checks.push(check_shader_replace(config, root));
    }
    let setup = match facts::blocked(mac) {
        Some(reason) => Err(reason.to_owned()),
        None => super::dry_check(config.clone()).map_err(|error| format!("{error:#}")),
    };
    // Never "ok": nobody has run this engine on a Mac.
    checks.push(match setup {
        Ok(_) => Check::new("setup", "macOS setup", Status::Warn, super::UNPROVEN),
        Err(reason) => Check::new("setup", "macOS setup", Status::Bad, reason),
    });
    checks
}

pub(crate) fn apply(id: &str, config: &Config, root: &Path) -> Result<String> {
    ensure!(id == "shaders", "Unsupported system fix: {id}");
    let install = Install::resolve(&Environment::capture(), &config.paths.shader_replace)?;
    install.validate(&config.paths.larp_exe)?;
    ensure!(
        install.core.parent() == Some(root),
        "Invalid runtime folder"
    );
    let mut resolved = config.clone();
    resolved.paths.shader_replace = install.shaders;
    let _installation = crate::instance::lock_setup(id, root, &resolved)?;
    shaders::clean_shaders(&resolved, root)
}
