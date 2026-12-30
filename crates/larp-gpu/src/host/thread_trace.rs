//! Which threads of the process ran during a long frame, the title's own
//! included (`LARP_LOG_HITCH_DETAIL=1` with `LARP_HITCH_MS`; nothing
//! otherwise).
//!
//! The slots of `HITCH_US` time the layer's own steps. A long frame in
//! which none of them is long was spent in the title's threads, or waiting
//! for something outside the process, and the slots cannot tell those
//! apart. The processor time of every thread over the frame can: a thread
//! that ran for the whole interval was working, the presenting thread that
//! ran for a fraction of it was waiting, and an interval in which no
//! thread ran more than usual was lost outside the process.
//!
//! A lister thread finds the process's threads once a second, off the
//! frame's path, since a snapshot walks every thread of the system. The
//! presenting thread reads each known thread's cycle counter once per
//! frame. A thread that starts and ends between two listings is not seen.
//!
//! Every [`WINDOW`] frames one more line gives the same over the window,
//! with the processors the whole system kept busy: the level a long frame
//! is to be read against, and whether other programs took part.

//!
//! The title's waits are the other half: its threads wait for one another
//! with the system's calls (events and semaphores, condition variables,
//! locks), which the layer passes on. While long frames are traced, each
//! such call is timed by thread, kind and the place in the title that made
//! it ([`waited`]), so a presenting thread that was not on a processor is
//! seen either waiting at a named place or, with neither, ready to run and
//! not given a processor (or held inside a call that is not timed).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The kinds of wait [`waited`] is told of, by index.
pub(super) const WAIT_KINDS: [&str; 7] =
    ["WaitForSingleObject", "WaitForMultipleObjects", "condition variable", "WaitOnAddress", "critical section", "SRW lock", "Sleep"];

/// One thread's waits of one kind at one place.
struct WaitSlot {
    key: AtomicU64,
    calls: AtomicU64,
    ns: AtomicU64,
    /// Of `ns`, the time from the signal that ended a wait to the waiter
    /// running again: with a free processor, microseconds.
    wake_ns: AtomicU64,
    /// The thread whose signal ended the last wait; 0: not seen.
    emitter: AtomicU64,
}

impl WaitSlot {
    const EMPTY: Self = Self {
        key: AtomicU64::new(0),
        calls: AtomicU64::new(0),
        ns: AtomicU64::new(0),
        wake_ns: AtomicU64::new(0),
        emitter: AtomicU64::new(0),
    };
}

/// The last signal of an object the title's threads wait for (an event or
/// semaphore handle, the address of a condition variable, a lock or a
/// watched word): who gave it and when.
struct Signal {
    object: AtomicU64,
    /// The thread's id above [`SIGNAL_TIME_BITS`] bits of microseconds
    /// since [`epoch`].
    by: AtomicU64,
}

const SIGNAL_SLOTS: usize = 4096;
const SIGNAL_TIME_BITS: u32 = 40;
static SIGNALS: [Signal; SIGNAL_SLOTS] = [const { Signal { object: AtomicU64::new(0), by: AtomicU64::new(0) } }; SIGNAL_SLOTS];

fn epoch() -> std::time::Instant {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(std::time::Instant::now)
}

fn signal_slot(signals: &[Signal], object: u64, claim: bool) -> Option<&Signal> {
    let len = signals.len();
    let mut at = (object.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize % len;
    for _ in 0..8 {
        let slot = &signals[at];
        let found = match slot.object.load(Relaxed) {
            known if known == object => true,
            0 if claim => match slot.object.compare_exchange(0, object, Relaxed, Relaxed) {
                Ok(_) => true,
                Err(other) => other == object,
            },
            _ => false,
        };
        if found {
            return Some(slot);
        }
        at = (at + 1) % len;
    }
    None
}

fn note_signal(signals: &[Signal], object: u64, tid: u32, us: u64) {
    if let Some(slot) = signal_slot(signals, object, true) {
        slot.by.store(u64::from(tid & 0xFF_FFFF) << SIGNAL_TIME_BITS | us & ((1 << SIGNAL_TIME_BITS) - 1), Relaxed);
    }
}

/// Who last signalled `object` and when, in microseconds since the epoch.
fn last_signal(signals: &[Signal], object: u64) -> Option<(u32, u64)> {
    let by = signal_slot(signals, object, false)?.by.load(Relaxed);
    (by != 0).then_some(((by >> SIGNAL_TIME_BITS) as u32, by & ((1 << SIGNAL_TIME_BITS) - 1)))
}

/// Of a wait from `began_us` to `ended_us`, the part after the signal
/// that ended it, and who gave it: only a signal given during the wait
/// by another thread counts. One given before the wait began did not keep
/// the waiter, and one of its own is not a wake.
fn wake_of(signal: Option<(u32, u64)>, waiter: u32, began_us: u64, ended_us: u64) -> Option<(u32, u64)> {
    let (by, at_us) = signal?;
    (by != waiter & 0xFF_FFFF && at_us >= began_us && at_us <= ended_us).then(|| (by, ended_us - at_us))
}

/// The calling thread of the title signalled `object`.
pub(super) fn signalled(object: usize) {
    if object != 0 {
        note_signal(&SIGNALS, object as u64, os::current_thread(), epoch().elapsed().as_micros() as u64);
    }
}

const WAIT_SLOTS: usize = 8192;
static WAITS: [WaitSlot; WAIT_SLOTS] = [WaitSlot::EMPTY; WAIT_SLOTS];
/// Waits that found no slot.
static WAITS_DROPPED: AtomicU64 = AtomicU64::new(0);

/// A slot's key: never 0, since a thread id is not.
fn wait_key(tid: u32, kind: usize, place: usize) -> u64 {
    u64::from(tid & 0xFF_FFFF) << 40 | (kind as u64 & 0xF) << 36 | (place as u64 & 0xF_FFFF_FFFF)
}

fn key_parts(key: u64) -> (u32, usize, usize) {
    ((key >> 40) as u32, (key >> 36 & 0xF) as usize, (key & 0xF_FFFF_FFFF) as usize)
}

fn note_wait(slots: &[WaitSlot], dropped: &AtomicU64, key: u64, ns: u64, wake: Option<(u32, u64)>) {
    let len = slots.len();
    let mut at = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize % len;
    for _ in 0..16 {
        let slot = &slots[at];
        let found = match slot.key.compare_exchange(0, key, Relaxed, Relaxed) {
            Ok(_) => true,
            Err(other) => other == key,
        };
        if found {
            slot.calls.fetch_add(1, Relaxed);
            slot.ns.fetch_add(ns, Relaxed);
            if let Some((by, wake_us)) = wake {
                slot.wake_ns.fetch_add((wake_us * 1000).min(ns), Relaxed);
                slot.emitter.store(u64::from(by), Relaxed);
            }
            return;
        }
        at = (at + 1) % len;
    }
    dropped.fetch_add(1, Relaxed);
}

/// The calling thread of the title waited since `began` in a call of
/// `kind` (an index of [`WAIT_KINDS`]) made from `place` in the title's
/// image, for `object` (0: none that a signal is known by).
pub(super) fn waited(kind: usize, place: usize, object: usize, began: std::time::Instant) {
    let ended = std::time::Instant::now();
    let ns = ended.duration_since(began).as_nanos() as u64;
    let tid = os::current_thread();
    // Shorter than this no signal is looked up: the thread did not block
    // for long enough to matter, and most calls end here.
    let wake = if object != 0 && ns >= 20_000 {
        let origin = epoch();
        let us = |at: std::time::Instant| at.saturating_duration_since(origin).as_micros() as u64;
        wake_of(last_signal(&SIGNALS, object as u64), tid, us(began), us(ended))
    } else {
        None
    };
    let key = wait_key(tid, kind, place);
    note_wait(&WAITS, &WAITS_DROPPED, key, ns, wake);
    if ns >= MAIN_WAIT_NS && object != 0 && u64::from(tid & 0xFF_FFFF) == MAIN_TID.load(Relaxed) && wake.is_some() {
        MAIN_AWAITS.store(object as u64, Relaxed);
    }
    if ns >= EVENT_LEAST_NS {
        let ended_us = ended.saturating_duration_since(epoch()).as_micros() as u64;
        note_event(&TIMELINE, &TIMELINE_NEXT, key, ended_us, ns / 1000, wake.map_or(0, |(by, _)| by));
    }
}

/// One thread's waits at one place over an interval, for the report.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct WaitRow {
    pub tid: u32,
    /// The thread whose signal ended the last of the waits; 0: not seen.
    pub emitter_tid: u32,
    pub thread: String,
    pub presenter: bool,
    pub kind: usize,
    pub place: usize,
    pub ms: f64,
    pub calls: u64,
    /// Milliseconds per frame over earlier frames that were not long.
    pub usual_ms: f64,
    /// Of `ms`, the time between the signals that ended the waits and the
    /// thread running again.
    pub wake_ms: f64,
    /// The thread that gave the last of those signals; empty: not seen.
    pub emitter: String,
}

