use anyhow::{Context, Result, ensure};
use std::{ffi::OsStr, process::Stdio};

/// Folders open in Finder and links in the player's browser. `open` returns
/// as soon as it has handed them over.
pub(crate) fn open(target: &OsStr) -> Result<()> {
    let out = super::command("/usr/bin/open")
        .arg(target)
        .stdin(Stdio::null())
        .output()
        .context("Opening with macOS")?;
    ensure!(
        out.status.success(),
        "open failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}

pub(crate) fn startup_error(app: &tauri::AppHandle, message: String) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
    let handle = app.clone();
    app.dialog()
        .message(message)
        .kind(MessageDialogKind::Error)
        .show(move |_| handle.exit(1));
}

/// A new version replaces the application by hand, so there is no update to undo.
pub(crate) fn offer_previous(_: &str, _: &str) -> bool {
    false
}

pub(crate) fn previous_failed(_: &str) {}

/// The language macOS shows, such as "es-MX". Applications opened from Finder
/// get no LANG.
pub(crate) fn system_language() -> Option<String> {
    let out = super::command("/usr/bin/defaults")
        .args(["read", "-g", "AppleLocale"])
        .output()
        .ok()?;
    super::locale(
        String::from_utf8(out.stdout)
            .ok()?
            .lines()
            .map(str::to_owned),
    )
}
