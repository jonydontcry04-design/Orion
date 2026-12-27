//! What the work done once a second costs the frame that carries it: the
//! accounting at a present, the sweep before a submission and the release of
//! what the sweep let go.
//!
//! A slow part is a longer frame at an even beat of one second. Nothing said
//! which part, or that it was this.

use std::time::{Duration, Instant};

/// From here a tick is said. A frame at 100 Hz is 10 ms.
const SLOW: Duration = Duration::from_millis(3);
const PARTS: usize = 12;

pub(crate) struct Tick {
    what: &'static str,
    rest: &'static str,
    start: Instant,
    last: Instant,
    parts: [(&'static str, Duration); PARTS],
    n: usize,
}

impl Tick {
    /// `rest` names what follows the last mark.
    pub(crate) fn start(what: &'static str, rest: &'static str) -> Self {
        let now = Instant::now();
        Self { what, rest, start: now, last: now, parts: [("", Duration::ZERO); PARTS], n: 0 }
    }

    /// Ends the part `name`: all since the mark before.
    pub(crate) fn mark(&mut self, name: &'static str) {
        self.mark_at(name, Instant::now());
    }

    fn mark_at(&mut self, name: &'static str, now: Instant) {
        if let Some(part) = self.parts.get_mut(self.n) {
            *part = (name, now.saturating_duration_since(self.last));
            self.n += 1;
        }
        self.last = now;
    }

    /// The line for a tick that took `total`, its longest part first;
    /// `None` for one that no frame would notice.
    fn slow(&self, total: Duration) -> Option<String> {
        if total < SLOW {
            return None;
        }
        let mut parts = self.parts[..self.n].to_vec();
        parts.sort_by_key(|&(_, took)| std::cmp::Reverse(took));
        let text: Vec<_> = parts.iter().take(3).map(|(name, took)| format!("{name} {:.1}", took.as_secs_f64() * 1e3)).collect();
        Some(text.join(", "))
    }
}

impl Drop for Tick {
    fn drop(&mut self) {
        self.mark(self.rest);
        let total = self.start.elapsed();
        if let Some(parts) = self.slow(total) {
            tracing::warn!(took_ms = total.as_secs_f64() * 1e3, what = self.what, parts = %parts, "second tick: it held up a frame");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_tick_names_its_longest_part_and_a_quick_one_says_nothing() {
        let mut tick = Tick::start("test", "rest");
        let ms = |n| tick_start(&tick) + Duration::from_millis(n);
        let (a, b) = (ms(1), ms(12));
        tick.mark_at("counters", a);
        tick.mark_at("card memory query", b);
        assert_eq!(tick.slow(Duration::from_millis(2)), None);
        assert_eq!(tick.slow(Duration::from_millis(12)).unwrap(), "card memory query 11.0, counters 1.0");
    }

    fn tick_start(tick: &Tick) -> Instant {
        tick.start
    }

    #[test]
    fn more_marks_than_places_are_dropped_not_written_past_the_end() {
        let mut tick = Tick::start("test", "rest");
        (0..PARTS + 3).for_each(|_| tick.mark("part"));
        assert_eq!(tick.n, PARTS);
    }
}
