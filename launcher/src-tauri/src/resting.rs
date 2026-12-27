//! While the game runs the launcher gets out of its way. Once the game has a
//! window, the launcher's own window is hidden (not minimised), its page is
//! suspended, and what the page would have been told is kept here. When the
//! game's process ends, for whatever reason, everything comes back.
//!
//! This is how Orion behaves, not a setting. What keeps running is the thread
//! that drains the game's log pipe, writes the log and waits for the exit. Its
//! priority is left alone: a starved reader would stall the game's writes.

use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard},
};

use serde::Serialize;
use serde_json::value::RawValue;
use tauri::{AppHandle, Emitter, Manager};

/// As many lines as the page itself keeps (`MAX_LOG_LINES` in log-buffer.ts).
const HELD_LINES: usize = 8000;

#[derive(Default)]
struct State {
    /// A game started by this launcher is running.
    playing: bool,
    /// The window is hidden and nothing is sent to the page.
    resting: bool,
    /// The window was maximised before. A minimised one that is hidden forgets.
    maximized: bool,
    held: VecDeque<Box<RawValue>>,
}

impl State {
    fn hold(&mut self, line: Box<RawValue>) {
        if self.held.len() == HELD_LINES {
            self.held.pop_front();
        }
        self.held.push_back(line);
    }
}

static STATE: Mutex<State> = Mutex::new(State { playing: false, resting: false, maximized: false, held: VecDeque::new() });

fn state() -> MutexGuard<'static, State> {
    // A panic elsewhere must not leave the window hidden.
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One run of the game. Dropping it brings the launcher back, so an error or
/// a panic in the worker cannot leave the window hidden.
pub(crate) struct Playing(AppHandle);

impl Playing {
    /// The game's process exists. The page goes still; its window stays until
    /// the game has one of its own, so that starting up is not a blank screen.
    pub(crate) fn start(app: &AppHandle) -> Self {
        state().playing = true;
        let _ = app.emit("orion-quiet", true);
        Self(app.clone())
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        state().playing = false;
        bring_back(&self.0);
        let _ = self.0.emit("orion-quiet", false);
    }
}

pub(crate) fn resting() -> bool {
    state().resting
}

/// Hides the launcher and suspends its page. Only while the game runs: true if
/// the launcher is at rest now.
pub(crate) fn rest(app: &AppHandle) -> bool {
    let Some(window) = app.get_webview_window("main") else { return false };
    let minimized = window.is_minimized().unwrap_or(false);
    let maximized = window.is_maximized().unwrap_or(false);
    {
        let mut state = state();
        if !state.playing || state.resting {
            return state.resting;
        }
        state.resting = true;
        if !minimized {
            state.maximized = maximized;
        }
    }
    let _ = window.hide();
    #[cfg(windows)]
    webview::suspend(window);
    true
}

/// Shows the launcher: the game ended, or the player opened it again.
pub(crate) fn bring_back(app: &AppHandle) {
    let maximize = wake(app);
    // Without a window (a start from the shortcut) there is none to show.
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        if maximize {
            let _ = window.maximize();
        }
        let _ = window.set_focus();
    }
}

/// Wakes the page and hands it what was kept. True if the window was maximised.
fn wake(app: &AppHandle) -> bool {
    let (held, maximized) = {
        let mut state = state();
        if !state.resting {
            return false;
        }
        state.resting = false;
        (std::mem::take(&mut state.held), state.maximized)
    };
    #[cfg(windows)]
    if let Some(window) = app.get_webview_window("main") {
        webview::resume(&window);
    }
    if !held.is_empty() {
        let _ = app.emit("process-log", &held);
    }
    maximized
}

/// Sends log lines to the page, or keeps the newest ones until it is back.
pub(crate) fn log_lines<T: Serialize + Clone>(app: &AppHandle, lines: &[T]) {
    let mut state = state();
    if state.resting {
        for line in lines {
            if let Ok(line) = serde_json::value::to_raw_value(line) {
                state.hold(line);
            }
        }
        return;
    }
    drop(state);
    let _ = app.emit("process-log", lines);
}

#[cfg(windows)]
mod webview {
    use std::time::Duration;

    use tauri::WebviewWindow;
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
            ICoreWebView2_3, ICoreWebView2_19, ICoreWebView2Controller,
        },
        TrySuspendCompletedHandler,
    };
    use windows_core::Interface;

    /// The page gets this long to act on the hidden window before it stops.
    const SETTLE: Duration = Duration::from_millis(700);

    pub(super) fn suspend(window: WebviewWindow) {
        std::thread::spawn(move || {
            std::thread::sleep(SETTLE);
            let _ = window.with_webview(|webview| {
                // Woken meanwhile. Both this and `resume` run on the window's thread.
                if !super::resting() {
                    return;
                }
                let controller = webview.controller();
                // SAFETY: called on the web view's own thread with live interfaces.
                unsafe {
                    // Only a page that is not visible can be suspended.
                    let _ = controller.SetIsVisible(false);
                    memory_low(&controller, true);
                    if let Ok(core) = controller.CoreWebView2()
                        && let Ok(core) = core.cast::<ICoreWebView2_3>()
                    {
                        // Refused (an old runtime, a page busy) still leaves it hidden and still.
                        let _ = core.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))));
                    }
                }
                trim_own_memory();
            });
        });
    }

    pub(super) fn resume(window: &WebviewWindow) {
        let _ = window.with_webview(|webview| {
            let controller = webview.controller();
            // SAFETY: called on the web view's own thread with live interfaces.
            unsafe {
                if let Ok(core) = controller.CoreWebView2()
                    && let Ok(core) = core.cast::<ICoreWebView2_3>()
                {
                    let _ = core.Resume();
                }
                memory_low(&controller, false);
                let _ = controller.SetIsVisible(true);
            }
        });
    }

    unsafe fn memory_low(controller: &ICoreWebView2Controller, low: bool) {
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        // SAFETY: the caller is on the web view's thread.
        unsafe {
            if let Ok(core) = controller.CoreWebView2()
                && let Ok(core) = core.cast::<ICoreWebView2_19>()
            {
                let _ = core.SetMemoryUsageTargetLevel(level);
            }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_lines_keep_the_newest_and_stay_bounded() {
        let mut state = State::default();
        for i in 0..HELD_LINES + 5 {
            state.hold(serde_json::value::to_raw_value(&i).unwrap());
        }
        assert_eq!(state.held.len(), HELD_LINES);
        assert_eq!(state.held.front().unwrap().get(), "5");
        assert_eq!(state.held.back().unwrap().get(), (HELD_LINES + 4).to_string());
    }
}
