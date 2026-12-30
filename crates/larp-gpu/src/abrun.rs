//! `LARP_AB_RUN=<switch>[,<seconds>[,<blocks>]]`: one run of the title measures
//! a switch against itself turned the other way, in the same scene.
//!
//! Two runs of the title differ by more than most switches do (traffic, the
//! hour, what is cached). Here the two sides alternate while it runs, and:
//!
//! - A block is four phases, off on on off or on off off on, one kind after
//!   the other: a scene that grows steadily heavier weighs on both sides alike.
//! - What follows a change of side is left out ([`SETTLE`]).
//! - A block says nothing, and is taken again, if a frame of it is a loading
//!   pause, if it shows a menu, or if its sides drew unlike amounts.
//! - Blocks are the sample, not frames: neighbouring frames are not
//!   independent, and thousands of them make any noise look certain. The
//!   chance that blocks fall this way with a switch that does nothing is
//!   counted exactly, by turning each block's sides around in every way.
//! - `none` is a switch nothing reads: what it shows is the method's own error.
//!
//! Asked for by hand it decides nothing and saves nothing ([`crate::learn`] does both). At its end each switch goes back to
//! what the run asked for. [`Switch::NAMES`] can change while the title runs.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// After a change of side: frames in flight are still the other side's.
const SETTLE: Duration = Duration::from_millis(1000);
/// A longer frame is a loading pause or a window left aside.
const PAUSE_MS: f32 = 1000.0;
/// Draws a frame under which this is a menu.
const FEW_DRAWS: f64 = 500.0;
/// The sides of a block may differ this much in draws a frame.
const LIKE_DRAWS: f64 = 0.10;
/// Fewer frames than this on a side have no slowest hundredth.
const FEW_FRAMES: usize = 100;
/// Under this chance the blocks are taken to agree.
const CHANCE: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Switch {
    /// Nothing reads it.
    None,
    /// Threads of ours translate the lists (`LARP_DEFER_LISTS`).
    DeferLists,
    /// Translators watch 100 us before they sleep (`LARP_THIN_SPIN_US`).
    ThinSpin,
    /// Late pipelines share one wait a frame (`LARP_FRAME_WAIT_SHARED`).
    FrameWaitShared,
}