fn wait_text(row: &WaitRow, with_thread: bool) -> String {
    let thread = if with_thread { format!("{} ", row.thread) } else { String::new() };
    let woken = if row.emitter.is_empty() { String::new() } else { format!(" woken by {} then {:.1}ms to run", row.emitter, row.wake_ms) };
    format!(
        "{thread}{} +{:#x} {:.1}ms x{} (usual {:.1}ms){woken}",
        WAIT_KINDS.get(row.kind).copied().unwrap_or("wait"),
        row.place,
        row.ms,
        row.calls,
        row.usual_ms
    )
}

/// The presenting thread's waits, longest first, and the other threads'
/// that exceeded their usual by most. A wait that began in an earlier
/// frame counts whole in the frame it ended in, so one is capped at
/// `dt_ms` when it is compared.
fn waits_text(rows: &mut [WaitRow], dt_ms: f64) -> (String, String) {
    rows.sort_by(|a, b| b.ms.total_cmp(&a.ms));
    let own: Vec<String> = rows.iter().filter(|row| row.presenter).take(4).map(|row| wait_text(row, false)).collect();
    let over = |row: &WaitRow| row.ms.min(dt_ms) - row.usual_ms.min(dt_ms);
    let mut others: Vec<&WaitRow> = rows.iter().filter(|row| !row.presenter && over(row) >= 1.).collect();
    others.sort_by(|a, b| over(b).total_cmp(&over(a)));
    let others: Vec<String> = others.into_iter().take(6).map(|row| wait_text(row, true)).collect();
    (own.join("; "), others.join("; "))
}

/// Who the presenting thread waited for, and who that thread waited for
/// in turn: each thread's time on a processor and its longest wait that
/// ended in the interval, followed to the thread that ended it.
fn chain(start: u32, rows: &[WaitRow], cpu: &[(u32, f64)], name: &dyn Fn(u32) -> String, dt_ms: f64) -> String {
    let mut text = String::new();
    let mut seen: Vec<u32> = Vec::new();
    let mut tid = start;
    while seen.len() < 4 && !seen.contains(&tid) {
        seen.push(tid);
        if !text.is_empty() {
            text.push_str(" <- ");
        }
        text.push_str(&name(tid));
        match cpu.iter().find(|&&(known, _)| known == tid) {
            Some(&(_, ms)) => text.push_str(&format!(" ran {ms:.1}ms")),
            None => text.push_str(" ran ?"),
        }
        let longest = rows.iter().filter(|row| row.tid == tid && row.calls != 0).max_by(|a, b| a.ms.total_cmp(&b.ms));
        let Some(wait) = longest else { break };
        text.push_str(&format!(
            ", waited {:.1}ms at {} +{:#x}",
            wait.ms.min(dt_ms),
            WAIT_KINDS.get(wait.kind).copied().unwrap_or("wait"),
            wait.place
        ));
        if wait.emitter_tid == 0 {
            break;
        }
        tid = wait.emitter_tid;
    }
    text
}

/// One wait of the title's that lasted long enough to matter, for the
/// order of events inside a long frame.
struct Event {
    /// When it ended, in microseconds since [`epoch`]; 0: empty.
    ended_us: AtomicU64,
    /// The slot key of [`wait_key`]: thread, kind and place.
    key: AtomicU64,
    /// Its length in microseconds above the id of the thread that ended it.
    length: AtomicU64,
}

const EVENTS: usize = 8192;
/// Waits shorter than this are summed with the others but not kept one by one.
const EVENT_LEAST_NS: u64 = 300_000;
static TIMELINE: [Event; EVENTS] =
    [const { Event { ended_us: AtomicU64::new(0), key: AtomicU64::new(0), length: AtomicU64::new(0) } }; EVENTS];
static TIMELINE_NEXT: AtomicU64 = AtomicU64::new(0);

fn note_event(events: &[Event], next: &AtomicU64, key: u64, ended_us: u64, us: u64, by: u32) {
    let event = &events[next.fetch_add(1, Relaxed) as usize % events.len()];
    // Emptied first, so that a reader never pairs an old end with new values.
    event.ended_us.store(0, Relaxed);
    event.key.store(key, Relaxed);
    event.length.store(u64::from(by & 0xFF_FFFF) << 40 | us.min((1 << 40) - 1), Relaxed);
    event.ended_us.store(ended_us.max(1), Relaxed);
}

/// A wait of the timeline: thread, kind, place, start and end since the
/// frame began in milliseconds, and the thread that ended it (0: unseen).
#[derive(Clone, Debug, PartialEq)]
struct Waited {
    tid: u32,
    kind: usize,
    place: usize,
    from_ms: f64,
    to_ms: f64,
    by: u32,
}

/// The kept waits of `threads` that ended in the frame from `began_us` to
/// `ended_us`, in the order they began.
fn timeline(events: &[Event], threads: &[u32], began_us: u64, ended_us: u64) -> Vec<Waited> {
    let mut found = Vec::new();
    for event in events {
        let end = event.ended_us.load(Relaxed);
        if end <= began_us || end > ended_us {
            continue;
        }
        let (tid, kind, place) = key_parts(event.key.load(Relaxed));
        let length = event.length.load(Relaxed);
        // Written under a reader: the end was emptied or replaced meanwhile.
        if event.ended_us.load(Relaxed) != end || !threads.contains(&tid) {
            continue;
        }
        let us = length & ((1 << 40) - 1);
        let to_ms = (end - began_us) as f64 / 1e3;
        found.push(Waited { tid, kind, place, from_ms: to_ms - us as f64 / 1e3, to_ms, by: (length >> 40) as u32 });
    }
    found.sort_by(|a, b| a.from_ms.total_cmp(&b.from_ms));
    found
}

/// The timeline as text. A wait that began before the frame has a
/// negative start.
fn timeline_text(waits: &[Waited], keep: usize) -> String {
    let mut text = String::new();
    for wait in waits.iter().take(keep) {
        if !text.is_empty() {
            text.push_str("; ");
        }
        let by = if wait.by == 0 { String::new() } else { format!(" by #{}", wait.by) };
        text.push_str(&format!(
            "#{} {:.1}..{:.1} {} +{:#x}{by}",
            wait.tid,
            wait.from_ms,
            wait.to_ms,
            WAIT_KINDS.get(wait.kind).copied().unwrap_or("wait"),
            wait.place
        ));
    }
    text
}

