//! What the settings menu shows of the path tracing: what was asked for, what runs, and why not.

use super::{ARMED, Profile, running};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::{Acquire, Relaxed}};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub(super) const RAW: &str = "raw reflections are on: turn them off and start the game again";
pub(super) const NO_UPSCALER: &str = "needs DLSS, FSR or XeSS running";
pub(super) const TOO_LARGE: &str = "the picture is too large: lower the resolution or the upscaler's quality";
pub(super) const REFUSED: &str = "the graphics card refused a step: update its driver";
pub(super) const PREPARING: &str = "its shaders are being prepared, longer the first time";
pub(super) const MEMORY: &str = "its memory is being made ready";
pub(super) const NO_MEMORY: &str = "not enough free video memory: lower the texture detail and start the game again";
pub(super) const NO_SCENE: &str = "the game has not told where its ray tracing scene is yet";
pub(super) const OFF: &str = "it is off";
const NO_FRAME: &str = "no scene is being drawn";
const NEXT_START: &str = "turn it on in the launcher and start the game again";
/// A frame older than this tells nothing of now, in milliseconds.
const RECENT: u64 = 1000;

/// As of now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub asked: Profile,
    /// What the last second's frames were lit with, [`Profile::Off`] for the title's own light.
    pub active: Profile,
    /// Why not what was asked for.
    pub reason: Option<&'static str>,
    /// While its passes are being made: how many are done, of how many.
    pub preparing: Option<[u32; 2]>,
}

static ASKED: AtomicU8 = AtomicU8::new(0);
static NEVER: OnceLock<&'static str> = OnceLock::new();
/// When a frame was last lit, in milliseconds from [`now`]'s start; 0: never.
static TRACED: AtomicU64 = AtomicU64::new(0);
/// Why the last one was not, and when.
static WHY: Mutex<Option<(&'static str, u64)>> = Mutex::new(None);

pub(super) fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

pub(super) fn asked(profile: Profile) {
    ASKED.store(profile as u8, Relaxed);
}
pub(super) fn never(why: &'static str) {
    let _ = NEVER.set(why);
}
pub(super) fn next_start() -> &'static str {
    NEVER.get().copied().unwrap_or(NEXT_START)
}

/// Whether it is the first lit since one was not.
pub(super) fn traced() -> bool {
    let first = TRACED.swap(now(), Relaxed) == 0;
    WHY.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() || first
}

pub(super) fn refused(why: &'static str) {
    let mut last = WHY.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_none_or(|(before, _)| before != why) {
        tracing::info!(why, "path tracing: not active");
    }
    *last = Some((why, now()));
}

/// What [`state`] is made from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Seen {
    pub(super) asked: Profile,
    pub(super) running: Profile,
    /// Whether this start took it up, or why it could not.
    pub(super) armed: Result<(), &'static str>,
    pub(super) traced: bool,
    pub(super) refused: Option<&'static str>,
}

impl Seen {
    pub(super) fn told(self) -> State {
        let Seen { asked, running, armed, traced, refused } = self;
        let active = if traced && refused.is_none() { running } else { Profile::Off };
        let reason = match armed {
            _ if asked == Profile::Off || active != Profile::Off => None,
            Err(why) => Some(why),
            Ok(()) => Some(refused.unwrap_or(NO_FRAME)),
        };
        State { asked, active, reason, preparing: (reason == Some(PREPARING)).then(super::gpu::made) }
    }
}

pub fn state() -> State {
    let recent = |at: u64| at != 0 && now().saturating_sub(at) <= RECENT;
    let why = *WHY.lock().unwrap_or_else(|e| e.into_inner());
    Seen {
        asked: Profile::of(ASKED.load(Relaxed)),
        running: running(),
        armed: if ARMED.load(Acquire) { Ok(()) } else { Err(next_start()) },
        traced: recent(TRACED.load(Relaxed)),
        refused: why.filter(|(_, at)| recent(*at)).map(|(why, _)| why),
    }
    .told()
}
