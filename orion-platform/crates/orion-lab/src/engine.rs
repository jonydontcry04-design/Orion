//! End-to-end tests of the real Orion runtime: each starts `orion.exe` with
//! one of Orion's own guest programs and judges the run by its exit code and
//! the report the runtime wrote. Nothing here links against the runtime, so
//! what is measured is what a user would run.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::{Context, LabError, LabResult, Measurement, percentile};

struct Engine<'a> {
    exe: &'a Path,
    guests: &'a Path,
    work: PathBuf,
}

/// Removes the scratch folder when the test ends, however it ends.
impl Drop for Engine<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.work);
    }
}

struct Finished {
    code: i32,
    wall_ms: f64,
    report: Value,
    log: String,
}

fn failed<T>(what: impl Into<String>) -> Result<T, LabError> {
    Err(LabError::Failed(what.into()))
}

impl<'a> Engine<'a> {
    fn new(context: &'a Context, id: &str) -> Result<Self, LabError> {
        let (Some(exe), Some(guests)) = (context.engine_exe.as_deref(), context.guest_dir.as_deref()) else {
            return Err(LabError::Skipped("the runtime or its guest programs were not found; build them or pass --engine and --guests".into()));
        };
        for needed in ["hello.dll", "suite.dll", "render.dll", "scene.dll", "world.dll", "fault.dll", "rogue.dll", "future.dll"] {
            if !guests.join(needed).is_file() {
                return Err(LabError::Skipped(format!("{needed} is missing from {}", guests.display())));
            }
        }
        let work = context.work_dir.join(format!("engine-{id}-{}", std::process::id()));
        std::fs::create_dir_all(work.join("data")).map_err(|e| LabError::failed("scratch folder", e))?;
        Ok(Self { exe, guests, work })
    }

    fn data(&self, name: &str, contents: &[u8]) -> Result<(), LabError> {
        std::fs::write(self.work.join("data").join(name), contents).map_err(|e| LabError::failed(name, e))
    }

    /// Runs a guest to the end and reads back the runtime's report.
    fn run(&self, guest: &str, tag: &str, extra: &[&str]) -> Result<Finished, LabError> {
        let report_file = self.work.join(format!("{tag}.json"));
        let log_file = self.work.join(format!("{tag}.log"));
        let mut command = Command::new(self.exe);
        command
            .arg("run")
            .arg(self.guests.join(guest))
            .arg("--data")
            .arg(self.work.join("data"))
            .arg("--save")
            .arg(self.work.join("save"))
            .arg("--report")
            .arg(&report_file)
            .arg("--log")
            .arg(&log_file)
            .arg("--quiet")
            .args(extra)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if !extra.contains(&"--cache") {
            command.arg("--cache").arg(self.work.join("cache"));
        }
        if !extra.contains(&"--timeout") {
            command.args(["--timeout", "60"]);
        }
        let started = Instant::now();
        let mut child = command.spawn().map_err(|e| LabError::failed("the runtime did not start", e))?;
        // The runtime enforces its own time limit; this one is for a runtime
        // that itself hangs.
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() < Duration::from_secs(120) => std::thread::sleep(Duration::from_millis(2)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return failed(format!("{guest}: the runtime itself hung and was stopped"));
                }
                Err(e) => return Err(LabError::failed("waiting for the runtime", e)),
            }
        };
        let wall_ms = started.elapsed().as_secs_f64() * 1e3;
        let text = std::fs::read_to_string(&report_file).map_err(|e| LabError::failed(&format!("{guest}: no report was written (exit code {:?})", status.code()), e))?;
        let report = serde_json::from_str(&text).map_err(|e| LabError::failed("the report is not valid JSON", e))?;
        let log = std::fs::read_to_string(&log_file).unwrap_or_default();
        Ok(Finished { code: status.code().unwrap_or(-1), wall_ms, report, log })
    }
}

impl Finished {
    fn number(&self, path: &str) -> f64 {
        self.report.pointer(path).and_then(Value::as_f64).unwrap_or(f64::NAN)
    }

    fn kind(&self) -> &str {
        self.report.pointer("/outcome/kind").and_then(Value::as_str).unwrap_or("?")
    }

    fn detail(&self) -> &str {
        self.report.pointer("/outcome/detail").and_then(Value::as_str).unwrap_or("")
    }

    fn clean(&self) -> bool {
        self.report.pointer("/clean_shutdown").and_then(Value::as_bool).unwrap_or(false)
    }