impl Switch {
    pub(crate) const NAMES: [(&'static str, Switch); 4] = [
        ("none", Switch::None),
        ("LARP_DEFER_LISTS", Switch::DeferLists),
        ("LARP_THIN_SPIN_US", Switch::ThinSpin),
        ("LARP_FRAME_WAIT_SHARED", Switch::FrameWaitShared),
    ];

    pub(crate) fn name(self) -> &'static str {
        Self::NAMES.iter().find(|n| n.1 == self).map_or("", |n| n.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Asked {
    pub(crate) switch: Switch,
    pub(crate) phase: Duration,
    pub(crate) blocks: usize,
}

fn parse(text: &str) -> Result<Asked, String> {
    let mut parts = text.split(',').map(str::trim);
    let name = parts.next().unwrap_or("");
    let switch = Switch::NAMES
        .iter()
        .find(|n| n.0.eq_ignore_ascii_case(name));
    let switch = switch
        .ok_or_else(|| format!("{name:?} cannot change while the title runs"))?
        .1;
    let mut number = |what: &str, usual: u64, least: u64, most: u64| match parts.next() {
        None | Some("") => Ok(usual),
        Some(v) => v
            .parse()
            .ok()
            .filter(|n| (least..=most).contains(n))
            .ok_or_else(|| format!("{what} is a number from {least} to {most}, not {v:?}")),
    };
    let phase = Duration::from_secs(number("seconds", 10, 3, 120)?);
    // Fewer than six blocks cannot fall under CHANCE however they fall.
    let blocks = number("blocks", 8, 6, 16)? as usize;
    Ok(Asked {
        switch,
        phase,
        blocks,
    })
}

/// One side's frames in a block.
#[derive(Default)]
struct Side {
    ms: Vec<f32>,
    draws: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Figures {
    pub(crate) mean_ms: f64,
    /// Means of the slowest hundredth and thousandth, as the panel's.
    pub(crate) one_ms: f64,
    tenth_ms: f64,
}

fn figures(ms: &[f32]) -> Option<Figures> {
    if ms.len() < FEW_FRAMES {
        return None;
    }
    let mut sorted = ms.to_vec();
    sorted.sort_unstable_by(|a, b| b.total_cmp(a));
    let mean = |n: usize| sorted[..n].iter().map(|&v| f64::from(v)).sum::<f64>() / n as f64;
    Some(Figures {
        mean_ms: mean(sorted.len()),
        one_ms: mean(sorted.len().div_ceil(100)),
        tenth_ms: mean(sorted.len().div_ceil(1000)),
    })
}

/// Why a block says nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Void {
    Pause,
    Menu,
    UnlikeScene,
    FewFrames,
}

fn judge(sides: &[Side; 2]) -> Result<[Figures; 2], Void> {
    let [Some(off), Some(on)] = [figures(&sides[0].ms), figures(&sides[1].ms)] else {
        return Err(Void::FewFrames);
    };
    let draws = [0, 1].map(|i: usize| sides[i].draws as f64 / sides[i].ms.len() as f64);
    if draws[0].min(draws[1]) < FEW_DRAWS {
        return Err(Void::Menu);
    }
    if (draws[0] - draws[1]).abs() > LIKE_DRAWS * draws[0].max(draws[1]) {
        return Err(Void::UnlikeScene);
    }
    Ok([off, on])
}

/// How the blocks agree on one figure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Verdict {
    /// How much longer frames are with the switch on (0.02: 2 %).
    pub(crate) change: f64,
    pub(crate) chance: f64,
}

impl Verdict {
    /// Of `ratios`, on over off, one for each block.
    fn of(ratios: &[f64]) -> Self {
        let logs: Vec<f64> = ratios.iter().map(|r| r.ln()).collect();
        let sum: f64 = logs.iter().sum();
        let ways = 1u32 << logs.len();
        let turned = |way: u32| -> f64 {
            logs.iter()
                .enumerate()
                .map(|(i, l)| if way >> i & 1 == 1 { -l } else { *l })
                .sum()
        };
        // The slack takes equal sums added up in another order as equal.
        let far = (0..ways)
            .filter(|&w| turned(w).abs() >= sum.abs() - 1e-12)
            .count();
        Self {
            change: (sum / logs.len() as f64).exp() - 1.0,
            chance: far as f64 / f64::from(ways),
        }
    }

    fn says(&self) -> &'static str {
        match self.change {
            _ if self.chance >= CHANCE => "no difference shown",
            c if c < 0.0 => "on is faster",
            _ => "on is slower",
        }
    }
}

pub(crate) enum Event {
    Side(bool),
    Block(Result<[Figures; 2], Void>),
    /// The blocks are done, or too many said nothing.
    Done,
}

pub(crate) struct Run {
    pub(crate) asked: Asked,
    /// Blocks begun: every second one starts with the switch on.
    block: usize,
    phase: usize,
    since: Option<Instant>,
    last: Option<(Instant, u64)>,
    sides: [Side; 2],
    paused: bool,
    kept: Vec<[Figures; 2]>,
    void: usize,
}

impl Run {
    pub(crate) fn new(asked: Asked) -> Self {
        Self {
            asked,
            block: 0,
            phase: 0,
            since: None,
            last: None,
            sides: Default::default(),
            paused: false,
            kept: Vec::new(),
            void: 0,
        }
    }

    fn on(&self) -> bool {
        (self.block % 2 == 1) != matches!(self.phase, 1 | 2)
    }

