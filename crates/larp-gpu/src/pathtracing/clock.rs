//! How long our passes take on the card: timestamps around each group, read once the list that
//! wrote them has retired. Nobody waits for them. They go to the log now and then and tell the
//! budget of a profile when to do with less.

use super::config;
use crate::host::{Host, HostList};
use crate::hostmem::Pool;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;

/// Lists that may be in flight with marks of ours, and marks in one of them.
const SLOTS: usize = 32;
const MARKS: usize = 64;
/// Frames that make a mean, and means from one line in the log to the next.
const WINDOW: u32 = 120;
const LINES: u32 = 10;

struct Clock {
    heap: ID3D12QueryHeap,
    ticks: ID3D12Resource,
    at: usize,
    hz: f64,
}
/// Bits of the slots that are taken.
static TAKEN: AtomicU32 = AtomicU32::new(0);

fn clock() -> Option<&'static Clock> {
    static CLOCK: OnceLock<Option<Clock>> = OnceLock::new();
    CLOCK.get_or_init(|| Clock::new(crate::host::host()?)).as_ref()
}

impl Clock {
    fn new(host: &Host) -> Option<Clock> {
        let count = SLOTS * MARKS;
        let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: count as u32, NodeMask: 0 };
        let mut heap = None;
        // SAFETY: plain creation.
        unsafe { host.device.CreateQueryHeap(&desc, &mut heap) }.ok()?;
        let (ticks, at) = host.shared_buffer(Pool::ReadBack, count as u64 * 8)?;
        Some(Clock { heap: heap?, ticks, at: at as usize, hz: host.graphics_timestamp_frequency()? as f64 })
    }
    fn slot(&self, slot: usize) -> *mut [u64; MARKS] {
        (self.at as *mut [u64; MARKS]).wrapping_add(slot)
    }
}

/// The marks of one stretch of work in one list.
pub(super) struct Span {
    clock: &'static Clock,
    slot: usize,
    names: RefCell<Vec<&'static str>>,
}

impl Span {
    pub(super) fn open() -> Option<Span> {
        let clock = clock()?;
        let taken = TAKEN.fetch_update(Relaxed, Relaxed, |taken| (taken != u32::MAX).then(|| taken | taken.wrapping_add(1))).ok()?;
        let slot = taken.trailing_ones() as usize;
        // SAFETY: the slot is ours alone until it is given back; the buffer stays mapped.
        unsafe { clock.slot(slot).write([0; MARKS]) };
        Some(Span { clock, slot, names: RefCell::new(Vec::with_capacity(MARKS)) })
    }

    /// What follows in `l` is `name`.
    pub(super) fn mark(&self, l: &ID3D12GraphicsCommandList, name: &'static str) {
        let mut names = self.names.borrow_mut();
        if names.len() < MARKS - 1 {
            // SAFETY: an open list; the query is of our slot.
            unsafe { l.EndQuery(&self.clock.heap, D3D12_QUERY_TYPE_TIMESTAMP, (self.slot * MARKS + names.len()) as u32) };
            names.push(name);
        }
    }

    /// `frame`: whether a frame is counted with it.
    pub(super) fn close(self, list: &HostList, frame: bool) {
        let names = self.names.into_inner();
        let first = (self.slot * MARKS) as u32;
        // SAFETY: as in `mark`; the ticks go to our slot of the buffer.
        unsafe {
            list.list.EndQuery(&self.clock.heap, D3D12_QUERY_TYPE_TIMESTAMP, first + names.len() as u32);
            list.list.ResolveQueryData(
                &self.clock.heap, D3D12_QUERY_TYPE_TIMESTAMP, first, names.len() as u32 + 1, &self.clock.ticks, u64::from(first) * 8,
            );
        }
        list.hold(Box::new(Read { clock: self.clock, slot: self.slot, names, frame }));
    }
}

/// Held by the list; read when it lets go.
struct Read {
    clock: &'static Clock,
    slot: usize,
    names: Vec<&'static str>,
    frame: bool,
}
impl Drop for Read {
    fn drop(&mut self) {
        // SAFETY: the list has retired, or never ran and left the zeros.
        let ticks = unsafe { self.clock.slot(self.slot).read() };
        TAKEN.fetch_and(!(1 << self.slot), Relaxed);
        let ticks = &ticks[..=self.names.len()];
        if ticks[0] != 0 && ticks.is_sorted() {
            let spent = self.names.iter().zip(ticks.windows(2)).map(|(name, t)| (*name, (t[1] - t[0]) as f64 * 1000.0 / self.clock.hz));
            TALLY.lock().unwrap_or_else(|e| e.into_inner()).add(spent, self.frame);
        }
    }
}

struct Tally {
    spent: Vec<(&'static str, f64)>,
    frames: u32,
    windows: u32,
    /// Windows the last step still stays ([`config::step_after`]).
    rest: u32,
}
static TALLY: Mutex<Tally> = Mutex::new(Tally { spent: Vec::new(), frames: 0, windows: 0, rest: 0 });
/// Steps of `Control::lowered` the budget asks for now.
static STEP: AtomicU32 = AtomicU32::new(0);

pub(super) fn step() -> u32 {
    STEP.load(Relaxed)
}
impl Tally {
    fn add(&mut self, spent: impl Iterator<Item = (&'static str, f64)>, frame: bool) {
        for (name, ms) in spent {
            match self.spent.iter_mut().find(|(n, _)| *n == name) {
                Some((_, sum)) => *sum += ms,
                None => self.spent.push((name, ms)),
            }
        }
        self.frames += u32::from(frame);
        if self.frames >= WINDOW {
            self.settle();
        }
    }

    fn settle(&mut self) {
        let frames = f64::from(self.frames);
        let total = self.spent.iter().map(|(_, ms)| ms).sum::<f64>() / frames;
        let (profile, budget) = (super::running(), super::budget());
        let was = STEP.load(Relaxed);
        let (now, rest) = config::step_after(was, self.rest, total as f32, budget);
        self.rest = rest;
        STEP.store(now, Relaxed);
        if now != was {
            tracing::info!(profile = profile.name(), total_ms = %format_args!("{total:.2}"), ?budget, was, now, "path tracing: less or more work to keep its budget");
        }
        if self.windows.is_multiple_of(LINES) {
            let groups: Vec<String> = self.spent.iter().map(|(name, ms)| format!("{name} {:.2}", ms / frames)).collect();
            tracing::info!(profile = profile.name(), step = was, total_ms = %format_args!("{total:.2}"), groups = groups.join(", "), "path tracing: time on the card, each frame");
        }
        self.windows += 1;
        self.spent.clear();
        self.frames = 0;
    }
}
