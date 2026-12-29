//! Pipelines whose blob is there and whose compiled code the driver no longer has
//! ([`crate::drivershaders`]): AMD's driver on Windows only, whose blobs are references.
//!
//! - A start that finds the driver's files changed since the last whole one passes over no
//!   pipeline for its blob ([`recheck`]): each is loaded at the menu, which takes the driver a
//!   moment where it has the code, and has it compile where it has not.
//! - A run whose loads take as long as compiles ([`SLOW_US`], [`says_lost`]) says so in the
//!   record ([`note_load`]): the next start then loads them all.
//!
//! `LARP_DRIVER_SHADERS_CHECK=0`: neither.
//!
//! After Clancy 3.1.1 (GPL-3.0-or-later), `pipeline/drivercheck.rs`, which has a preparation run
//! of its own where this engine prepares at the menu.

use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::drivershaders::{self, State};

/// A load from a blob that took this long was a compile: Clancy's authors found loads of 1 to 25 ms,
/// and none in play above 75.
const SLOW_US: u64 = 200_000;
/// How many in play, one after another ([`apart`]), say that shaders are gone: one can be a disk that slept.
const SLOW_IN_PLAY: u64 = 3;
/// And within this of the one before: a PC that stands still now and then over hours is no lost cache.
const TOGETHER: Duration = Duration::from_secs(300);
/// At the menu all the workers load at once, which a slow disk alone can hold up: there it takes
/// this many of the last [`WINDOW`].
const SLOW_BEFORE: u64 = 100;
/// The loads counted together before play; then the count begins anew.
const WINDOW: u64 = 200;

static LOADS: AtomicU64 = AtomicU64::new(0);
static SLOW: AtomicU64 = AtomicU64::new(0);
static SLOW_PLAYED: AtomicU64 = AtomicU64::new(0);
static SAID: AtomicBool = AtomicBool::new(false);

/// Whether that many slow loads, `slow` of them in this [`WINDOW`], say that the driver's shaders are gone.
fn says_lost(in_play: u64, slow: u64) -> bool {
    in_play >= SLOW_IN_PLAY || slow >= SLOW_BEFORE
}

/// This executable's file name.
fn exe() -> Option<String> {
    std::env::current_exe().ok()?.file_name()?.to_str().map(str::to_owned)
}

/// Whether this host's blobs are references, and `LARP_DRIVER_SHADERS_CHECK` leaves this on.
fn applies() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let off = std::env::var("LARP_DRIVER_SHADERS_CHECK").is_ok_and(|value| {
            matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
        });
        !off && crate::vendor::blobs_are_references()
    })
}

/// Whether this run is to load every pipeline, its blob in `dir` or not: what
/// the record there said when this run first asked.
pub(crate) fn recheck(dir: Option<&Path>) -> bool {
    static LOST: OnceLock<bool> = OnceLock::new();
    *LOST.get_or_init(|| {
        let (true, Some(dir), Some(exe)) = (applies(), dir, exe()) else { return false };
        let state = drivershaders::state(dir, &exe);
        tracing::info!(?state, "pipelines: the driver's own shader files");
        if state == State::Lost {
            tracing::warn!(
                "pipelines: the driver no longer has all the shaders it compiled for this game (its cache was emptied or \
                 made anew); every pipeline is loaded at the menu, where the driver compiles the missing ones again"
            );
        }
        state == State::Lost
    })
}

/// The end of the last slow load in play that was counted: those under way at the same time count as one, which a
/// disk or the whole PC standing still for a moment would make of them.
static COUNTED: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether a load from `began` to `ended` did not run beside the one `counted` last, which it then becomes.
fn apart(counted: &mut Option<Instant>, began: Instant, ended: Instant) -> bool {
    let apart = counted.is_none_or(|last| began >= last);
    if apart {
        *counted = Some(ended);
    }
    apart
}

/// A load from `began` that took `took` and ended well; `in_play`: after the
/// menu's preparation. A run that loads everything already ([`recheck`])
/// expects compiles there, and counts only those in play.
pub(crate) fn note_load(began: Instant, took: Duration, in_play: bool, dir: impl FnOnce() -> Option<&'static Path>) {
    let loads = LOADS.fetch_add(1, Relaxed) + 1;
    if loads % WINDOW == 0 {
        SLOW.store(0, Relaxed);
    }
    if u64::try_from(took.as_micros()).unwrap_or(u64::MAX) < SLOW_US || !applies() {
        return;
    }
    let dir = dir();
    if !in_play && recheck(dir) {
        return;
    }
    let slow = SLOW.fetch_add(1, Relaxed) + 1;
    let counts = in_play && {
        let mut counted = COUNTED.lock().unwrap_or_else(|e| e.into_inner());
        if counted.is_some_and(|last| began.saturating_duration_since(last) > TOGETHER) {
            SLOW_PLAYED.store(0, Relaxed);
        }
        apart(&mut counted, began, began + took)
    };
    let played = SLOW_PLAYED.fetch_add(counts.into(), Relaxed) + u64::from(counts);
    if !says_lost(played, slow) || SAID.swap(true, Relaxed) {
        return;
    }
    let (Some(dir), Some(exe)) = (dir, exe()) else { return };
    match drivershaders::mark_lost(dir, &exe) {
        Ok(()) => tracing::warn!(
            loads,
            slow,
            in_play = played,
            of_ms = SLOW_US / 1000,
            "pipelines: loads as long as compiles, the driver lacks shaders counted as ready; the next start loads \
             them all at the menu"
        ),
        Err(e) => tracing::debug!(error = %e, "pipelines: the driver's missing shaders are not written down"),
    }
}

/// The menu's preparation has ended: the driver's files as they are now. Not
/// in a run that found shaders gone: its word stays for the next start.
pub(crate) fn prepared(dir: Option<&Path>) {
    let (true, Some(dir), Some(exe)) = (applies(), dir, exe()) else { return };
    if SAID.load(Relaxed) {
        return;
    }
    match drivershaders::save(dir, &exe) {
        Ok(files) => {
            tracing::info!(files, rechecked = recheck(Some(dir)), "pipelines: the driver's shader files are written down");
        }
        Err(e) => tracing::warn!(error = %e, "pipelines: the driver's shader files are not written down"),
    }
}

#[cfg(test)]
mod tests {
    use super::{SLOW_BEFORE, WINDOW, apart, says_lost};
    use std::time::{Duration, Instant};

    #[test]
    fn slow_loads_side_by_side_count_as_one() {
        let (at, ms) = (Instant::now(), Duration::from_millis);
        let mut counted = None;
        assert!(apart(&mut counted, at, at + ms(300)));
        assert!(!apart(&mut counted, at + ms(100), at + ms(900)), "beside the first");
        assert!(apart(&mut counted, at + ms(300), at + ms(600)), "after it");
    }

    #[test]
    fn a_few_slow_loads_in_play_or_most_of_those_before_it_say_so() {
        assert!(!says_lost(2, 2) && says_lost(3, 3));
        assert!(!says_lost(0, SLOW_BEFORE - 1) && says_lost(0, SLOW_BEFORE));
        assert_eq!(SLOW_BEFORE, WINDOW / 2, "most of them");
    }
}