    /// A frame was presented; `drawn` counts the draws of the whole run.
    pub(crate) fn frame(&mut self, now: Instant, drawn: u64) -> Vec<Event> {
        let Some(since) = self.since else {
            self.since = Some(now);
            self.last = Some((now, drawn));
            return vec![Event::Side(self.on())];
        };
        if let Some((at, before)) = self.last.replace((now, drawn)) {
            let ms = now.duration_since(at).as_secs_f32() * 1000.0;
            self.paused |= ms > PAUSE_MS;
            // A frame belongs to the phase it began in.
            if at.duration_since(since) >= SETTLE {
                let side = &mut self.sides[usize::from(self.on())];
                side.ms.push(ms);
                side.draws += drawn.saturating_sub(before);
            }
        }
        if now.duration_since(since) < self.asked.phase {
            return Vec::new();
        }
        self.since = Some(now);
        self.phase += 1;
        let mut events = Vec::new();
        if self.phase == 4 {
            let sides = std::mem::take(&mut self.sides);
            let judged = if std::mem::take(&mut self.paused) {
                Err(Void::Pause)
            } else {
                judge(&sides)
            };
            match judged {
                Ok(both) => {
                    self.kept.push(both);
                    // A void block is taken again in the same order.
                    self.block += 1;
                }
                Err(_) => self.void += 1,
            }
            self.phase = 0;
            events.push(Event::Block(judged));
            if self.kept.len() == self.asked.blocks || self.void > 3 * self.asked.blocks {
                events.push(Event::Done);
                return events;
            }
        }
        events.push(Event::Side(self.on()));
        events
    }

    /// Whether as many blocks as asked for could be compared.
    pub(crate) fn complete(&self) -> bool {
        self.kept.len() >= self.asked.blocks
    }

    pub(crate) fn verdict(&self, of: impl Fn(&Figures) -> f64) -> Option<Verdict> {
        let ratios: Vec<f64> = self.kept.iter().map(|[off, on]| of(on) / of(off)).collect();
        (!ratios.is_empty()).then(|| Verdict::of(&ratios))
    }
}

/// Where each switch is held, in the order of [`Switch`]: 0 the run's own
/// setting, 1 off, 2 on.
static HELD: [AtomicU8; Switch::NAMES.len()] =
    [const { AtomicU8::new(0) }; Switch::NAMES.len()];

/// Holds `switch` at a side; none: the run's own setting again.
pub(crate) fn hold(switch: Switch, side: Option<bool>) {
    HELD[switch as usize].store(side.map_or(0, |on| 1 + u8::from(on)), Relaxed);
}

fn asked() -> Option<Asked> {
    static ASKED: OnceLock<Option<Asked>> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let text = std::env::var("LARP_AB_RUN")
            .ok()
            .filter(|v| !matches!(v.trim(), "" | "0" | "off"))?;
        match parse(&text) {
            Ok(asked) => {
                tracing::info!(
                    switch = asked.switch.name(),
                    phase_s = asked.phase.as_secs(),
                    blocks = asked.blocks,
                    "comparison (LARP_AB_RUN): the switch changes while the title runs"
                );
                Some(asked)
            }
            Err(error) => {
                tracing::warn!(error, "comparison (LARP_AB_RUN): not started");
                None
            }
        }
    })
}

/// What a comparison, or what was learned, has `switch` at; none: the run's
/// own setting holds.
#[inline]
pub(crate) fn side(switch: Switch) -> Option<bool> {
    match HELD[switch as usize].load(Relaxed) {
        0 => None,
        side => Some(side == 2),
    }
}

/// A frame of the title's reached the host's present.
pub(crate) fn frame(now: Instant, drawn: u64) {
    static RUN: Mutex<Option<Run>> = Mutex::new(None);
    static OVER: AtomicU8 = AtomicU8::new(0);
    // Two comparisons at once would each see the other's changes.
    let Some(asked) = asked() else {
        crate::learn::frame(now, drawn);
        return;
    };
    if OVER.load(Relaxed) != 0 {
        return;
    }
    let mut run = RUN.lock().unwrap_or_else(|e| e.into_inner());
    let run = run.get_or_insert_with(|| Run::new(asked));
    for event in run.frame(now, drawn) {
        match event {
            Event::Side(on) => hold(asked.switch, Some(on)),
            Event::Block(Ok([off, on])) => tracing::info!(
                block = run.kept.len(),
                off_ms = format_args!("{:.2}", off.mean_ms),
                on_ms = format_args!("{:.2}", on.mean_ms),
                off_one_percent_ms = format_args!("{:.2}", off.one_ms),
                on_one_percent_ms = format_args!("{:.2}", on.one_ms),
                off_tenth_percent_ms = format_args!("{:.2}", off.tenth_ms),
                on_tenth_percent_ms = format_args!("{:.2}", on.tenth_ms),
                "comparison: block"
            ),
            Event::Block(Err(why)) => tracing::info!(?why, "comparison: block taken again"),
            Event::Done => {
                hold(asked.switch, None);
                OVER.store(1, Relaxed);
                report(run);
            }
        }
    }
}

