//! Lab programs written for Orion. Each exercises one area of a compatibility
//! platform with code and data of our own, so the platform can be measured
//! without any third-party software.
//!
//! A test either passes with measurements, fails with the reason, or is
//! skipped with the reason. Nothing is estimated.

use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};

mod engine;
mod host;
pub mod pe;

#[cfg(windows)]
mod gpu;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Area {
    Cpu,
    Memory,
    Storage,
    Loader,
    Graphics,
    Shaders,
    Input,
    Audio,
    Services,
    Runtime,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Measurement {
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub higher_is_better: bool,
}

impl Measurement {
    pub fn up(name: &str, value: f64, unit: &str) -> Self {
        Self { name: name.to_owned(), value, unit: unit.to_owned(), higher_is_better: true }
    }

    pub fn down(name: &str, value: f64, unit: &str) -> Self {
        Self { name: name.to_owned(), value, unit: unit.to_owned(), higher_is_better: false }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Passed,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Outcome {
    pub id: String,
    pub area: Area,
    pub status: Status,
    pub detail: String,
    pub seconds: f64,
    pub measurements: Vec<Measurement>,
}

#[derive(Debug)]
pub enum LabError {
    Skipped(String),
    Failed(String),
}

impl LabError {
    pub fn failed(what: &str, error: impl std::fmt::Display) -> Self {
        Self::Failed(format!("{what}: {error}"))
    }
}

pub type LabResult = Result<Vec<Measurement>, LabError>;

pub struct Context {
    /// Scratch folder the tests may write to and must leave empty.
    pub work_dir: PathBuf,
    /// Card memory the active profile allows, in MB.
    pub card_budget_mb: Option<u64>,
    /// The Orion runtime to test, and the folder of its guest programs.
    pub engine_exe: Option<PathBuf>,
    pub guest_dir: Option<PathBuf>,
}

pub struct LabTest {
    pub id: &'static str,
    pub area: Area,
    pub about: &'static str,
    run: fn(&Context) -> LabResult,
}

/// Every lab test, in the order they run.
pub fn catalogue() -> Vec<LabTest> {
    let mut tests = vec![
        LabTest { id: "cpu.scaling", area: Area::Cpu, about: "The same fixed work on one thread and on every thread.", run: host::cpu_scaling },
        LabTest { id: "memory.host", area: Area::Memory, about: "Commit, fill and read back 1 GiB of host memory with a checked pattern.", run: host::memory },
        LabTest { id: "storage.read", area: Area::Storage, about: "Write a 128 MiB file, then read it in order and at random.", run: host::storage },
        LabTest { id: "loader.pe", area: Area::Loader, about: "Read the sections and imports of this program's own PE32+ image.", run: pe::lab },
    ];
    #[cfg(windows)]
    tests.extend([
        LabTest { id: "gpu.queue", area: Area::Graphics, about: "Round trips of a command queue signal and its fence.", run: gpu::queue },
        LabTest { id: "gpu.memory", area: Area::Graphics, about: "Commit card memory in blocks within the budget, and give it back.", run: gpu::memory },
        LabTest { id: "shader.pso", area: Area::Shaders, about: "Compile compute shaders never seen before, create their pipelines, then again from cached blobs.", run: gpu::pso },
        LabTest { id: "input.xinput", area: Area::Input, about: "Poll the four controller slots.", run: gpu::xinput },
    ]);
    tests.extend([
        LabTest { id: "engine.boot", area: Area::Runtime, about: "Start the Orion runtime with its smallest guest; modules that are not valid guests must be refused.", run: engine::boot },
        LabTest { id: "engine.services", area: Area::Services, about: "A guest calls every service (memory, time, threads, files, background reads, input, audio, local network) and checks every answer, including to wrong arguments.", run: engine::services },
        LabTest { id: "engine.faults", area: Area::Runtime, about: "A guest fails in 14 ways (bad memory access, illegal instruction, stack overflow, hang, leak, memory hog and more); each must end in a report.", run: engine::faults },
        LabTest { id: "engine.render", area: Area::Graphics, about: "3000 frames of 1024 textured draws through the runtime, off screen and unpaced.", run: engine::render },
        LabTest { id: "engine.image", area: Area::Shaders, about: "Two runs must end on the same picture, the second with shaders and pipeline taken from the disk cache.", run: engine::image },
        LabTest { id: "engine.av", area: Area::Audio, about: "300 frames in a window paced by the display, with sound on the real output device.", run: engine::av },
        LabTest { id: "engine.scene", area: Area::Graphics, about: "Cubes drawn with a depth buffer, back-face culling and an index buffer, with halos blended on top; two runs must end on the same picture.", run: engine::scene },
        LabTest { id: "engine.soak", area: Area::Runtime, about: "60000 frames without pause; memory, card memory and open resources must not grow.", run: engine::soak },
        LabTest { id: "external.world", area: Area::Graphics, about: "A city of 1500 textured blocks built on third-party mathematics and compression libraries, flown by scripted controller input; unpaced off screen, then in a window with sound.", run: engine::world },
    ]);
    tests
}

/// Areas that have no lab test yet, with the reason.
pub fn pending() -> &'static [(Area, &'static str)] {
    &[]
}

/// Runs one test. A panic inside it is a failure of that test only.
pub fn run(test: &LabTest, context: &Context) -> Outcome {
    let started = Instant::now();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (test.run)(context)));
    let seconds = started.elapsed().as_secs_f64();
    let (status, detail, measurements) = match result {
        Ok(Ok(measurements)) => (Status::Passed, String::new(), measurements),
        Ok(Err(LabError::Skipped(why))) => (Status::Skipped, why, Vec::new()),
        Ok(Err(LabError::Failed(why))) => (Status::Failed, why, Vec::new()),
        Err(_) => (Status::Failed, "the test panicked".to_owned(), Vec::new()),
    };
    Outcome { id: test.id.to_owned(), area: test.area, status, detail, seconds, measurements }
}

