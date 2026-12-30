//! What the settings menu shows of traced light and how it changes it: what was asked for, what
//! runs, and why it does not.

use super::{ASKED, INSTALLED, Mode, RUNNING, Refusal};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::time::{Duration, Instant};

pub(super) const NEXT_START: &str = "turn it on in the launcher and start the game again";
pub(super) const WAITS: &str = "waits for the game to make its render targets again";
pub(super) const NO_UPSCALER: &str = "needs DLSS, FSR or XeSS running";
pub(super) const NO_FRAME: &str = "no scene is being drawn";
/// A frame older than this tells nothing of now.
const RECENT: Duration = Duration::from_secs(1);

/// As of now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub asked: Mode,
    /// What the last second's frames were lit with: [`Mode::Off`] where the title's own light was
    /// kept.
    pub active: Mode,
    /// Why not all that was asked for runs.
    pub reason: Option<&'static str>,
}

static NEVER: OnceLock<&'static str> = OnceLock::new();
/// When a frame was last traced and last refused, in milliseconds from [`now`]'s start; 0: never.
static TRACED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static WHY: AtomicU8 = AtomicU8::new(0);
/// The refusals the log has, a bit each.
static SAID: AtomicU16 = AtomicU16::new(0);
const _: () = assert!(Refusal::ALL.len() <= 16);

fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

pub(super) fn never(why: &'static str) {
    let _ = NEVER.set(why);
}

/// Whether it is the first since the mode last changed.
pub(super) fn traced() -> bool {
    TRACED.swap(now(), Relaxed) == 0
}

pub(super) fn refused(why: Refusal) {
    WHY.store(why as u8, Relaxed);
    REFUSED.store(now(), Release);
    let bit = 1 << why as u8;
    if SAID.load(Relaxed) & bit == 0 && SAID.fetch_or(bit, Relaxed) & bit == 0 {
        tracing::info!(why = why.text(), "traced light: a frame kept the title's own light");
    }
}

/// Another mode is taken up: what the last one did tells nothing of it.
pub(super) fn changed() {
    TRACED.store(0, Relaxed);
    REFUSED.store(0, Relaxed);
}

/// What [`state`] is made from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Seen {
    pub(super) asked: Mode,
    pub(super) running: Mode,
    pub(super) installed: Result<(), &'static str>,
    pub(super) upscaled: bool,
    pub(super) traced: bool,
    pub(super) refused: Option<Refusal>,
}

impl Seen {
    pub(super) fn told(self) -> State {
        let Seen { asked, running, .. } = self;
        let active = if self.traced && self.upscaled { running } else { Mode::Off };
        let reason = if let (Err(why), true) = (self.installed, asked != Mode::Off) {
            Some(why)
        } else if asked != running {
            Some(WAITS)
        } else if asked == Mode::Off {
            None
        } else if !self.upscaled {
            Some(NO_UPSCALER)
        } else {
            let refused = self.refused.map(Refusal::text);
            refused.or((active == Mode::Off).then_some(NO_FRAME))
        };
        State { asked, active, reason }
    }
}

fn not_placed() -> &'static str {
    NEVER.get().copied().unwrap_or(NEXT_START)
}

pub fn state() -> State {
    let recent = |at: u64| at != 0 && now().saturating_sub(at) <= RECENT.as_millis() as u64;
    let why = Refusal::ALL.get(usize::from(WHY.load(Relaxed))).copied();
    Seen {
        asked: Mode::of(ASKED.load(Acquire)),
        running: Mode::of(RUNNING.load(Acquire)),
        installed: if INSTALLED.load(Acquire) { Ok(()) } else { Err(not_placed()) },
        upscaled: crate::dlss::answers(),
        traced: recent(TRACED.load(Relaxed)),
        refused: why.filter(|_| recent(REFUSED.load(Acquire))),
    }
    .told()
}

/// Asks for `mode` while the title runs. It is taken at the title's next frame reset, which this
/// brings about. An error leaves all as it was: the title's hooks go in only at a start that asks
/// for one of the modes, and the card has to run it.
pub fn ask(mode: Mode) -> Result<(), &'static str> {
    if !INSTALLED.load(Acquire) {
        return Err(not_placed());
    }
    super::supported(mode)?;
    ASKED.store(mode as u8, Release);
    Ok(())
}