fn report(run: &Run) {
    if run.kept.len() < run.asked.blocks {
        tracing::warn!(
            kept = run.kept.len(),
            void = run.void,
            "comparison: given up, too few blocks could be compared"
        );
        return;
    }
    let figures: [(&str, fn(&Figures) -> f64); 3] = [
        ("mean", |f| f.mean_ms),
        ("slowest 1%", |f| f.one_ms),
        ("slowest 0.1%", |f| f.tenth_ms),
    ];
    for (figure, of) in figures {
        let Some(v) = run.verdict(of) else { continue };
        tracing::info!(
            switch = run.asked.switch.name(),
            figure,
            frame_time_change_percent = format_args!("{:+.2}", v.change * 100.0),
            chance = format_args!("{:.3}", v.chance),
            blocks = run.kept.len(),
            void = run.void,
            "comparison: {}",
            v.says()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(blocks: usize) -> Asked {
        Asked {
            switch: Switch::None,
            phase: Duration::from_secs(10),
            blocks,
        }
    }

    /// Plays frames until the run is done or `most` seconds have passed;
    /// `ms` gives a frame's length from the side, the second and a counter.
    fn play(
        run: &mut Run,
        most: f64,
        draws: u64,
        mut ms: impl FnMut(bool, f64, u64) -> f64,
    ) -> Vec<(f64, Event)> {
        let start = Instant::now();
        let (mut t, mut n, mut drawn, mut side) = (0.0, 0, 0, false);
        let mut events = Vec::new();
        while t < most {
            for e in run.frame(start + Duration::from_secs_f64(t), drawn) {
                if let Event::Side(on) = e {
                    side = on;
                }
                let done = matches!(e, Event::Done);
                events.push((t, e));
                if done {
                    return events;
                }
            }
            t += ms(side, t, n) / 1000.0;
            n += 1;
            drawn += draws;
        }
        events
    }

    /// Noise without a source of chance: the same run gives the same figures.
    fn noise(n: u64) -> f64 {
        let x = (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5DEE_CE66)
            .wrapping_mul(0xBF58_476D_1CE4_E5B9);
        (x >> 40) as f64 / (1u64 << 24) as f64
    }

    #[test]
    fn sides_alternate_so_that_a_steady_drift_cancels() {
        let mut run = Run::new(asked(6));
        let events = play(&mut run, 1e4, 3000, |_, _, _| 20.0);
        let sides: Vec<bool> = events
            .iter()
            .filter_map(|(_, e)| {
                if let Event::Side(on) = e {
                    Some(*on)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            sides[..8],
            [false, true, true, false, true, false, false, true]
        );
        assert!(matches!(events.last(), Some((_, Event::Done))));

        // 0.05 ms a second heavier, noisy, and a switch that does nothing.
        let mut run = Run::new(asked(8));
        play(&mut run, 1e4, 3000, |_, t, n| {
            20.0 + t * 0.05 + noise(n) * 4.0
        });
        let v = run.verdict(|f| f.mean_ms).unwrap();
        assert!(v.change.abs() < 0.005, "{v:?}");
        assert_eq!(v.says(), "no difference shown", "{v:?}");
    }

    #[test]
    fn a_small_real_change_is_found_in_the_mean_and_a_stutter_in_the_tail() {
        let mut run = Run::new(asked(8));
        play(&mut run, 1e4, 3000, |on, t, n| {
            (20.0 + t * 0.02 + noise(n) * 4.0) * if on { 0.97 } else { 1.0 }
        });
        let v = run.verdict(|f| f.mean_ms).unwrap();
        assert!((v.change + 0.03).abs() < 0.005, "{v:?}");
        assert_eq!(v.says(), "on is faster");

        // One frame in eighty is twice as long: the mean hides it.
        let mut run = Run::new(asked(8));
        play(&mut run, 1e4, 3000, |on, _, n| {
            if on && n % 80 == 0 {
                40.0
            } else {
                20.0 + noise(n)
            }
        });
        let v = run.verdict(|f| f.one_ms).unwrap();
        assert!(v.change > 0.5 && v.says() == "on is slower", "{v:?}");
    }

    #[test]
    fn pauses_menus_and_unlike_scenes_are_taken_again() {
        let mut run = Run::new(asked(6));
        let events = play(&mut run, 1e4, 3000, |_, t, _| {
            if (12.0..13.0).contains(&t) {
                1500.0
            } else {
                20.0
            }
        });
        assert!(
            events
                .iter()
                .any(|(_, e)| matches!(e, Event::Block(Err(Void::Pause))))
        );
        assert_eq!((run.kept.len(), run.void), (6, 1));

        let mut run = Run::new(asked(6));
        let events = play(&mut run, 1e4, 40, |_, _, _| 20.0);
        assert!(
            events
                .iter()
                .any(|(_, e)| matches!(e, Event::Block(Err(Void::Menu))))
        );
        assert!(
            matches!(events.last(), Some((_, Event::Done))),
            "it gives up"
        );
        assert!(run.kept.is_empty());

        let side = |draws: u64| Side {
            ms: vec![20.0; 200],
            draws: draws * 200,
        };
        assert_eq!(judge(&[side(3000), side(4000)]), Err(Void::UnlikeScene));
        assert!(judge(&[side(3000), side(3100)]).is_ok());
        assert_eq!(judge(&[Side::default(), side(3000)]), Err(Void::FewFrames));
    }

    #[test]
    fn frames_after_a_change_of_side_are_left_out() {
        let mut run = Run::new(asked(6));
        // The first 0.8 s of every phase are dreadful.
        play(&mut run, 1e4, 3000, |_, t, _| {
            if t % 10.0 < 0.8 { 100.0 } else { 20.0 }
        });
        assert!(
            run.kept.iter().flatten().all(|f| f.tenth_ms < 21.0),
            "{:?}",
            run.kept
        );
    }

    #[test]
    fn a_switch_held_leaves_the_others_alone() {
        hold(Switch::None, Some(true));
        assert_eq!(side(Switch::None), Some(true));
        assert_eq!(side(Switch::FrameWaitShared), None);
        hold(Switch::None, Some(false));
        assert_eq!(side(Switch::None), Some(false));
        hold(Switch::None, None);
        assert_eq!(side(Switch::None), None);
    }

    #[test]
    fn the_chance_is_exact() {
        // All six one way: only that and its mirror are as far. 2 of 64.
        let v = Verdict::of(&[0.98, 0.97, 0.99, 0.96, 0.98, 0.97]);
        assert_eq!(v.chance, 2.0 / 64.0);
        assert_eq!(v.says(), "on is faster");
        // Five cannot be under the limit however they fall.
        assert!(Verdict::of(&[0.5; 5]).chance >= CHANCE);
        assert_eq!(Verdict::of(&[1.0; 6]).chance, 1.0);
    }

    #[test]
    fn what_is_asked_is_read_or_refused() {
        let a = parse(" larp_defer_lists , 12 , 6 ").unwrap();
        assert_eq!(
            (a.switch, a.phase.as_secs(), a.blocks),
            (Switch::DeferLists, 12, 6)
        );
        assert_eq!(parse("none").unwrap().blocks, 8);
        for bad in ["LARP_CACHE_DIR", "", "none,1", "none,10,5", "none,x"] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        for (name, switch) in Switch::NAMES {
            assert_eq!(switch.name(), name);
        }
    }
}