    /// The run ended by returning zero and left nothing behind.
    fn expect_clean(&self, what: &str) -> Result<(), LabError> {
        if self.code == 0 && self.kind() == "exited" && self.clean() {
            return Ok(());
        }
        let errors: Vec<&str> = self.log.lines().filter(|l| l.contains(" error ")).take(3).collect();
        failed(format!("{what}: {} with exit code {}, clean shutdown {}. {} {}", self.kind(), self.code, self.clean(), self.detail(), errors.join(" | ")))
    }

    fn mean_service_ns(&self, name: &str) -> f64 {
        self.report
            .pointer("/services")
            .and_then(Value::as_array)
            .and_then(|list| list.iter().find(|s| s["name"] == name))
            .and_then(|s| s["mean_ns"].as_f64())
            .unwrap_or(f64::NAN)
    }
}

/// Loads the smallest guest, and checks that what is not a valid guest is
/// refused before any of its code runs.
pub fn boot(context: &Context) -> LabResult {
    let engine = Engine::new(context, "boot")?;
    let mut walls = Vec::new();
    let mut last = None;
    for round in 0..5 {
        let run = engine.run("hello.dll", &format!("hello{round}"), &[])?;
        run.expect_clean("hello")?;
        if !run.log.contains("hello from a guest") {
            return failed("hello: the guest's line is not in the log");
        }
        walls.push(run.wall_ms);
        last = Some(run);
    }
    let last = last.expect("five rounds ran");

    for (guest, reason) in [("future.dll", "ABI 999"), ("rogue.dll", "kernel32.dll")] {
        let run = engine.run(guest, guest, &[])?;
        if run.kind() != "refused" || run.code != 14 || !run.detail().contains(reason) {
            return failed(format!("{guest} should be refused naming {reason}; got {} ({})", run.kind(), run.detail()));
        }
        if run.log.contains("must never be logged") || run.number("/service_calls") != 0.0 {
            return failed(format!("{guest}: its code ran although it was refused"));
        }
    }
    // A file that is no program at all, and a real program cut in half.
    let whole = std::fs::read(engine.guests.join("hello.dll")).map_err(|e| LabError::failed("hello.dll", e))?;
    for (name, bytes) in [("noise.dll", &b"this is not a program"[..]), ("half.dll", &whole[..whole.len() / 2])] {
        let path = engine.work.join(name);
        std::fs::write(&path, bytes).map_err(|e| LabError::failed(name, e))?;
        let run = Engine { exe: engine.exe, guests: &engine.work, work: engine.work.join(format!("sub-{name}")) }.run(name, "bad", &[]);
        match run {
            Ok(run) if run.kind() == "refused" => {}
            Ok(run) => return failed(format!("{name} should be refused; got {}", run.kind())),
            Err(LabError::Failed(why)) => return failed(format!("{name}: {why}")),
            Err(other) => return Err(other),
        }
    }
    Ok(vec![
        Measurement::down("process start to exit", percentile(&mut walls, 50.0), "ms"),
        Measurement::down("module load", last.number("/module/load_us"), "us"),
        Measurement::down("guest run", last.number("/duration_ms"), "ms"),
        Measurement::up("invalid modules refused", 4.0, "of 4"),
    ])
}

/// The lab's data file: the same bytes the suite guest expects.
fn suite_data() -> Vec<u8> {
    (0..1usize << 20).map(|i| (i.wrapping_mul(31).wrapping_add(7) >> 3) as u8).collect()
}

