//! Frame statistics from measured frame times. Every figure is computed from
//! the samples; with too few samples a figure is absent, not guessed.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default)]
pub struct FrameTimes {
    samples_ns: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FrameSummary {
    pub frames: u64,
    pub seconds: f64,
    pub average_fps: f64,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    /// Average rate of the slowest 1 % of frames. Needs at least 100 frames.
    pub low_1_percent_fps: Option<f64>,
    /// As above for the slowest 0.1 %. Needs at least 1000 frames.
    pub low_01_percent_fps: Option<f64>,
    /// Frames that took more than twice the median.
    pub stutters: u64,
}

fn rank(sorted: &[u64], percent: f64) -> f64 {
    let index = (percent / 100.0 * (sorted.len() - 1) as f64).round() as usize;
    sorted[index.min(sorted.len() - 1)] as f64 / 1e6
}

fn slowest_share_fps(sorted: &[u64], share: f64, least: usize) -> Option<f64> {
    if sorted.len() < least {
        return None;
    }
    let count = ((sorted.len() as f64 * share).ceil() as usize).max(1);
    let slowest = &sorted[sorted.len() - count..];
    let mean_ns = slowest.iter().sum::<u64>() as f64 / count as f64;
    (mean_ns > 0.0).then(|| 1e9 / mean_ns)
}

impl FrameTimes {
    pub fn push(&mut self, frame_ns: u64) {
        self.samples_ns.push(frame_ns);
    }

    pub fn len(&self) -> usize {
        self.samples_ns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples_ns.is_empty()
    }

    /// Statistics over every frame but the first `skip`, which pay for device
    /// and pipeline creation rather than for a frame.
    pub fn summary(&self, skip: usize) -> Option<FrameSummary> {
        let mut sorted: Vec<u64> = self.samples_ns.iter().skip(skip).copied().collect();
        if sorted.is_empty() {
            return None;
        }
        sorted.sort_unstable();
        let total_ns: u64 = sorted.iter().sum();
        let median_ns = sorted[(sorted.len() - 1) / 2];
        Some(FrameSummary {
            frames: sorted.len() as u64,
            seconds: total_ns as f64 / 1e9,
            average_fps: if total_ns == 0 { 0.0 } else { sorted.len() as f64 * 1e9 / total_ns as f64 },
            median_ms: median_ns as f64 / 1e6,
            p95_ms: rank(&sorted, 95.0),
            p99_ms: rank(&sorted, 99.0),
            max_ms: rank(&sorted, 100.0),
            low_1_percent_fps: slowest_share_fps(&sorted, 0.01, 100),
            low_01_percent_fps: slowest_share_fps(&sorted, 0.001, 1000),
            stutters: sorted.iter().filter(|&&ns| ns > median_ns.saturating_mul(2)).count() as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_frames_with_one_hitch() {
        let mut times = FrameTimes::default();
        times.push(900_000_000); // start-up, skipped
        for _ in 0..199 {
            times.push(10_000_000);
        }
        times.push(50_000_000);
        let summary = times.summary(1).unwrap();
        assert_eq!(summary.frames, 200);
        assert_eq!(summary.median_ms, 10.0);
        assert_eq!(summary.max_ms, 50.0);
        assert_eq!(summary.stutters, 1);
        // The slowest 1 % of 200 frames are two frames: 50 ms and 10 ms.
        assert!((summary.low_1_percent_fps.unwrap() - 1e9 / 30_000_000.0).abs() < 1e-9);
        assert_eq!(summary.low_01_percent_fps, None);
        assert!((summary.average_fps - 200.0 / 2.04).abs() < 1e-9);
    }

    #[test]
    fn too_few_frames_claim_nothing() {
        let mut times = FrameTimes::default();
        assert_eq!(times.summary(0), None);
        times.push(16_000_000);
        assert_eq!(times.summary(1), None);
        let summary = times.summary(0).unwrap();
        assert_eq!((summary.frames, summary.low_1_percent_fps), (1, None));
    }
}
