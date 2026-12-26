//! Turns a run's measurements into findings: where the time went and what
//! held the run back. Every finding quotes the figures it rests on; with no
//! evidence there is no finding.

use serde::Serialize;

use crate::metrics::FrameSummary;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Problem,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Finding {
    pub area: &'static str,
    pub severity: Severity,
    pub text: String,
}

/// What a run measured. Zero or `None` means "not measured", never "fine".
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    pub run_ms: f64,
    pub frame: Option<FrameSummary>,
    /// Time recording commands, waiting for the card and inside present.
    pub record_ms: f64,
    pub wait_ms: f64,
    pub present_ms: f64,
    pub vsync: bool,
    pub service_ms: f64,
    pub service_calls: u64,
    pub compile_ms: f64,
    pub pipeline_ms: f64,
    pub shaders_compiled: u64,
    pub shader_cache_hits: u64,
    pub pipelines_cold: u64,
    pub pipelines_from_cache: u64,
    pub card_committed_bytes: u64,
    pub card_budget_bytes: u64,
    pub card_refusals: u64,
    pub memory_peak_bytes: u64,
    pub memory_budget_bytes: u64,
    pub memory_refusals: u64,
    pub audio_underruns: u64,
    pub audio_played_frames: u64,
    pub job_peak_queue: u64,
    pub job_mean_wait_us: f64,
    pub job_workers: u32,
}

fn share(part: f64, whole: f64) -> f64 {
    if whole > 0.0 { part / whole * 100.0 } else { 0.0 }
}