/// When the last present was counted, in microseconds since [`epoch`]; 0:
/// none yet. The watcher samples the threads of [`WATCHED`] once a frame
/// has gone on for the long-frame threshold after it.
static PRESENT_US: AtomicU64 = AtomicU64::new(0);
/// The presenting thread, the thread that last ended its longest wait,
/// and the one that ended that thread's: the frame's chain, to sample.
static WATCHED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// The title's main thread, and what it last waited on for long: the
/// step of the frame that another thread of the title's ends for it.
static MAIN_TID: AtomicU64 = AtomicU64::new(0);
static MAIN_AWAITS: AtomicU64 = AtomicU64::new(0);
/// A wait of the main thread's this long names what it waits on.
const MAIN_WAIT_NS: u64 = 5_000_000;
/// A signal on it this long after the one before is late, or sooner if `LARP_HITCH_MS` asks for shorter frames.
const AWAITED_LATE_US: u64 = 45_000;

/// Of the main thread's waits in a frame, the longest and who ended it.
fn awaited(waits: &[Waited], main: u32) -> Option<&Waited> {
    waits.iter().filter(|wait| wait.tid == main && wait.by != 0).max_by(|a, b| (a.to_ms - a.from_ms).total_cmp(&(b.to_ms - b.from_ms)))
}

/// The reader's side of a wait slot.
#[derive(Clone, Copy, Default)]
struct WaitSeen {
    usual_ms: f64,
    window_ns: u64,
    window_calls: u64,
    window_wake_ns: u64,
}

/// One thread's share of the interval, for the report.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub name: String,
    /// Part of the interval the thread was on a processor, 0 to 1.
    pub share: f64,
    /// The same over earlier frames that were not long.
    pub usual: f64,
}

pub(super) struct Sample {
    /// Milliseconds on a processor: the presenting thread, and all threads.
    pub presenter_ms: f64,
    pub process_ms: f64,
    /// Threads on a processor for at least a twentieth of the interval.
    pub running: usize,
    pub threads: usize,
    pub page_faults: u64,
    /// The busiest threads, busiest first.
    pub top: String,
    /// Who the presenting thread waited for, and that thread in turn.
    pub chain: String,
    /// The main thread's longest wait of the frame and the thread that
    /// ended it: what that one ran and waited for meanwhile.
    pub main_awaited: String,
    /// The waits of the chain's threads that ended in the frame, each
    /// with its start and end since the frame began, in order.
    pub timeline: String,
    /// The presenting thread's time in the title's timed waits, and what
    /// is left of the interval after that and its time on a processor.
    pub presenter_wait_ms: f64,
    /// Of its waits, the time between the signal and running again.
    pub presenter_wake_ms: f64,
    pub presenter_other_ms: f64,
    pub presenter_waits: String,
    pub other_waits: String,
}

/// The part of `tsc` cycles a thread's `cycles` are. A counter that went
/// backwards or an empty interval reads as none.
fn share(cycles: u64, tsc: u64) -> f64 {
    if tsc == 0 { 0. } else { (cycles as f64 / tsc as f64).min(1.) }
}

/// How fast the usual share follows a frame's.
const USUAL_STEP: f64 = 1. / 32.;

fn usual_after(usual: f64, share: f64) -> f64 {
    usual + (share - usual) * USUAL_STEP
}

/// The `keep` busiest rows as text: milliseconds of `dt_ms` on a
/// processor, and the usual share next to this frame's.
fn top(rows: &mut [Row], dt_ms: f64, keep: usize) -> String {
    rows.sort_by(|a, b| b.share.total_cmp(&a.share));
    let mut text = String::new();
    for row in rows.iter().take(keep).filter(|row| row.share > 0.) {
        if !text.is_empty() {
            text.push_str("; ");
        }
        text.push_str(&format!(
            "{} {:.1}ms {:.0}% (usual {:.0}%)",
            row.name,
            row.share * dt_ms,
            row.share * 100.,
            row.usual * 100.
        ));
    }
    text
}

/// Frames between two lines about the level of work.
const WINDOW: u32 = 300;

/// Whose a thread is, by its name: the title's, the layer's, or another
/// module's in the process (a mod, the system's own workers).
fn owner(name: &str) -> &'static str {
    let name = name.trim_start_matches('*');
    if name.starts_with("title") {
        "title"
    } else if ["larp", "orion", "dstorage"].iter().any(|own| name.starts_with(own)) {
        "layer"
    } else {
        "other"
    }
}

/// The processors each owner kept busy, and the layer's by kind of
/// thread (its name without the number that tells its workers apart).
fn by_owner(rows: &[Row]) -> (String, String) {
    let mut owners = [("title", 0.), ("layer", 0.), ("other", 0.)];
    let mut kinds: Vec<(String, f64)> = Vec::new();
    for row in rows {
        let whose = owner(&row.name);
        owners.iter_mut().find(|(name, _)| *name == whose).unwrap().1 += row.share;
        if whose == "layer" {
            let name = row.name.trim_start_matches('*');
            let name = name.split('#').next().unwrap_or(name);
            let kind = name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches(['-', ' ']);
            match kinds.iter_mut().find(|(known, _)| known == kind) {
                Some(found) => found.1 += row.share,
                None => kinds.push((kind.to_owned(), row.share)),
            }
        }
    }
    kinds.sort_by(|a, b| b.1.total_cmp(&a.1));
    let text = |parts: &[(String, f64)]| parts.iter().map(|(name, n)| format!("{name} {n:.2}")).collect::<Vec<_>>().join("; ");
    let owners: Vec<(String, f64)> = owners.iter().map(|&(name, n)| (name.to_owned(), n)).collect();
    kinds.retain(|(_, n)| *n >= 0.005);
    kinds.truncate(8);
    (text(&owners), text(&kinds))
}

/// What a window of frames kept busy, in processors.
pub(super) struct Level {
    pub frames: u32,
    /// Processors by owner, and the layer's by kind of thread.
    pub owners: String,
    pub layer: String,
    pub process: f64,
    /// All programs together, this one included; `None` if unknown.
    pub system: Option<f64>,
    pub presenter: f64,
    pub threads: usize,
    pub page_faults: u64,
    pub top: String,
    /// The presenting thread's waits per frame, and all of them together.
    pub presenter_wait_ms: f64,
    /// Per frame, the time between a signal and its waiter running again:
    /// the presenting thread's, and all the title's threads' together.
    pub presenter_wake_ms: f64,
    pub all_wake_ms: f64,
    pub presenter_waits: String,
    pub waits_dropped: u64,
}

struct Tracked {
    tid: u32,
    handle: usize,
    name: String,
    cycles: u64,
    usual: f64,
    /// Cycles since the window began.
    window: u64,
}

struct State {
    threads: Vec<Tracked>,
    tsc: u64,
    faults: u64,
    window_frames: u32,
    window_tsc: u64,
    window_faults: u64,
    window_presenter: u64,
    /// The system's busy and total processor time when the window began.
    window_system: Option<(u64, u64)>,
    waits: Vec<WaitSeen>,
}

/// Where each thread the title made starts in the title, by thread id.
static TITLE_STARTS: Mutex<Vec<(u32, usize)>> = Mutex::new(Vec::new());