/// Runs the guest that calls every service and checks every answer.
pub fn services(context: &Context) -> LabResult {
    let engine = Engine::new(context, "services")?;
    engine.data("suite-data.bin", &suite_data())?;
    let script = engine.work.join("script.json");
    std::fs::write(&script, r#"[{"at_ms":100,"buttons":["a"]},{"at_ms":300,"buttons":["a","start"]}]"#).map_err(|e| LabError::failed("input script", e))?;
    let run = engine.run("suite.dll", "suite", &["--silent-audio", "--input-script", &script.to_string_lossy()])?;
    let summary = run.log.lines().find(|l| l.contains("suite: ")).unwrap_or("the suite's summary line is missing").to_owned();
    if run.code != 0 || run.kind() != "exited" {
        let failures: Vec<&str> = run.log.lines().filter(|l| l.contains("check failed")).take(4).collect();
        return failed(format!("{} with exit code {}: {summary}. {} {}", run.kind(), run.code, run.detail(), failures.join(" | ")));
    }
    run.expect_clean("suite")?;
    let passed: f64 = summary.split("suite: ").nth(1).and_then(|s| s.split(' ').next()).and_then(|n| n.parse().ok()).unwrap_or(0.0);
    if passed < 80.0 {
        return failed(format!("only {passed} checks ran: {summary}"));
    }
    if run.number("/net/refused") != 1.0 || run.number("/files/refused") < 10.0 {
        return failed("the runtime did not count the refusals the suite provokes");
    }
    Ok(vec![
        Measurement::up("checks passed", passed, "checks"),
        Measurement::down("suite run", run.number("/duration_ms"), "ms"),
        Measurement::down("clock read", run.mean_service_ns("orion_time_ns"), "ns"),
        Measurement::down("mutex lock", run.mean_service_ns("orion_mutex_lock"), "ns"),
        Measurement::down("1 MiB background read, queue wait", run.number("/jobs/mean_wait_us"), "us"),
        Measurement::up("service calls", run.number("/service_calls"), "calls"),
    ])
}

/// Makes the guest fail in every way it knows and checks that each failure
/// ends in a report, not in a crash of the runtime.
pub fn faults(context: &Context) -> LabResult {
    let engine = Engine::new(context, "faults")?;
    // mode, outcome, process exit code, a word the detail must contain, clean shutdown
    let cases: [(&str, &str, i32, &str, bool); 14] = [
        ("null", "fault", 12, "access violation", false),
        ("illegal", "fault", 12, "illegal instruction", false),
        ("divide", "fault", 12, "division by zero", false),
        ("stack", "fault", 12, "stack overflow", false),
        ("wild", "fault", 12, "outside the guest module", false),
        ("thread", "fault", 12, "access violation", false),
        ("abort", "aborted", 11, "", false),
        ("panic", "aborted", 11, "", false),
        ("hang", "timeout", 13, "still running", false),
        ("spin", "timeout", 13, "still running", false),
        ("orphan", "exited", 0, "", false),
        ("leak", "exited", 0, "", false),
        ("hog", "exited", 0, "", true),
        ("flood", "exited", 0, "", true),
    ];
    let mut fault_walls = Vec::new();
    for (mode, kind, code, word, clean) in cases {
        engine.data("fault.cfg", mode.as_bytes())?;
        let extra: &[&str] = match mode {
            "hang" | "spin" => &["--timeout", "1"],
            "hog" => &["--memory-mb", "256"],
            _ => &[],
        };
        let run = engine.run("fault.dll", mode, extra)?;
        if run.kind() != kind || run.code != code || !run.detail().contains(word) || run.clean() != clean {
            return failed(format!("mode {mode}: expected {kind} with exit code {code}; got {} with {} ({}), clean shutdown {}", run.kind(), run.code, run.detail(), run.clean()));
        }
        match mode {
            "leak" if run.number("/memory/leaked_blocks") != 3.0 || run.report.pointer("/leaked_handles").and_then(Value::as_array).map(Vec::len) != Some(2) => {
                return failed("mode leak: the report does not name the three blocks and two handles left behind");
            }
            "orphan" if run.number("/threads/left_running") != 1.0 => return failed("mode orphan: the thread left running is not reported"),
            "hog" if run.number("/memory/refused") < 1.0 || run.number("/memory/peak_bytes") > 256.0 * 1048576.0 => {
                return failed("mode hog: the memory budget was not enforced");
            }
            "panic" if run.report.pointer("/outcome/exit_code").and_then(Value::as_i64) != Some(101) => return failed("mode panic: the abort code is not the panic code"),
            _ => {}
        }
        if kind == "fault" {
            fault_walls.push(run.wall_ms);
        }
    }
    Ok(vec![
        Measurement::up("failures contained", cases.len() as f64, "of 14"),
        Measurement::down("fault to finished report", percentile(&mut fault_walls, 50.0), "ms"),
    ])
}

fn frame_measurements(run: &Finished) -> Vec<Measurement> {
    let mut out = vec![
        Measurement::up("frame rate", run.number("/gfx/frame/average_fps"), "fps"),
        Measurement::down("frame time, median", run.number("/gfx/frame/median_ms"), "ms"),
        Measurement::down("frame time, 99th percentile", run.number("/gfx/frame/p99_ms"), "ms"),
        Measurement::down("frame time, worst", run.number("/gfx/frame/max_ms"), "ms"),
    ];
    let low = run.number("/gfx/frame/low_1_percent_fps");
    if !low.is_nan() {
        out.push(Measurement::up("slowest 1 % of frames", low, "fps"));
    }
    out
}

/// The frame-time workload, off screen and unpaced: how fast the runtime
/// turns a guest's command buffers into frames.
pub fn render(context: &Context) -> LabResult {
    let engine = Engine::new(context, "render")?;
    engine.data("render.cfg", b"3000 1024 256 1")?;
    let run = engine.run("render.dll", "render", &["--silent-audio"])?;
    run.expect_clean("render")?;
    let frames = run.number("/gfx/frames");
    let draws = run.number("/gfx/draws");
    if frames != 3000.0 || draws != 3000.0 * 1024.0 || run.number("/gfx/refused_buffers") != 0.0 {
        return failed(format!("expected 3000 frames of 1024 draws; the device counted {frames} frames and {draws} draws"));
    }
    let seconds = run.number("/gfx/frame/seconds");
    let mut out = frame_measurements(&run);
    out.extend([
        Measurement::up("draws translated", draws / seconds / 1e6, "million per second"),
        Measurement::down("command recording, per frame", run.number("/gfx/record_ms") / frames * 1e3, "us"),
        Measurement::down("waiting for the card, per frame", (run.number("/gfx/wait_ms") + run.number("/gfx/present_ms")) / frames * 1e3, "us"),
        Measurement::down("card memory, peak", run.number("/gfx/card_peak_bytes") / 1048576.0, "MiB"),
    ]);
    Ok(out)
}

/// Two short runs that must end on the same picture: the first with an empty
/// cache, the second taking its shaders and pipeline from disk.
pub fn image(context: &Context) -> LabResult {
    let engine = Engine::new(context, "image")?;
    engine.data("render.cfg", b"120 400 128 1")?;
    // A texture for the guest to stream in through the background reader.
    let texture: Vec<u8> = (0..128u32 * 128).flat_map(|i| [(i % 128 * 2) as u8, (i / 128 * 2) as u8, 200, 255]).collect();
    engine.data("texture.rgba", &texture)?;
    let cache = engine.work.join("fresh-cache");
    let cache_text = cache.to_string_lossy().into_owned();
    let picture = engine.work.join("frame.bmp");
    let picture_text = picture.to_string_lossy().into_owned();
    let cold = engine.run("render.dll", "cold", &["--silent-audio", "--cache", &cache_text, "--capture", &picture_text])?;
    cold.expect_clean("first run")?;
    let warm = engine.run("render.dll", "warm", &["--silent-audio", "--cache", &cache_text])?;
    warm.expect_clean("second run")?;

    let checksum = |run: &Finished| run.report.pointer("/last_frame/checksum").and_then(Value::as_str).unwrap_or("").to_owned();
    if checksum(&cold).is_empty() || checksum(&cold) != checksum(&warm) {
        return failed(format!("the two runs ended on different pictures: {} and {}", checksum(&cold), checksum(&warm)));
    }
    let varied = cold.number("/last_frame/varied_percent");
    if varied.is_nan() || varied <= 20.0 {
        return failed(format!("the picture is nearly empty: {varied:.1} % of it differs from the background"));
    }
    let saved = std::fs::metadata(&picture).map(|m| m.len()).unwrap_or(0);
    if saved != 54 + 1280 * 720 * 4 {
        return failed(format!("the saved picture has {saved} bytes"));
    }
    if !cold.log.contains("streamed from data:/") {
        return failed("the guest did not stream its texture through the background reader");
    }
    if cold.number("/gfx/shaders_compiled") != 2.0 || cold.number("/gfx/pipelines_cold") != 1.0 {
        return failed("the first run did not compile two shaders and one pipeline");
    }
    if warm.number("/gfx/shaders_compiled") != 0.0 || warm.number("/gfx/shader_cache_hits") != 2.0 || warm.number("/gfx/pipelines_from_cache") != 1.0 {
        return failed("the second run did not take its shaders and pipeline from the cache");
    }
    let build = |run: &Finished| run.number("/gfx/compile_ms") + run.number("/gfx/pipeline_ms");
    Ok(vec![
        Measurement::down("shaders and pipeline, empty cache", build(&cold), "ms"),
        Measurement::down("shaders and pipeline, from cache", build(&warm), "ms"),
        Measurement::up("picture covered", varied, "%"),
        Measurement::up("identical pictures", 2.0, "of 2 runs"),
    ])
}

/// The same workload in a window, paced by the display, with sound going to
/// the real output device: frame pacing and audio together.
pub fn av(context: &Context) -> LabResult {
    let engine = Engine::new(context, "av")?;
    engine.data("render.cfg", b"300 256 256 2")?;
    let run = engine.run("render.dll", "av", &[])?;
    run.expect_clean("windowed run")?;
    if run.number("/gfx/frames") != 300.0 {
        return failed(format!("the window showed {} of 300 frames", run.number("/gfx/frames")));
    }
    let device = run.report.pointer("/audio/backend").and_then(Value::as_str) == Some("device");
    let played = run.number("/audio/played_frames");
    if played.is_nan() || played <= 0.0 {
        return failed("no audio was played");
    }
    let mut out = frame_measurements(&run);
    out.extend([
        Measurement::down("frame pacing spread, 99th percentile over median", run.number("/gfx/frame/p99_ms") - run.number("/gfx/frame/median_ms"), "ms"),
        Measurement::down("audio underruns", run.number("/audio/underruns"), "periods"),
        Measurement::up("audio played", played / run.number("/audio/rate"), "s"),
        Measurement::up("real output device", if device { 1.0 } else { 0.0 }, "yes=1"),
    ]);
    Ok(out)
}

/// Solid geometry with a depth buffer, shared vertices through an index
/// buffer and halos blended on top, twice: the pictures must match, and
/// every draw must have been accepted.
pub fn scene(context: &Context) -> LabResult {
    let engine = Engine::new(context, "scene")?;
    engine.data("scene.cfg", b"240 1")?;
    let first = engine.run("scene.dll", "first", &["--silent-audio"])?;
    first.expect_clean("first run")?;
    let second = engine.run("scene.dll", "second", &["--silent-audio"])?;
    second.expect_clean("second run")?;
    let checksum = |run: &Finished| run.report.pointer("/last_frame/checksum").and_then(Value::as_str).unwrap_or("").to_owned();
    if checksum(&first).is_empty() || checksum(&first) != checksum(&second) {
        return failed(format!("the two runs ended on different pictures: {} and {}", checksum(&first), checksum(&second)));
    }
    if first.number("/gfx/draws") != 240.0 * 24.0 || first.number("/gfx/refused_buffers") != 0.0 {
        return failed(format!("{} draws reached the card and {} buffers were refused; 5760 and 0 expected", first.number("/gfx/draws"), first.number("/gfx/refused_buffers")));
    }
    let varied = first.number("/last_frame/varied_percent");
    if varied.is_nan() || varied <= 5.0 {
        return failed(format!("the picture is nearly empty: {varied:.1} % of it differs from the background"));
    }
    Ok(vec![
        Measurement::up("depth-tested, indexed, blended frames per second", first.number("/gfx/frame/average_fps"), "fps"),
        Measurement::down("99th percentile frame", first.number("/gfx/frame/p99_ms"), "ms"),
        Measurement::up("picture covered", varied, "%"),
        Measurement::up("identical pictures", 2.0, "of 2 runs"),
    ])
}

/// A long unpaced run: 60000 frames of the scene. Memory, card memory and
/// open resources at the end must be what they were early on.
pub fn soak(context: &Context) -> LabResult {
    let engine = Engine::new(context, "soak")?;
    engine.data("scene.cfg", b"60000 1")?;
    let run = engine.run("scene.dll", "soak", &["--silent-audio"])?;
    run.expect_clean("soak run")?;
    if run.number("/gfx/draws") != 60000.0 * 24.0 || run.number("/gfx/refused_buffers") != 0.0 {
        return failed(format!("{} draws and {} refused buffers; 1440000 and 0 expected", run.number("/gfx/draws"), run.number("/gfx/refused_buffers")));
    }
    let (peak, card_peak, card_now) = (run.number("/memory/peak_bytes"), run.number("/gfx/card_peak_bytes"), run.number("/gfx/card_committed_bytes"));
    if peak > 4.0 * 1048576.0 {
        return failed(format!("the program's memory peaked at {peak} bytes; it allocates under 1 MiB once"));
    }
    if card_peak > card_now + 4.0 * 1048576.0 {
        return failed(format!("card memory peaked at {card_peak} bytes against {card_now} at the end: something grew and shrank"));
    }
    Ok(vec![
        Measurement::up("frames per second over 60000 frames", run.number("/gfx/frame/average_fps"), "fps"),
        Measurement::down("99th percentile frame", run.number("/gfx/frame/p99_ms"), "ms"),
        Measurement::down("worst frame", run.number("/gfx/frame/max_ms"), "ms"),
        Measurement::down("program memory peak", peak / 1024.0, "KiB"),
        Measurement::down("card memory peak", card_peak / 1048576.0, "MiB"),
    ])
}

/// The external workload: a city of 1500 textured blocks whose mathematics
/// and texture unpacking are done by third-party libraries on a heap served
/// by the runtime, flown by scripted controller input. Once unpaced and off
/// screen for speed, once in a window with sound on the real device.
pub fn world(context: &Context) -> LabResult {
    let engine = Engine::new(context, "world")?;
    let script = engine.work.join("flight.json");
    std::fs::write(
        &script,
        r#"[{"at_ms":0,"left_y":1.0},{"at_ms":700,"left_y":0.6,"right_x":0.6},{"at_ms":1500,"left_x":0.7,"right_x":-0.5,"buttons":["a"]},{"at_ms":2600,"left_y":-0.5,"right_y":-0.3},{"at_ms":3800,"right_x":0.8,"left_trigger":0.4},{"at_ms":5000,"left_y":0.8}]"#,
    )
    .map_err(|e| LabError::failed("input script", e))?;
    let script_text = script.to_string_lossy().into_owned();
    let line = |run: &Finished, key: &str| -> f64 {
        let text = run.log.lines().filter(|l| l.contains("world: ")).flat_map(|l| l.split(", ")).find(|part| part.contains(key)).unwrap_or("");
        text.split(' ').find_map(|word| word.trim_start_matches("\"world:").parse().ok()).unwrap_or(f64::NAN)
    };
    let check = |run: &Finished, what: &str, frames: f64| -> Result<(), LabError> {
        run.expect_clean(what)?;
        if !run.log.contains("24 of 24 textures unpacked and verified") {
            return failed(format!("{what}: the textures did not all unpack to the bytes that were packed"));
        }
        if run.number("/gfx/frames") != frames || run.number("/gfx/refused_buffers") != 0.0 {
            return failed(format!("{what}: {} of {frames} frames, {} buffers refused", run.number("/gfx/frames"), run.number("/gfx/refused_buffers")));
        }
        if run.number("/memory/leaked_blocks") != 0.0 {
            return failed(format!("{what}: {} heap blocks were never freed", run.number("/memory/leaked_blocks")));
        }
        Ok(())
    };

    engine.data("world.cfg", b"3000 1 1500")?;
    let fast = engine.run("world.dll", "fast", &["--silent-audio", "--input-script", &script_text])?;
    check(&fast, "unpaced run", 3000.0)?;
    engine.data("world.cfg", b"600 2 1500")?;
    let shown = engine.run("world.dll", "shown", &["--input-script", &script_text, "--vsync"])?;
    check(&shown, "windowed run", 600.0)?;
    let changes = line(&shown, "input changes");
    if changes.is_nan() || changes < 5.0 || !shown.log.contains("from source 3") {
        return failed(format!("the program saw {changes} of the 6 scripted controller states"));
    }
    if shown.report.pointer("/audio/backend").and_then(Value::as_str) != Some("device") || shown.number("/audio/played_frames").is_nan() || shown.number("/audio/played_frames") <= 0.0 {
        return failed("the windowed run played nothing on the output device");
    }
    Ok(vec![
        Measurement::up("unpaced frame rate", fast.number("/gfx/frame/average_fps"), "fps"),
        Measurement::up("draws per frame, mean", fast.number("/gfx/draws") / 3000.0, "draws"),
        Measurement::down("unpaced frame time, 99th percentile", fast.number("/gfx/frame/p99_ms"), "ms"),
        Measurement::up("draws translated", fast.number("/gfx/draws") / 3000.0 * fast.number("/gfx/frame/average_fps") / 1e6, "million per second"),
        Measurement::down("heap peak", fast.number("/memory/peak_bytes") / 1048576.0, "MiB"),
        Measurement::down("card memory peak", fast.number("/gfx/card_peak_bytes") / 1048576.0, "MiB"),
        Measurement::up("windowed frame rate", shown.number("/gfx/frame/average_fps"), "fps"),
        Measurement::down("windowed frame time, 99th percentile", shown.number("/gfx/frame/p99_ms"), "ms"),
        Measurement::down("audio underruns", shown.number("/audio/underruns"), "periods"),
        Measurement::up("controller states seen", changes, "of 6"),
    ])
}