/// The value below which `percent` of the samples fall. Sorts in place.
pub fn percentile(samples: &mut [f64], percent: f64) -> f64 {
    if samples.is_empty() {
        return f64::NAN;
    }
    samples.sort_by(f64::total_cmp);
    let rank = (percent / 100.0 * (samples.len() - 1) as f64).round() as usize;
    samples[rank.min(samples.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_name_their_area() {
        let tests = catalogue();
        let mut ids: Vec<_> = tests.iter().map(|t| t.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), tests.len());
        assert!(tests.iter().all(|t| t.id.contains('.') && !t.about.is_empty()));
    }

    #[test]
    fn percentiles_pick_real_samples() {
        let mut samples = vec![5.0, 1.0, 3.0, 2.0, 4.0];
        assert_eq!(percentile(&mut samples, 50.0), 3.0);
        assert_eq!(percentile(&mut samples, 0.0), 1.0);
        assert_eq!(percentile(&mut samples, 100.0), 5.0);
        assert!(percentile(&mut [], 50.0).is_nan());
    }

    #[test]
    fn a_panicking_test_fails_alone() {
        fn boom(_: &Context) -> LabResult {
            panic!("lab test panic, expected by the test suite")
        }
        let test = LabTest { id: "x.boom", area: Area::Cpu, about: "panics", run: boom };
        let context = Context { work_dir: std::env::temp_dir(), card_budget_mb: None, engine_exe: None, guest_dir: None };
        let outcome = run(&test, &context);
        assert_eq!(outcome.status, Status::Failed);
        assert!(outcome.measurements.is_empty());
    }

    #[test]
    fn a_skip_keeps_its_reason() {
        fn skip(_: &Context) -> LabResult {
            Err(LabError::Skipped("no device".into()))
        }
        let test = LabTest { id: "x.skip", area: Area::Input, about: "skips", run: skip };
        let context = Context { work_dir: std::env::temp_dir(), card_budget_mb: None, engine_exe: None, guest_dir: None };
        let outcome = run(&test, &context);
        assert_eq!((outcome.status, outcome.detail.as_str()), (Status::Skipped, "no device"));
    }
}