pub fn diagnose(i: &Inputs) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut add = |area, severity, text: String| out.push(Finding { area, severity, text });

    if let Some(frame) = &i.frame {
        let frame_ms = frame.seconds * 1e3;
        let waiting = share(i.wait_ms + i.present_ms, frame_ms);
        let recording = share(i.record_ms, frame_ms);
        let elsewhere = (100.0 - waiting - recording).max(0.0);
        let limit = if waiting >= 50.0 {
            if i.vsync { "the display's refresh (vertical sync is on)" } else { "the graphics card" }
        } else if recording >= elsewhere {
            "the translation of graphics commands"
        } else {
            "the program's own work between frames"
        };
        add(
            "frame",
            Severity::Info,
            format!(
                "{:.1} frames per second over {} frames; the frame time went {waiting:.0} % to waiting for the card or display, {recording:.0} % to recording commands and {elsewhere:.0} % to the program. The limit is {limit}.",
                frame.average_fps, frame.frames
            ),
        );
        if frame.frames >= 100 && frame.stutters * 100 > frame.frames {
            add(
                "frame",
                Severity::Warning,
                format!("{} of {} frames took more than twice the median of {:.2} ms (worst {:.2} ms).", frame.stutters, frame.frames, frame.median_ms, frame.max_ms),
            );
        }
        if let Some(low) = frame.low_1_percent_fps
            && low < frame.average_fps * 0.5
        {
            add("frame", Severity::Warning, format!("The slowest 1 % of frames ran at {low:.1} per second, under half the average of {:.1}.", frame.average_fps));
        }
    }

    let built = i.shaders_compiled + i.pipelines_cold;
    let reused = i.shader_cache_hits + i.pipelines_from_cache;
    if built > 0 {
        let cost = i.compile_ms + i.pipeline_ms;
        add(
            "shaders",
            if share(cost, i.run_ms) > 25.0 { Severity::Warning } else { Severity::Info },
            format!("{built} shader or pipeline builds took {cost:.1} ms ({:.0} % of the run); {reused} came from the cache. A second run reuses them.", share(cost, i.run_ms)),
        );
    } else if reused > 0 {
        add("shaders", Severity::Info, format!("All {reused} shaders and pipelines came from the cache in {:.1} ms; nothing was compiled.", i.compile_ms + i.pipeline_ms));
    }

    if i.card_refusals > 0 {
        add(
            "card memory",
            Severity::Problem,
            format!("{} requests were refused: {} MiB of the {} MiB budget were committed.", i.card_refusals, i.card_committed_bytes >> 20, i.card_budget_bytes >> 20),
        );
    } else if i.card_budget_bytes > 0 && i.card_budget_bytes != u64::MAX && i.card_committed_bytes * 10 > i.card_budget_bytes * 9 {
        add("card memory", Severity::Warning, format!("{} MiB of the {} MiB budget are committed.", i.card_committed_bytes >> 20, i.card_budget_bytes >> 20));
    }

    if i.memory_refusals > 0 {
        add(
            "memory",
            Severity::Problem,
            format!("{} allocations were refused; the peak was {} MiB of a {} MiB budget.", i.memory_refusals, i.memory_peak_bytes >> 20, i.memory_budget_bytes >> 20),
        );
    }

    if i.audio_underruns > 0 {
        add(
            "audio",
            if i.audio_underruns > 3 { Severity::Problem } else { Severity::Warning },
            format!("The output ran dry {} times while {} frames played: the program fed it too late.", i.audio_underruns, i.audio_played_frames),
        );
    }

    if i.job_peak_queue > u64::from(i.job_workers) * 4 && i.job_mean_wait_us > 2000.0 {
        add(
            "background work",
            Severity::Warning,
            format!("Up to {} jobs queued for {} workers and waited {:.1} ms on average: the workers did not keep up.", i.job_peak_queue, i.job_workers, i.job_mean_wait_us / 1e3),
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(fps: f64, frames: u64) -> FrameSummary {
        FrameSummary { frames, seconds: frames as f64 / fps, average_fps: fps, median_ms: 1e3 / fps, p95_ms: 1e3 / fps, p99_ms: 1e3 / fps, max_ms: 1e3 / fps, ..Default::default() }
    }

    #[test]
    fn nothing_measured_gives_no_findings() {
        assert!(diagnose(&Inputs::default()).is_empty());
    }

    #[test]
    fn the_limit_is_named_from_where_the_time_went() {
        let base = Inputs { frame: Some(frames(60.0, 600)), run_ms: 10_000.0, ..Default::default() };
        let text = |i: &Inputs| diagnose(i)[0].text.clone();
        assert!(text(&Inputs { wait_ms: 9000.0, vsync: true, ..base.clone() }).contains("display's refresh"));
        assert!(text(&Inputs { wait_ms: 9000.0, ..base.clone() }).contains("graphics card"));
        assert!(text(&Inputs { record_ms: 7000.0, ..base.clone() }).contains("translation"));
        assert!(text(&Inputs { record_ms: 500.0, ..base }).contains("program's own work"));
    }

    #[test]
    fn problems_quote_their_figures() {
        let found = diagnose(&Inputs {
            run_ms: 1000.0,
            card_refusals: 2,
            card_committed_bytes: 900 << 20,
            card_budget_bytes: 1024 << 20,
            memory_refusals: 1,
            audio_underruns: 5,
            audio_played_frames: 48_000,
            shaders_compiled: 4,
            compile_ms: 400.0,
            ..Default::default()
        });
        let of = |area: &str| found.iter().find(|f| f.area == area).unwrap();
        assert_eq!(of("card memory").severity, Severity::Problem);
        assert!(of("card memory").text.contains("900 MiB of the 1024 MiB"));
        assert_eq!(of("memory").severity, Severity::Problem);
        assert_eq!(of("audio").severity, Severity::Problem);
        assert_eq!(of("shaders").severity, Severity::Warning);
    }

    #[test]
    fn uneven_frames_are_flagged() {
        let mut frame = frames(60.0, 1000);
        frame.stutters = 40;
        frame.max_ms = 80.0;
        frame.low_1_percent_fps = Some(14.0);
        let found = diagnose(&Inputs { frame: Some(frame), run_ms: 17_000.0, ..Default::default() });
        assert_eq!(found.iter().filter(|f| f.severity == Severity::Warning).count(), 2);
    }
}
