//! `tune_to_pc` in the settings, or `LARP_LEARN=1`: the engine finds out by measuring which of its own ways of
//! working is faster on this computer, and keeps it.
//!
//! Some switches help on one computer and cost on the next, and nothing known
//! beforehand tells the two apart: who translates the lists depends on what
//! the processor has left over (`crate::list::thin`, `adapt`), and watching
//! before sleeping trades processor time for wakes. So each is tried both
//! ways while the title is played, by the comparison `LARP_AB_RUN` uses
//! ([`crate::abrun`]): the sides alternate in the same scene, blocks that say
//! nothing are taken again, and the chance that a switch that does nothing
//! looks this good is counted exactly.
//!
//! - Only switches with the same picture either way are tried ([`TRIED`]).
//! - The first comparison is of a switch nothing reads. If it shows a
//!   difference, the computer is busy with something else: nothing is learned
//!   in that session.
//! - The factory side stays unless the other is clearly better ([`better`]):
//!   shorter frames by [`WORTH`], in nearly every block, and no longer
//!   slowest hundredth.
//! - A switch the user set is left as it is.
//! - What was found is kept beside the settings, for this card, driver,
//!   processor and build. If any of them changes it is measured again.
//! - A comparison costs what the slower side costs while it lasts, about
//!   three minutes a switch. Afterwards nothing runs.
//!
//! No model and no network: three comparisons and a file. Nothing leaves the
//! computer.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::abrun::{Asked, Event, Run, Switch, hold};

const SCHEMA: u32 = 1;
const PHASE: Duration = Duration::from_secs(5);
const BLOCKS: usize = 8;
/// A gain under this is not worth leaving the factory side for.
const WORTH: f64 = 0.01;
/// Stricter than the comparison's own limit: several switches are tried.
const CHANCE: f64 = 0.02;

/// The switches tried and the side each has from the factory.
const TRIED: [(Switch, bool); 2] = [(Switch::ThinSpin, false), (Switch::DeferLists, true)];

/// What was found out about one switch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    /// The side to run with.
    on: bool,
    /// How much longer frames are with the switch on, in percent.
    change_percent: f64,
    chance: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    schema: u32,
    /// The computer and the build this was measured on.
    computer: String,
    switches: BTreeMap<String, Found>,
}

impl Record {
    /// What the file says, if it is of this computer and build.
    fn read(text: &str, computer: &str) -> Option<Self> {
        let record: Self = serde_json::from_str(text).ok()?;
        (record.schema == SCHEMA && record.computer == computer).then_some(record)
    }
}

/// The side to run with after a complete comparison.
fn better(run: &Run, factory: bool) -> Option<Found> {
    if !run.complete() {
        return None;
    }
    let mean = run.verdict(|f| f.mean_ms)?;
    let slow = run.verdict(|f| f.one_ms)?;
    // As seen from the side that is not the factory's.
    let other = |change: f64| if factory { 1.0 / (1.0 + change) - 1.0 } else { change };
    let wins = other(mean.change) <= -WORTH && mean.chance < CHANCE;
    let stutters = other(slow.change) > 0.0 && slow.chance < 0.05;
    Some(Found {
        on: if wins && !stutters { !factory } else { factory },
        change_percent: mean.change * 100.0,
        chance: mean.chance,
    })
}

#[derive(Debug, PartialEq)]
enum Step {
    Hold(Switch, Option<bool>),
    Found(Switch, Found),
    /// This session teaches nothing (more).
    Stop(&'static str),
}

struct Learner {
    /// What is left to try, the last first.
    left: Vec<(Switch, bool)>,
    /// The one being tried and its factory side.
    run: Option<(Run, bool)>,
    /// The control has shown nothing, as it must.
    quiet: bool,
}

impl Learner {
    fn new(known: &Record, set_by_hand: impl Fn(Switch) -> bool) -> Self {
        let left = TRIED
            .into_iter()
            .rev()
            .filter(|t| !known.switches.contains_key(t.0.name()) && !set_by_hand(t.0))
            .collect();
        Self { left, run: None, quiet: false }
    }

