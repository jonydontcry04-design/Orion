//! While the game runs the launcher steps out of its way: the page stops
//! animating, the web view is asked to give memory back, and the launcher's
//! own pages are trimmed. Everything is restored when the game ends.
//!
//! The launcher's priority is left alone on purpose: it drains the game's
//! log pipe, and a starved reader would stall the game's writes.

use tauri::{AppHandle, Emitter, Manager};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, ICoreWebView2_19,
};
use windows_core::Interface;

pub(crate) fn set(app: &AppHandle, quiet: bool) {
    let _ = app.emit("orion-quiet", quiet);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.with_webview(move |webview| {
            let level = if quiet {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            };
            // SAFETY: called on the web view's own thread with live interfaces.
            unsafe {
                if let Ok(core) = webview.controller().CoreWebView2()
                    && let Ok(core) = core.cast::<ICoreWebView2_19>()
                {
                    let _ = core.SetMemoryUsageTargetLevel(level);
                }
            }
        });
    }
    if quiet {
        trim_own_memory();
    }
}

fn trim_own_memory() {
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    // SAFETY: the pseudo handle is always valid; both sizes at the maximum
    // value ask Windows to move idle pages out, which it pages back on use.
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}