/// A thread the title created is starting on the calling thread, at
/// `start` in the title's image. Kept only while long frames are traced.
pub(super) fn title_started(start: usize) {
    if super::hitch_detail::enabled().is_none() {
        return;
    }
    if let Ok(mut starts) = TITLE_STARTS.lock() {
        let tid = os::current_thread();
        starts.retain(|&(known, _)| known != tid);
        starts.push((tid, start));
    }
}

fn title_start(tid: u32) -> Option<usize> {
    TITLE_STARTS.lock().ok()?.iter().find(|&&(known, _)| known == tid).map(|&(_, start)| start)
}

/// The processors a window kept busy, from the busy and total processor
/// time at its two ends on `processors` processors.
fn system_level(before: (u64, u64), after: (u64, u64), processors: usize) -> Option<f64> {
    let total = after.1.checked_sub(before.1).filter(|&total| total != 0)?;
    Some(after.0.saturating_sub(before.0) as f64 / total as f64 * processors as f64)
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Reads every known thread at a present. `long`: the interval of `dt_us`
/// that just ended is reported, and is kept out of the usual shares.
pub(super) fn frame(dt_us: u32, long: bool) -> (Option<Sample>, Option<Level>) {
    let Ok(mut guard) = STATE.try_lock() else { return (None, None) };
    let Some(state) = guard.as_mut() else {
        *guard = Some(State {
            threads: Vec::new(),
            tsc: os::tsc(),
            faults: os::page_faults(),
            window_frames: 0,
            window_tsc: 0,
            window_faults: 0,
            window_presenter: 0,
            window_system: os::system_times(),
            waits: vec![WaitSeen::default(); WAIT_SLOTS],
        });
        drop(guard);
        os::start_lister();
        return (None, None);
    };
    let tsc_now = os::tsc();
    let tsc = tsc_now.wrapping_sub(std::mem::replace(&mut state.tsc, tsc_now));
    let faults_now = os::page_faults();
    let page_faults = faults_now.saturating_sub(std::mem::replace(&mut state.faults, faults_now));
    let presenter = os::current_thread();
    let dt_ms = f64::from(dt_us) / 1e3;
    let mut rows = Vec::with_capacity(if long { state.threads.len() } else { 0 });
    let mut cpu: Vec<(u32, f64)> = Vec::new();
    let (mut presenter_share, mut total, mut running) = (0., 0., 0);
    for thread in &mut state.threads {
        let Some(now) = os::cycles(thread.handle) else { continue };
        let ran = now.saturating_sub(std::mem::replace(&mut thread.cycles, now));
        thread.window += ran;
        let part = share(ran, tsc);
        total += part;
        running += usize::from(part >= 0.05);
        if thread.tid == presenter {
            presenter_share = part;
            state.window_presenter += ran;
        }
        if long {
            cpu.push((thread.tid & 0xFF_FFFF, part * dt_ms));
            let mark = if thread.tid == presenter { "*" } else { "" };
            rows.push(Row { name: format!("{mark}{}#{}", thread.name, thread.tid), share: part, usual: thread.usual });
        } else {
            thread.usual = usual_after(thread.usual, part);
        }
    }
    // The title's waits that ended in this interval.
    let mut wait_rows = Vec::new();
    let (mut presenter_wait_ms, mut presenter_wake_ms) = (0., 0.);
    // The chain to watch in the next frame: who ended the presenting
    // thread's longest wait, and who ended that thread's.
    let second = WATCHED[1].load(Relaxed) as u32;
    let (mut first_by, mut second_by) = ((0u64, 0u32), (0u64, 0u32));
    for (slot, seen) in WAITS.iter().zip(state.waits.iter_mut()) {
        let key = slot.key.load(Relaxed);
        if key == 0 {
            continue;
        }
        let (calls, ns) = (slot.calls.swap(0, Relaxed), slot.ns.swap(0, Relaxed));
        let (wake_ns, emitter) = (slot.wake_ns.swap(0, Relaxed), slot.emitter.swap(0, Relaxed) as u32);
        let ms = ns as f64 / 1e6;
        seen.window_ns += ns;
        seen.window_calls += calls;
        seen.window_wake_ns += wake_ns;
        let (tid, kind, place) = key_parts(key);
        let is_presenter = tid == presenter & 0xFF_FFFF;
        if is_presenter {
            presenter_wait_ms += ms;
            presenter_wake_ms += wake_ns as f64 / 1e6;
            if emitter != 0 && ns >= first_by.0 {
                first_by = (ns, emitter);
            }
        } else if tid == second && second != 0 && emitter != 0 && ns >= second_by.0 {
            second_by = (ns, emitter);
        }
        if !long {
            seen.usual_ms = usual_after(seen.usual_ms, ms);
        } else if calls != 0 {
            let named = |tid: u32| {
                let name = state.threads.iter().find(|t| t.tid & 0xFF_FFFF == tid).map_or("thread", |t| t.name.as_str());
                format!("{name}#{tid}")
            };
            wait_rows.push(WaitRow {
                tid,
                emitter_tid: emitter,
                thread: named(tid),
                presenter: is_presenter,
                kind,
                place,
                ms,
                calls,
                usual_ms: seen.usual_ms,
                wake_ms: wake_ns as f64 / 1e6,
                emitter: if emitter == 0 { String::new() } else { named(emitter) },
            });
        }
    }
    WATCHED[0].store(u64::from(presenter), Relaxed);
    if first_by.1 != 0 {
        WATCHED[1].store(u64::from(first_by.1), Relaxed);
    }
    if second_by.1 != 0 {
        WATCHED[2].store(u64::from(second_by.1), Relaxed);
    }
    // The frame that just ended, and the start of the next for the watcher.
    let now_us = epoch().elapsed().as_micros() as u64;
    let began_us = PRESENT_US.swap(now_us, Relaxed);
    state.window_frames += 1;
    state.window_tsc += tsc;
    state.window_faults += page_faults;
    let level = (state.window_frames >= WINDOW).then(|| {
        let over = state.window_tsc;
        let mut rows: Vec<Row> = state
            .threads
            .iter_mut()
            .map(|thread| {
                let mark = if thread.tid == presenter { "*" } else { "" };
                Row {
                    name: format!("{mark}{}#{}", thread.name, thread.tid),
                    share: share(std::mem::take(&mut thread.window), over),
                    usual: thread.usual,
                }
            })
            .collect();
        let system_now = os::system_times();
        let system = match (std::mem::replace(&mut state.window_system, system_now), system_now) {
            (Some(before), Some(after)) => system_level(before, after, os::processors()),
            _ => None,
        };
        let (owners, layer) = by_owner(&rows);
        let level = Level {
            frames: std::mem::take(&mut state.window_frames),
            owners,
            layer,
            process: rows.iter().map(|row| row.share).sum(),
            system,
            presenter: share(std::mem::take(&mut state.window_presenter), over),
            threads: rows.len(),
            page_faults: std::mem::take(&mut state.window_faults),
            // Shares of one processor: 100 stands for the whole window.
            top: top(&mut rows, 100., 8),
            presenter_wait_ms: 0.,
            presenter_wake_ms: 0.,
            all_wake_ms: 0.,
            presenter_waits: String::new(),
            waits_dropped: WAITS_DROPPED.load(Relaxed),
        };
        let frames = f64::from(level.frames.max(1));
        let mut own = Vec::new();
        let (mut presenter_wake_ns, mut all_wake_ns) = (0u64, 0u64);
        for (slot, seen) in WAITS.iter().zip(state.waits.iter_mut()) {
            let (ns, calls) = (std::mem::take(&mut seen.window_ns), std::mem::take(&mut seen.window_calls));
            let wake_ns = std::mem::take(&mut seen.window_wake_ns);
            all_wake_ns += wake_ns;
            let (tid, kind, place) = key_parts(slot.key.load(Relaxed));
            if calls != 0 && tid == presenter & 0xFF_FFFF {
                own.push(WaitRow {
                    tid,
                    emitter_tid: 0,
                    thread: String::new(),
                    presenter: true,
                    kind,
                    place,
                    ms: ns as f64 / 1e6 / frames,
                    calls: (calls as f64 / frames).round() as u64,
                    usual_ms: seen.usual_ms,
                    wake_ms: wake_ns as f64 / 1e6 / frames,
                    emitter: String::new(),
                });
                presenter_wake_ns += wake_ns;
            }
        }
        let mut level = level;
        level.presenter_wake_ms = presenter_wake_ns as f64 / 1e6 / frames;
        level.all_wake_ms = all_wake_ns as f64 / 1e6 / frames;
        level.presenter_wait_ms = own.iter().map(|row| row.ms).sum();
        level.presenter_waits = waits_text(&mut own, f64::INFINITY).0;
        state.window_tsc = 0;
        level
    });
    let sample = long.then(|| {
        let named = |tid: u32| {
            let name = state.threads.iter().find(|t| t.tid & 0xFF_FFFF == tid).map_or("thread", |t| t.name.as_str());
            format!("{name}#{tid}")
        };
        let chain = chain(presenter & 0xFF_FFFF, &wait_rows, &cpu, &named, dt_ms);
        // The chain's threads, and the title's main thread whatever the chain.
        let mut of: Vec<u32> = WATCHED.iter().map(|w| w.load(Relaxed) as u32 & 0xFF_FFFF).filter(|&tid| tid != 0).collect();
        let main = state.threads.iter().find(|t| t.name == "title-main").map_or(0, |t| t.tid & 0xFF_FFFF);
        MAIN_TID.store(u64::from(main), Relaxed);
        of.push(main);
        let waits = if began_us == 0 { Vec::new() } else { timeline(&TIMELINE, &of, began_us, now_us) };
        let timeline = timeline_text(&waits, 48);
        // The thread the main one waited for longest: its time on a
        // processor in the frame and its own waits.
        let main_awaited = awaited(&waits, main).map_or(String::new(), |wait| {
            let ran = cpu.iter().find(|&&(tid, _)| tid == wait.by).map_or("?".to_owned(), |&(_, ms)| format!("{ms:.1}ms"));
            let mut own: Vec<&WaitRow> = wait_rows.iter().filter(|row| row.tid == wait.by && row.calls != 0).collect();
            own.sort_by(|a, b| b.ms.total_cmp(&a.ms));
            let own: Vec<String> = own
                .iter()
                .take(4)
                .map(|row| format!("{} +{:#x} {:.1}ms x{}", WAIT_KINDS.get(row.kind).copied().unwrap_or("wait"), row.place, row.ms, row.calls))
                .collect();
            format!(
                "{:.1}ms from {:.1} for {}, which ran {ran} of the frame's {dt_ms:.1}ms and waited: {}",
                wait.to_ms - wait.from_ms,
                wait.from_ms,
                named(wait.by),
                own.join(", ")
            )
        });
        let (presenter_waits, other_waits) = waits_text(&mut wait_rows, dt_ms);
        let presenter_ms = presenter_share * dt_ms;
        Sample {
            chain,
            main_awaited,
            timeline,
            presenter_ms,
            process_ms: total * dt_ms,
            running,
            threads: state.threads.len(),
            page_faults,
            top: top(&mut rows, dt_ms, 8),
            presenter_wait_ms,
            presenter_wake_ms,
            presenter_other_ms: (dt_ms - presenter_ms - presenter_wait_ms.min(dt_ms)).max(0.),
            presenter_waits,
            other_waits,
        }
    });
    (sample, level)
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod os {
    use super::{STATE, Tracked};
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW};
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, GetThreadContext, ReadProcessMemory};
    use windows_sys::Win32::System::Threading::{ResumeThread, SuspendThread};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId, GetSystemTimes, OpenThread,
        SetThreadPriority, THREAD_PRIORITY_LOWEST,
    };

    const THREAD_QUERY_INFORMATION: u32 = 0x0040;
    const FROM_ADDRESS: u32 = 0x4;
    const UNCHANGED_REFCOUNT: u32 = 0x2;
    /// `ThreadQuerySetWin32StartAddress`.
    const START_ADDRESS: u32 = 9;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryThreadCycleTime(thread: HANDLE, cycles: *mut u64) -> i32;
        fn GetThreadDescription(thread: HANDLE, text: *mut *mut u16) -> i32;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationThread(thread: HANDLE, class: u32, out: *mut c_void, len: u32, used: *mut u32) -> i32;
    }

    pub(super) fn tsc() -> u64 {
        // SAFETY: the instruction has no preconditions.
        unsafe { core::arch::x86_64::_rdtsc() }
    }

    pub(super) fn current_thread() -> u32 {
        // SAFETY: no preconditions.
        unsafe { GetCurrentThreadId() }
    }

    pub(super) fn cycles(handle: usize) -> Option<u64> {
        let mut cycles = 0;
        // SAFETY: the handle stays open while the thread is tracked, and
        // the output is writable for the call.
        (unsafe { QueryThreadCycleTime(handle as HANDLE, &mut cycles) } != 0).then_some(cycles)
    }

    pub(super) fn page_faults() -> u64 {
        // SAFETY: zero is a valid value of the plain counters.
        let mut c: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        c.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: the structure is writable and its size is given.
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        u64::from(c.PageFaultCount)
    }

    /// The system's busy and total processor time so far, in 100 ns.
    pub(super) fn system_times() -> Option<(u64, u64)> {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut idle, mut kernel, mut user) = (zero, zero, zero);
        // SAFETY: the three outputs are writable.
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        // Kernel time includes idle time.
        let total = ticks(kernel) + ticks(user);
        Some((total.saturating_sub(ticks(idle)), total))
    }

    pub(super) fn processors() -> usize {
        std::thread::available_parallelism().map_or(1, |n| n.get())
    }

    const THREAD_SUSPEND_RESUME: u32 = 0x0002;
    const THREAD_GET_CONTEXT: u32 = 0x0008;
    /// `CONTEXT_AMD64 | CONTEXT_CONTROL | CONTEXT_INTEGER`.
    const CONTEXT_FLAGS: u32 = 0x0010_0003;
    /// Stack slots read above a sampled thread's stack pointer.
    const STACK_SLOTS: usize = 192;

    /// Where another thread stands: its instruction pointer and the top
    /// of its stack. The thread is stopped for the two reads only, and
    /// nothing in between takes a lock or memory the thread could hold.
    fn stopped(tid: u32) -> Option<(u64, [u64; STACK_SLOTS], usize)> {
        // SAFETY: a failed open is null. The context is plain data,
        // aligned by its type, and written by the system while the thread
        // is suspended; the stack is read through the system, which fails
        // rather than faults past its end.
        unsafe {
            let handle = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, tid);
            if handle.is_null() {
                return None;
            }
            // The system refuses a context that is not aligned to 16
            // bytes, which the binding's type alone does not ask for.
            #[repr(C, align(16))]
            struct Aligned(CONTEXT);
            let mut aligned: Aligned = std::mem::zeroed();
            let context = &mut aligned.0;
            context.ContextFlags = CONTEXT_FLAGS;
            let mut stack = [0u64; STACK_SLOTS];
            let mut read = 0usize;
            let mut found = false;
            if SuspendThread(handle) != u32::MAX {
                if GetThreadContext(handle, context) != 0 {
                    found = true;
                    ReadProcessMemory(
                        GetCurrentProcess(),
                        context.Rsp as *const c_void,
                        stack.as_mut_ptr().cast(),
                        size_of_val(&stack),
                        &mut read,
                    );
                }
                ResumeThread(handle);
            }
            CloseHandle(handle);
            found.then_some((context.Rip, stack, read / 8))
        }
    }

    /// The code `address` lies in, if it is code: a module's file and
    /// offset, or the start of the image the layer mapped and the offset.
    fn code_at(address: u64) -> Option<String> {
        const EXECUTABLE: u32 = 0x10 | 0x20 | 0x40 | 0x80;
        const COMMITTED: u32 = 0x1000;
        // SAFETY: zero is valid for the plain structure, and the query
        // only reads the address space's layout.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let known = unsafe { VirtualQuery(address as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } != 0;
        if !known || info.State != COMMITTED || info.Protect & EXECUTABLE == 0 {
            return None;
        }
        let mut module = std::ptr::null_mut();
        // SAFETY: the address is only looked up; the count is left as it is.
        let listed = unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, address as *const u16, &mut module) } != 0;
        if listed && !module.is_null() {
            let mut path = [0u16; 260];
            // SAFETY: the buffer is writable for its length.
            let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) } as usize;
            let path = String::from_utf16_lossy(&path[..len.min(path.len())]);
            let file = path.rsplit(['\\', '/']).next().unwrap_or("module");
            return Some(format!("{file}+{:#x}", address as usize - module as usize));
        }
        let base = info.AllocationBase as usize;
        Some(format!("mapped@{base:x}+{:#x}", (address as usize).saturating_sub(base)))
    }

    /// A stopped thread as text: where it is, then the code addresses on
    /// its stack, nearest first. Not every one is a caller: a stack keeps
    /// old return addresses where nothing has overwritten them.
    #[cfg(test)]
    pub(super) fn stood_text(tid: u32) -> Option<String> {
        Some(stack_text(tid, stopped(tid)?))
    }

    fn stack_text(tid: u32, (at, stack, slots): (u64, [u64; STACK_SLOTS], usize)) -> String {
        let mut text = format!("#{tid} at {}:", code_at(at).unwrap_or_else(|| format!("{at:#x}")));
        let mut listed = 0;
        for &slot in &stack[..slots.min(STACK_SLOTS)] {
            if slot < 0x10000 {
                continue;
            }
            if let Some(code) = code_at(slot) {
                text.push(' ');
                text.push_str(&code);
                listed += 1;
                if listed == 14 {
                    break;
                }
            }
        }
        text
    }

    /// Samples the frame's chain once a frame has gone on for `after_us`.
    fn watch(after_us: u64) {
        let mut sampled = 0;
        let mut awaited_at = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(2));
            let began = super::PRESENT_US.load(super::Relaxed);
            if began == 0 || crate::pipeline::startup_active() {
                continue;
            }
            let now = super::epoch().elapsed().as_micros() as u64;
            // The thread that ends the main thread's long wait, once its
            // signal is late: stopped while it is still at what keeps it.
            let object = super::MAIN_AWAITS.load(super::Relaxed);
            if let Some((by, at)) = (object != 0).then(|| super::last_signal(&super::SIGNALS, object)).flatten() {
                let gap = now.saturating_sub(at);
                if at != awaited_at && gap >= after_us.min(super::AWAITED_LATE_US) && gap < 1_000_000 {
                    awaited_at = at;
                    if let Some(stack) = stopped(by) {
                        tracing::warn!(
                            since_its_last_signal_ms = format_args!("{:.1}", gap as f64 / 1e3),
                            stood = stack_text(by, stack),
                            "where the thread the title's main thread waits for stood, its signal late"
                        );
                    }
                }
            }
            if began == sampled {
                continue;
            }
            if now.saturating_sub(began) < after_us {
                continue;
            }
            sampled = began;
            // All of them are stopped and read first, close together;
            // naming the addresses takes longer and comes after.
            let mut taken = Vec::with_capacity(3);
            for watched in &super::WATCHED {
                let tid = watched.load(super::Relaxed) as u32;
                if tid != 0 && !taken.iter().any(|&(known, _)| known == tid) {
                    if let Some(stack) = stopped(tid) {
                        taken.push((tid, stack));
                    }
                }
            }
            let stood: Vec<String> = taken.into_iter().map(|(tid, stack)| stack_text(tid, stack)).collect();
            // Its own line: the frame may end before the addresses are named.
            tracing::warn!(
                into_frame_ms = format_args!("{:.1}", now.saturating_sub(began) as f64 / 1e3),
                stood = stood.join(" | "),
                "where the frame's chain stood once the frame was late"
            );
        }
    }

    pub(super) fn start_lister() {
        let after_us = super::super::hitch_threshold_us();
        if after_us != 0 {
            let _ = std::thread::Builder::new().name("orion long-frame watcher".into()).spawn(move || watch(after_us));
        }
        let _ = std::thread::Builder::new().name("orion thread lister".into()).spawn(|| {
            // A snapshot walks every thread of the system: it runs only
            // when a processor has nothing else to do.
            // SAFETY: the pseudo-handle is this thread's.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
            // Often while the process starts and makes its threads, then
            // seldom: each snapshot costs tens of milliseconds of a
            // processor, and a thread made later is only unnamed until
            // the next one.
            let mut lists = 0u32;
            loop {
                list();
                lists += 1;
                std::thread::sleep(std::time::Duration::from_secs(if lists <= 12 { 5 } else { 20 }));
            }
        });
    }

    /// The process's thread ids now.
    fn thread_ids() -> Vec<u32> {
        let mut ids = Vec::new();
        // SAFETY: plain calls; the entry is writable and carries its size.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return ids;
            }
            let process = GetCurrentProcessId();
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            let mut more = Thread32First(snapshot, &mut entry);
            while more != 0 {
                if entry.th32OwnerProcessID == process {
                    ids.push(entry.th32ThreadID);
                }
                more = Thread32Next(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        ids
    }

    /// The thread's description, or where it started: a loaded module's
    /// file name and offset, or the start of the memory it lies in.
    fn name(tid: u32, handle: HANDLE) -> String {
        if let Some(start) = super::title_start(tid) {
            return format!("title+{start:#x}");
        }
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: on success the text is a terminated string the caller
        // frees with LocalFree.
        unsafe {
            if GetThreadDescription(handle, &mut text) >= 0 && !text.is_null() {
                let len = (0..).take_while(|&i| *text.add(i) != 0).count();
                let described = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
                LocalFree(text.cast());
                if !described.is_empty() {
                    return described;
                }
            }
        }
        let mut start = 0usize;
        // SAFETY: the output is a pointer-sized value, as this class returns.
        let status = unsafe {
            NtQueryInformationThread(handle, START_ADDRESS, (&raw mut start).cast(), size_of::<usize>() as u32, std::ptr::null_mut())
        };
        if status < 0 || start == 0 {
            return "unnamed".into();
        }
        let mut module = std::ptr::null_mut();
        // SAFETY: the address is only looked up, and the module's count is
        // left as it is.
        let listed = unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, start as *const u16, &mut module) } != 0;
        if listed && !module.is_null() {
            let mut path = [0u16; 260];
            // SAFETY: the buffer is writable for its length.
            let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) } as usize;
            let path = String::from_utf16_lossy(&path[..len.min(path.len())]);
            let file = path.rsplit(['\\', '/']).next().unwrap_or("module");
            return format!("{file}+{:#x}", start - module as usize);
        }
        // SAFETY: zero is valid for the plain structure, which is writable.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: the query only reads the address space's layout.
        let known = unsafe { VirtualQuery(start as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } != 0;
        let base = info.AllocationBase as usize;
        if known && base != 0 && base <= start {
            // An image the layer mapped itself: the title's, or one of its
            // libraries.
            return format!("mapped@{base:x}+{:#x}", start - base);
        }
        format!("at {start:#x}")
    }

    /// Brings the tracked threads up to date with the process's.
    fn list() {
        let ids = thread_ids();
        if ids.is_empty() {
            return;
        }
        let known: Vec<u32> = match STATE.lock() {
            Ok(guard) => guard.as_ref().map(|s| s.threads.iter().map(|t| t.tid).collect()).unwrap_or_default(),
            Err(_) => return,
        };
        let mut fresh = Vec::new();
        for &tid in ids.iter().filter(|tid| !known.contains(tid)) {
            // SAFETY: a failed open returns null and is skipped.
            let handle = unsafe { OpenThread(THREAD_QUERY_INFORMATION, 0, tid) };
            if handle.is_null() {
                continue;
            }
            let Some(cycles) = cycles(handle as usize) else {
                // SAFETY: opened above and not shared.
                unsafe { CloseHandle(handle) };
                continue;
            };
            fresh.push(Tracked { tid, handle: handle as usize, name: name(tid, handle), cycles, usual: 0., window: 0 });
        }
        let Ok(mut guard) = STATE.lock() else { return };
        let Some(state) = guard.as_mut() else { return };
        state.threads.retain(|thread| {
            let alive = ids.contains(&thread.tid);
            if !alive {
                // SAFETY: the handle is this entry's and is dropped with it.
                unsafe { CloseHandle(thread.handle as HANDLE) };
            }
            alive
        });
        state.threads.extend(fresh);
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
mod os {
    pub(super) fn tsc() -> u64 {
        0
    }
    pub(super) fn current_thread() -> u32 {
        0
    }
    pub(super) fn cycles(_: usize) -> Option<u64> {
        None
    }
    pub(super) fn page_faults() -> u64 {
        0
    }
    pub(super) fn start_lister() {}
    pub(super) fn system_times() -> Option<(u64, u64)> {
        None
    }
    pub(super) fn processors() -> usize {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, share: f64, usual: f64) -> Row {
        Row { name: name.into(), share, usual }
    }

    #[test]
    fn a_share_is_the_part_of_the_interval_and_never_more_than_all_of_it() {
        assert_eq!(share(500, 1000), 0.5);
        assert_eq!(share(0, 1000), 0.);
        // Counters read a moment apart can exceed the interval.
        assert_eq!(share(1200, 1000), 1.);
        assert_eq!(share(5, 0), 0.);
    }

    #[test]
    fn the_report_lists_the_busiest_threads_first_and_leaves_out_idle_ones() {
        let mut rows = [row("idle#1", 0., 0.), row("worker#2", 0.25, 0.5), row("*render#3", 1., 0.4), row("pool#4", 0.5, 0.5)];
        assert_eq!(
            top(&mut rows, 50., 3),
            "*render#3 50.0ms 100% (usual 40%); pool#4 25.0ms 50% (usual 50%); worker#2 12.5ms 25% (usual 50%)"
        );
        assert_eq!(top(&mut [row("idle#1", 0., 0.2)], 50., 3), "");
    }

    #[test]
    fn the_usual_share_follows_normal_frames_slowly() {
        let mut usual = 0.;
        for _ in 0..200 {
            usual = usual_after(usual, 0.4);
        }
        assert!((usual - 0.4).abs() < 0.002, "{usual}");
        // One odd frame moves it by a thirty-second of the difference.
        assert!((usual_after(0.4, 1.) - 0.41875).abs() < 0.002);
    }

    #[test]
    fn waits_are_summed_by_thread_kind_and_place_and_a_full_table_drops_them() {
        let slots: Vec<WaitSlot> = (0..4).map(|_| WaitSlot::EMPTY).collect();
        let dropped = AtomicU64::new(0);
        let (a, b) = (wait_key(7, 0, 0x1234), wait_key(7, 2, 0x1234));
        assert_ne!(a, b);
        assert_eq!(key_parts(b), (7, 2, 0x1234));
        note_wait(&slots, &dropped, a, 300, None);
        note_wait(&slots, &dropped, a, 200, Some((5, 0)));
        note_wait(&slots, &dropped, b, 50, None);
        let of = |key| slots.iter().find(|s| s.key.load(Relaxed) == key).map(|s| (s.calls.load(Relaxed), s.ns.load(Relaxed)));
        assert_eq!((of(a), of(b)), (Some((2, 500)), Some((1, 50))));
        for place in 0..8 {
            note_wait(&slots, &dropped, wait_key(9, 1, place), 1, None);
        }
        // Four slots, two taken: two more places fit and six are dropped.
        assert_eq!(dropped.load(Relaxed), 6);
    }

    #[test]
    fn the_report_gives_the_presenters_waits_and_the_others_that_exceed_their_usual() {
        let row = |thread: &str, presenter, kind, place, ms, calls, usual_ms| WaitRow {
            tid: 0,
            emitter_tid: 0,
            thread: thread.into(),
            presenter,
            kind,
            place,
            ms,
            calls,
            usual_ms,
            wake_ms: 0.,
            emitter: String::new(),
        };
        let mut rows = [
            row("title+0x10#3", true, 0, 0x500, 4., 2, 3.),
            row("title+0x10#3", true, 2, 0x900, 31., 1, 12.),
            // An idle worker woken after seconds: no more than usual once capped at the frame.
            row("title+0x10#4", false, 0, 0x700, 2000., 1, 900.),
            row("title+0x10#5", false, 4, 0x800, 18.5, 3, 0.5),
            row("title+0x10#6", false, 6, 0x100, 1.2, 1, 1.),
        ];
        rows[1].emitter = "title+0x10#9".into();
        rows[1].wake_ms = 11.5;
        let (own, others) = waits_text(&mut rows, 50.);
        assert_eq!(own, "condition variable +0x900 31.0ms x1 (usual 12.0ms) woken by title+0x10#9 then 11.5ms to run; WaitForSingleObject +0x500 4.0ms x2 (usual 3.0ms)");
        assert_eq!(others, "title+0x10#5 critical section +0x800 18.5ms x3 (usual 0.5ms)");
    }

    #[test]
    fn the_chain_follows_each_threads_longest_wait_to_the_thread_that_ended_it() {
        let wait = |tid, emitter_tid, kind, place, ms| WaitRow {
            tid,
            emitter_tid,
            thread: String::new(),
            presenter: tid == 3,
            kind,
            place,
            ms,
            calls: 1,
            usual_ms: 0.,
            wake_ms: 0.,
            emitter: String::new(),
        };
        let rows = [
            wait(3, 8, 0, 0x56a0d, 31.),
            wait(3, 9, 6, 0x10, 2.),
            // The thread the presenter waited for ran most of the frame and waited briefly for a third.
            wait(8, 12, 0, 0x43c4, 4.),
            // The third waited for the presenter: the chain stops rather than go round.
            wait(12, 3, 2, 0x900, 70.),
        ];
        let cpu = [(3, 10.5), (8, 44.), (12, 1.)];
        let name = |tid: u32| format!("t#{tid}");
        assert_eq!(
            chain(3, &rows, &cpu, &name, 50.),
            "t#3 ran 10.5ms, waited 31.0ms at WaitForSingleObject +0x56a0d <- t#8 ran 44.0ms, waited 4.0ms at WaitForSingleObject +0x43c4 \
             <- t#12 ran 1.0ms, waited 50.0ms at condition variable +0x900"
        );
        // A thread with no wait that ended in the frame ends the chain; one never listed has no time.
        assert_eq!(chain(8, &rows[..2], &cpu, &name, 50.), "t#8 ran 44.0ms");
        assert_eq!(chain(77, &rows, &cpu, &name, 50.), "t#77 ran ?");
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn a_stopped_thread_is_found_in_the_code_it_runs_and_goes_on_afterwards() {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
        static STOP: AtomicBool = AtomicBool::new(false);
        static TID: AtomicU32 = AtomicU32::new(0);
        static TURNS: AtomicU64 = AtomicU64::new(0);
        let spinner = std::thread::spawn(|| {
            TID.store(os::current_thread(), Ordering::Relaxed);
            while !STOP.load(Ordering::Relaxed) {
                TURNS.fetch_add(1, Ordering::Relaxed);
            }
        });
        while TID.load(Ordering::Relaxed) == 0 {
            std::thread::yield_now();
        }
        let text = os::stood_text(TID.load(Ordering::Relaxed)).expect("the thread can be sampled");
        // It is in this test's own program, which is a loaded module.
        let program = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        assert!(text.contains(&format!("at {program}+0x")), "{text}");
        // It was let go: it still turns.
        let before = TURNS.load(Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(TURNS.load(Ordering::Relaxed) > before);
        STOP.store(true, Ordering::Relaxed);
        spinner.join().unwrap();
        assert_eq!(os::stood_text(0xFFFF_FFF0), None);
    }

    #[test]
    fn the_timeline_orders_the_chains_waits_inside_the_frame() {
        let events: Vec<Event> =
            (0..4).map(|_| Event { ended_us: AtomicU64::new(0), key: AtomicU64::new(0), length: AtomicU64::new(0) }).collect();
        let next = AtomicU64::new(0);
        // The frame runs from 100 ms to 150 ms.
        note_event(&events, &next, wait_key(3, 0, 0x56a0d), 140_000, 30_000, 8);
        note_event(&events, &next, wait_key(8, 0, 0x5098), 138_000, 45_000, 21);
        note_event(&events, &next, wait_key(9, 2, 0x77), 120_000, 5_000, 0);
        note_event(&events, &next, wait_key(3, 6, 0x10), 99_000, 2_000, 0);
        let waits = timeline(&events, &[3, 8], 100_000, 150_000);
        // Thread 9 is not of the chain, and the sleep ended before the frame.
        assert_eq!(waits.len(), 2);
        assert_eq!(
            timeline_text(&waits, 8),
            "#8 -7.0..38.0 WaitForSingleObject +0x5098 by #21; #3 10.0..40.0 WaitForSingleObject +0x56a0d by #8"
        );
        // The ring goes round: the oldest is replaced.
        note_event(&events, &next, wait_key(3, 0, 0x1), 145_000, 1_000, 0);
        assert_eq!(timeline(&events, &[3, 8], 100_000, 150_000).len(), 2);
        assert_eq!(timeline_text(&[], 8), "");
        // Thread 8's longest wait that another thread ended, and by whom.
        let longest = awaited(&waits, 8).unwrap();
        assert_eq!((longest.by, longest.to_ms - longest.from_ms), (21, 45.));
        assert!(awaited(&waits, 9).is_none());
    }

    #[test]
    fn processors_are_summed_by_owner_and_the_layers_by_kind_of_thread() {
        let rows = [
            row("*title+0x2215ea0#7", 0.25, 0.),
            row("title-main#3", 0.5, 0.),
            row("larp-list-0#11", 0.4, 0.),
            row("larp-list-7#12", 0.35, 0.),
            row("dstorage 4#13", 0.1, 0.),
            row("orion thread lister#14", 0.001, 0.),
            row("VicePatch.dll+0x43990#15", 0.33, 0.),
        ];
        let (owners, layer) = by_owner(&rows);
        assert_eq!(owners, "title 0.75; layer 0.85; other 0.33");
        assert_eq!(layer, "larp-list 0.75; dstorage 0.10");
    }

    #[test]
    fn a_wake_is_a_signal_another_thread_gave_while_the_waiter_waited() {
        let signals: Vec<Signal> = (0..8).map(|_| Signal { object: AtomicU64::new(0), by: AtomicU64::new(0) }).collect();
        assert_eq!(last_signal(&signals, 0xABC0), None);
        note_signal(&signals, 0xABC0, 21, 5_000);
        note_signal(&signals, 0xDEF0, 22, 6_000);
        note_signal(&signals, 0xABC0, 23, 9_000);
        assert_eq!((last_signal(&signals, 0xABC0), last_signal(&signals, 0xDEF0)), (Some((23, 9_000)), Some((22, 6_000))));
        // Waited from 4 ms to 12 ms, signalled at 9 ms: 3 ms to run again.
        assert_eq!(wake_of(Some((23, 9_000)), 7, 4_000, 12_000), Some((23, 3_000)));
        // A signal from before the wait did not keep the waiter; nor is its own a wake.
        assert_eq!(wake_of(Some((23, 3_000)), 7, 4_000, 12_000), None);
        assert_eq!(wake_of(Some((7, 9_000)), 7, 4_000, 12_000), None);
        assert_eq!(wake_of(None, 7, 4_000, 12_000), None);
    }

    #[test]
    fn the_system_level_is_the_busy_part_of_the_window_in_processors() {
        // Half of the processor time of 16 processors was busy: 8 of them.
        assert_eq!(system_level((100, 1_000), (900, 2_600), 16), Some(8.));
        assert_eq!(system_level((100, 1_000), (100, 1_000), 16), None);
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn a_spinning_thread_is_found_named_and_seen_running() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static STOP: AtomicBool = AtomicBool::new(false);
        let spinner = std::thread::Builder::new()
            .name("spin for the trace".into())
            .spawn(|| {
                while !STOP.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            })
            .unwrap();
        // The first call starts the lister; the next ones set the base.
        assert!(frame(0, false).0.is_none());
        let mut found = None;
        for _ in 0..300 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let sample = frame(50_000, true).0.expect("the state is free");
            if sample.top.contains("spin for the trace") {
                // The lister added it part of the way through that
                // interval; the next one has it from start to end.
                std::thread::sleep(std::time::Duration::from_millis(50));
                found = frame(50_000, true).0;
                break;
            }
        }
        STOP.store(true, Ordering::Relaxed);
        spinner.join().unwrap();
        let sample = found.expect("the lister finds the spinning thread within fifteen seconds");
        assert!(sample.threads >= 2 && sample.running >= 1, "{} {}", sample.threads, sample.running);
        // It spins without a pause, so it is on a processor for much of the
        // interval. How much depends on what else the machine runs (the
        // other tests, when all of them run at once), so the bound is low.
        let row = sample.top.split("; ").find(|row| row.starts_with("spin for the trace#")).expect(&sample.top);
        let percent: f64 = row.split("ms ").nth(1).and_then(|rest| rest.split('%').next()).and_then(|n| n.parse().ok()).expect(row);
        assert!(percent >= 10., "{row}");
        assert!(sample.process_ms >= percent / 100. * 50. - 0.1, "{} {row}", sample.process_ms);
    }
}