    fn done(&self) -> bool {
        self.left.is_empty() && self.run.is_none()
    }

    fn frame(&mut self, now: Instant, drawn: u64) -> Vec<Step> {
        if self.done() {
            return Vec::new();
        }
        if self.run.is_none() {
            let (switch, factory) =
                if self.quiet { self.left.pop().unwrap() } else { (Switch::None, false) };
            self.run = Some((Run::new(Asked { switch, phase: PHASE, blocks: BLOCKS }), factory));
        }
        let (run, factory) = self.run.as_mut().unwrap();
        let (switch, factory) = (run.asked.switch, *factory);
        let mut steps = Vec::new();
        for event in run.frame(now, drawn) {
            match event {
                Event::Side(on) => steps.push(Step::Hold(switch, Some(on))),
                Event::Block(_) => {}
                Event::Done => {
                    let found = better(run, factory);
                    self.run = None;
                    match (switch, found) {
                        (Switch::None, Some(f)) if !f.on && f.chance >= CHANCE => {
                            self.quiet = true;
                            steps.push(Step::Hold(switch, None));
                        }
                        // Menus and loading: the same again, it costs nothing.
                        (Switch::None, None) => steps.push(Step::Hold(switch, None)),
                        (Switch::None, Some(_)) => {
                            self.left.clear();
                            steps.push(Step::Hold(switch, None));
                            steps.push(Step::Stop("the control did not come out even"));
                        }
                        (_, Some(f)) => {
                            steps.push(Step::Hold(switch, (f.on != factory).then_some(f.on)));
                            steps.push(Step::Found(switch, f));
                        }
                        // Left out of the record: the next session tries again.
                        (_, None) => {
                            steps.push(Step::Hold(switch, None));
                            steps.push(Step::Stop("too few blocks could be compared"));
                        }
                    }
                    return steps;
                }
            }
        }
        steps
    }
}

struct Learning {
    path: PathBuf,
    record: Record,
    learner: Learner,
}

static PLACE: OnceLock<(PathBuf, &'static str)> = OnceLock::new();
static NOW: Mutex<Option<Learning>> = Mutex::new(None);
static ASKED: AtomicBool = AtomicBool::new(false);
/// Nothing to do in a frame: not asked for, or all is known.
static IDLE: AtomicBool = AtomicBool::new(true);

/// Where the settings are and which build this is, before the title starts.
pub fn place(settings: &Path, build: &'static str) {
    let _ = PLACE.set((settings.with_file_name("learned.json"), build));
}

/// Turns learning on or off, at the start or while the title runs. Off also
/// lets go of what was learned: every switch is as the run was started. The
/// file stays, so that turning it on again does not measure again.
pub fn ask(on: bool) {
    if ASKED.swap(on, Relaxed) == on {
        return;
    }
    let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
    if now.take().is_some() {
        for switch in TRIED.map(|t| t.0).into_iter().chain([Switch::None]) {
            hold(switch, None);
        }
    }
    IDLE.store(!on, Relaxed);
}

fn begin() -> Option<Learning> {
    let (path, build) = PLACE.get()?;
    let (gpu, driver) = crate::cardmem::observed_device()?;
    let processor = std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default();
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    let computer = format!("{gpu} | {driver} | {processor} x{threads} | {build}");
    let record = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| Record::read(&text, &computer))
        .unwrap_or_else(|| Record { schema: SCHEMA, computer, switches: BTreeMap::new() });
    let by_hand = |switch: Switch| std::env::var_os(switch.name()).is_some();
    for (switch, factory) in TRIED {
        if let Some(found) = record.switches.get(switch.name())
            && found.on != factory
            && !by_hand(switch)
        {
            hold(switch, Some(found.on));
            tracing::info!(
                switch = switch.name(),
                on = found.on,
                "learned on this computer: not the factory side"
            );
        }
    }
    let learner = Learner::new(&record, by_hand);
    tracing::info!(left = learner.left.len(), "learning (tune_to_pc): switches still to be compared");
    Some(Learning { path: path.clone(), record, learner })
}

/// A frame of the title's reached the host's present.
pub(crate) fn frame(now: Instant, drawn: u64) {
    if IDLE.load(Relaxed) {
        return;
    }
    let mut held = NOW.lock().unwrap_or_else(|e| e.into_inner());
    // Turned off meanwhile ([`ask`] holds the lock when it says so).
    if IDLE.load(Relaxed) {
        return;
    }
    if held.is_none() {
        *held = begin();
    }
    let Some(l) = held.as_mut() else {
        IDLE.store(true, Relaxed);
        return;
    };
    for step in l.learner.frame(now, drawn) {
        match step {
            Step::Hold(switch, side) => hold(switch, side),
            Step::Found(switch, found) => {
                tracing::info!(
                    switch = switch.name(),
                    on = found.on,
                    frame_time_change_percent = format_args!("{:+.2}", found.change_percent),
                    chance = format_args!("{:.3}", found.chance),
                    "learned: this side is kept"
                );
                l.record.switches.insert(switch.name().into(), found);
                let (path, record) = (l.path.clone(), l.record.clone());
                // The frame does not wait for the disk.
                let _ = std::thread::Builder::new().name("learned".into()).spawn(move || {
                    if let Err(error) = crate::cardmem::save(&path, &record) {
                        tracing::warn!(%error, "what was learned could not be saved");
                    }
                });
            }
            Step::Stop(why) => tracing::info!(why, "learning: the factory side stays"),
        }
    }
    if l.learner.done() {
        IDLE.store(true, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays until nothing is left to learn. `ms` is a frame's length by the
    /// switch being compared, its side and the frame's number.
    fn play(l: &mut Learner, draws: u64, ms: impl Fn(Switch, bool, u64) -> f64) -> Vec<Step> {
        let start = Instant::now();
        let (mut t, mut n, mut drawn) = (0.0, 0u64, 0);
        let mut at = (Switch::None, false);
        let mut steps = Vec::new();
        while !l.done() && t < 2e4 {
            for step in l.frame(start + Duration::from_secs_f64(t), drawn) {
                if let Step::Hold(switch, Some(on)) = step {
                    at = (switch, on);
                }
                steps.push(step);
            }
            t += ms(at.0, at.1, n) / 1000.0;
            n += 1;
            drawn += draws;
        }
        steps
    }

    fn noise(n: u64) -> f64 {
        let x = (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5DEE_CE66)
            .wrapping_mul(0xBF58_476D_1CE4_E5B9);
        (x >> 40) as f64 / (1u64 << 24) as f64
    }

    fn found(steps: &[Step], switch: Switch) -> Option<Found> {
        steps.iter().find_map(|s| match s {
            Step::Found(of, f) if *of == switch => Some(*f),
            _ => None,
        })
    }

    fn fresh() -> Learner {
        Learner::new(&Record::default(), |_| false)
    }

    #[test]
    fn a_faster_side_is_kept_and_an_even_one_leaves_the_factory() {
        let steps = play(&mut fresh(), 3000, |switch, on, n| {
            let gain = if switch == Switch::ThinSpin && on { 0.96 } else { 1.0 };
            (20.0 + noise(n) * 2.0) * gain
        });
        assert!(found(&steps, Switch::ThinSpin).unwrap().on);
        assert!(found(&steps, Switch::DeferLists).unwrap().on);
        // The winner stays held and the other goes back to the run's setting.
        let last = |of| {
            steps.iter().rev().find_map(|s| match s {
                Step::Hold(switch, side) if *switch == of => Some(*side),
                _ => None,
            })
        };
        assert_eq!(last(Switch::ThinSpin), Some(Some(true)));
        assert_eq!(last(Switch::DeferLists), Some(None));
        assert_eq!(last(Switch::None), Some(None));
    }

    #[test]
    fn a_factory_side_that_loses_is_left() {
        let steps = play(&mut fresh(), 3000, |switch, on, n| {
            let cost = if switch == Switch::DeferLists && on { 1.05 } else { 1.0 };
            (20.0 + noise(n) * 2.0) * cost
        });
        assert!(!found(&steps, Switch::DeferLists).unwrap().on);
    }

    #[test]
    fn a_shorter_mean_with_stutter_is_refused() {
        let steps = play(&mut fresh(), 3000, |switch, on, n| match (switch, on) {
            (Switch::ThinSpin, true) if n % 60 == 0 => 45.0,
            (Switch::ThinSpin, true) => 19.0 + noise(n),
            _ => 20.0 + noise(n),
        });
        let f = found(&steps, Switch::ThinSpin).unwrap();
        assert!(f.change_percent < -1.0 && f.chance < CHANCE, "{f:?}");
        assert!(!f.on);
    }

    #[test]
    fn a_disturbed_control_teaches_nothing() {
        let steps = play(&mut fresh(), 3000, |switch, on, n| {
            let other = if switch == Switch::None && on { 1.1 } else { 1.0 };
            (20.0 + noise(n)) * other
        });
        assert!(steps.iter().any(|s| matches!(s, Step::Stop(_))));
        assert!(!steps.iter().any(|s| matches!(s, Step::Found(..))));
    }

    #[test]
    fn a_menu_teaches_nothing() {
        let steps = play(&mut fresh(), 40, |_, _, _| 20.0);
        assert!(!steps.iter().any(|s| matches!(s, Step::Found(..) | Step::Stop(_))));
        // It waits for the world and changes nothing meanwhile.
        assert!(steps.iter().all(|s| matches!(s, Step::Hold(Switch::None, _))));
    }

    #[test]
    fn asked_for_and_not_again() {
        assert!(IDLE.load(Relaxed), "off unless asked for");
        ask(true);
        assert!(!IDLE.load(Relaxed));
        hold(Switch::ThinSpin, Some(true));
        *NOW.lock().unwrap() = Some(Learning {
            path: PathBuf::new(),
            record: Record::default(),
            learner: fresh(),
        });
        ask(false);
        assert!(IDLE.load(Relaxed) && NOW.lock().unwrap().is_none());
        assert_eq!(crate::abrun::side(Switch::ThinSpin), None);
    }

    #[test]
    fn what_is_known_or_set_by_hand_is_not_tried() {
        let mut known = Record::default();
        let f = Found { on: true, change_percent: -3.0, chance: 0.008 };
        known.switches.insert(Switch::ThinSpin.name().into(), f);
        assert_eq!(Learner::new(&known, |_| false).left, [(Switch::DeferLists, true)]);
        assert!(Learner::new(&known, |s| s == Switch::DeferLists).done());
        // Nothing to try: not even the control runs.
        assert!(Learner::new(&known, |_| true).frame(Instant::now(), 0).is_empty());
    }

    #[test]
    fn a_record_is_read_only_on_the_computer_it_is_of() {
        let mut record = Record { schema: SCHEMA, computer: "card | build".into(), ..Record::default() };
        let f = Found { on: false, change_percent: 2.5, chance: 0.016 };
        record.switches.insert(Switch::DeferLists.name().into(), f);
        let text = serde_json::to_string(&record).unwrap();
        assert_eq!(Record::read(&text, "card | build"), Some(record));
        assert_eq!(Record::read(&text, "card | other build"), None);
        assert_eq!(Record::read("{}", "card | build"), None);
        assert_eq!(Record::read("not json", "card | build"), None);
    }
}
