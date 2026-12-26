//! Frame-pacing figures the interval line does not carry: how many frames of
//! a window were hitches, and the 99.9th percentile over the whole session.
//!
//! A window is about five seconds, a few hundred frames, so its own 99.9th
//! percentile is its longest frame. The session keeps a histogram instead:
//! 0.1 ms steps up to 500 ms, and one last bucket for anything longer.

const STEP_US: u32 = 100;
const BUCKETS: usize = 5001;

/// A time between presents counts as a hitch when it is over twice the median
/// of its window: at a steady 30 frames a second, a frame shown for two
/// refreshes of the title's own cadence or longer.
pub(super) fn hitch_threshold_us(sorted_us: &[u32]) -> Option<u32> {
    let median = *sorted_us.get(sorted_us.len().checked_sub(1)? / 2)?;
    Some(median.saturating_mul(2))
}

pub(super) struct Window {
    pub frames: usize,
    pub hitches: usize,
    pub threshold_ms: f64,
}

pub(super) struct Session {
    histogram: Box<[u64]>,
    frames: u64,
    hitches: u64,
}

impl Session {
    pub(super) fn new() -> Self {
        Self { histogram: vec![0; BUCKETS].into_boxed_slice(), frames: 0, hitches: 0 }
    }

    /// Adds one window's times (sorted ascending, microseconds) and returns
    /// its own figures. An empty window adds nothing.
    pub(super) fn add(&mut self, sorted_us: &[u32]) -> Option<Window> {
        let threshold = hitch_threshold_us(sorted_us)?;
        let hitches = sorted_us.len() - sorted_us.partition_point(|&us| us <= threshold);
        for &us in sorted_us {
            self.histogram[((us / STEP_US) as usize).min(BUCKETS - 1)] += 1;
        }
        self.frames += sorted_us.len() as u64;
        self.hitches += hitches as u64;
        Some(Window { frames: sorted_us.len(), hitches, threshold_ms: f64::from(threshold) / 1e3 })
    }

    pub(super) fn frames(&self) -> u64 {
        self.frames
    }

    pub(super) fn hitches(&self) -> u64 {
        self.hitches
    }

    /// The time that `share` of the session's frames did not exceed, in
    /// milliseconds, to the histogram's 0.1 ms step (upper edge of the bucket).
    /// A time past the last bucket reads as 500.0: "that long or longer".
    pub(super) fn percentile_ms(&self, share: f64) -> Option<f64> {
        if self.frames == 0 {
            return None;
        }
        let rank = ((self.frames - 1) as f64 * share).round() as u64;
        let mut seen = 0;
        for (bucket, &count) in self.histogram.iter().enumerate() {
            seen += count;
            if seen > rank {
                let top = if bucket == BUCKETS - 1 { bucket } else { bucket + 1 };
                return Some(top as f64 * f64::from(STEP_US) / 1e3);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(mut times: Vec<u32>) -> Vec<u32> {
        times.sort_unstable();
        times
    }

    #[test]
    fn a_hitch_is_a_time_over_twice_its_windows_median() {
        let mut session = Session::new();
        // 97 steady frames at 33.3 ms, one exactly at twice that, two above.
        let mut times = vec![33_300; 97];
        times.extend([66_600, 66_601, 120_000]);
        let window = session.add(&sorted(times)).unwrap();
        assert_eq!((window.frames, window.hitches), (100, 2));
        assert!((window.threshold_ms - 66.6).abs() < 1e-9);
        // A steady window has none, whatever its rate.
        assert_eq!(session.add(&[16_600; 300]).unwrap().hitches, 0);
        assert_eq!((session.frames(), session.hitches()), (400, 2));
        assert!(session.add(&[]).is_none());
        assert_eq!(session.frames(), 400);
    }

    #[test]
    fn the_session_percentile_spans_windows_and_keeps_a_tenth_of_a_millisecond() {
        let mut session = Session::new();
        assert_eq!(session.percentile_ms(0.999), None);
        // 1999 frames at 10.04 ms over several windows, then one frame at 80 ms.
        for _ in 0..4 {
            session.add(&[10_040; 400]).unwrap();
        }
        session.add(&sorted([vec![10_040; 399], vec![80_000]].concat())).unwrap();
        assert_eq!(session.frames(), 2000);
        // 99.9 % of 2000 frames is all but the two longest: still a steady frame.
        assert_eq!(session.percentile_ms(0.999), Some(10.1));
        assert_eq!(session.percentile_ms(0.5), Some(10.1));
        assert_eq!(session.percentile_ms(1.0), Some(80.1));
        // Three more long frames move it; no single window would show this.
        session.add(&sorted([vec![10_040; 397], vec![90_000; 3]].concat())).unwrap();
        assert_eq!(session.percentile_ms(0.999), Some(90.1));
    }

    #[test]
    fn a_time_past_the_histogram_reads_as_its_last_bucket() {
        let mut session = Session::new();
        session.add(&[2_000_000]).unwrap();
        assert_eq!(session.percentile_ms(1.0), Some(500.0));
    }
}
