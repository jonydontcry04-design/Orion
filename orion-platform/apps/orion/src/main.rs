//! `orion`: runs one guest program on the Orion runtime, with a
//! configuration derived from the hardware it finds, and reports what
//! happened.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use orion_core::config::{self, EngineConfig, Overrides};
use orion_core::log::Level;
use orion_profile::TitleProfile;
use orion_runtime::{Backend, RunOptions, RunReport};

const HELP: &str = "\
orion: the Orion runtime

  orion run MODULE [options]      load and run a guest program
  orion info MODULE               map a guest program and describe it, without running it
  orion config [options]          show the configuration this machine gets, and why
  orion services                  list the services a guest may import
  orion monitor STATUS_FILE       follow a running guest through its status file

Options for run:
  --data DIR          read-only files the guest sees as data:/
  --save DIR          the guest's writable files, save:/
  --cache DIR         shader and pipeline caches
  --log FILE          write the log here
  --report FILE       write the run report (JSON) here
  --status FILE       keep a live status file for `orion monitor`
  --capture FILE      save the last presented frame as a BMP image
  --input-script FILE scripted controller input instead of real devices
  --timeout SECONDS   end the run after this long
  --headless          never open a window
  --silent-audio      do not use an output device
  --allow-network     let the guest connect beyond this machine
  --no-isolate        do not cap the process's memory
  --quiet / --verbose echo only errors / echo everything

Options for run and config:
  --profile FILE      a title profile to take budgets from
  --width N --height N --vsync
  --card-mb N --memory-mb N --workers N
";

struct Args(Vec<String>);

impl Args {
    fn value(&mut self, name: &str) -> Result<Option<String>, String> {
        let Some(at) = self.0.iter().position(|a| a == name) else { return Ok(None) };
        if at + 1 >= self.0.len() {
            return Err(format!("{name} needs a value"));
        }
        self.0.remove(at);
        Ok(Some(self.0.remove(at)))
    }

    fn number<T: std::str::FromStr>(&mut self, name: &str) -> Result<Option<T>, String> {
        self.value(name)?.map(|v| v.parse().map_err(|_| format!("{name}: '{v}' is not a number"))).transpose()
    }

    fn flag(&mut self, name: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|a| a != name);
        self.0.len() != before
    }

    fn path(&mut self, name: &str) -> Result<Option<PathBuf>, String> {
        Ok(self.value(name)?.map(PathBuf::from))
    }

    fn rest(self) -> Result<Vec<String>, String> {
        match self.0.iter().find(|a| a.starts_with("--")) {
            Some(unknown) => Err(format!("unknown option {unknown}")),
            None => Ok(self.0),
        }
    }
}

fn main() -> ExitCode {
    let mut all: Vec<String> = std::env::args().skip(1).collect();
    if all.is_empty() || all[0] == "--help" || all[0] == "help" {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let command = all.remove(0);
    let args = Args(all);
    let result = match command.as_str() {
        "run" => run(args),
        "info" => info(args),
        "config" => show_config(args),
        "services" => {
            for name in orion_runtime::SERVICE_NAMES {
                println!("{name}");
            }
            Ok(0)
        }
        "monitor" => monitor(args),
        other => Err(format!("unknown command {other}\n\n{HELP}")),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("orion: {message}");
            ExitCode::from(2)
        }
    }
}

/// The configuration for this machine: hardware, then profile, then what was
/// set by hand.
fn derive(args: &mut Args, cache_dir: Option<&Path>) -> Result<EngineConfig, String> {
    let overrides = Overrides {
        worker_threads: args.number("--workers")?,
        guest_memory_mb: args.number("--memory-mb")?,
        card_budget_mb: args.number("--card-mb")?,
        width: args.number("--width")?,
        height: args.number("--height")?,
        vsync: args.flag("--vsync").then_some(true),
        removal_diagnostics: None,
    };
    let profile = args.path("--profile")?.map(|p| TitleProfile::load(&p).map_err(|e| e.to_string())).transpose()?;
    // A card's capabilities are kept from the last run and asked for again
    // only when the card, its driver or the system changed.
    let (hardware, remembered) = match cache_dir {
        Some(dir) => orion_hw::detect_cached(&dir.join("hardware.json")),
        None => (orion_hw::detect(), false),
    };
    let verdict = profile.as_ref().and_then(|p| config::choose_adapter(&hardware).map(|a| orion_profile::evaluate(p, &hardware, a)));
    let mut config = config::derive(&hardware, profile.as_ref(), verdict.as_ref(), &overrides);
    if remembered {
        config.reasons.push("graphics capabilities taken from the last detection: same card, driver and system".to_owned());
    }
    Ok(config)
}

fn show_config(mut args: Args) -> Result<u8, String> {
    let config = derive(&mut args, None)?;
    args.rest()?;
    println!("{}", serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?);
    Ok(0)
}

fn info(args: Args) -> Result<u8, String> {
    let rest = args.rest()?;
    let [module] = rest.as_slice() else { return Err("info needs one module".into()) };
    let data = std::fs::read(module).map_err(|e| format!("{module} could not be read: {e}"))?;
    let name = Path::new(module).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Imports are bound to a placeholder: the module is mapped and checked
    // but none of its code runs.
    let loaded = orion_loader::load(&data, &name, &|service| orion_runtime::SERVICE_NAMES.contains(&service).then_some(1)).map_err(|e| format!("{module} was refused: {e}"))?;
    println!("{}", serde_json::to_string_pretty(loaded.report()).map_err(|e| e.to_string())?);
    Ok(0)
}

fn summary(report: &RunReport) -> String {
    let mut out = format!(
        "{}{} after {:.1} ms; {} service calls; shutdown {}",
        report.outcome.kind,
        report.outcome.exit_code.map(|c| format!(" (code {c})")).unwrap_or_default(),
        report.duration_ms,
        report.service_calls,
        if report.clean_shutdown { "clean" } else { "not clean" },
    );
    if let Some(detail) = &report.outcome.detail {
        out.push_str(&format!("\n  {detail}"));
    }
    if let Some(frame) = report.gfx.as_ref().and_then(|g| g.frame.as_ref()) {
        out.push_str(&format!("\n  {} frames, {:.1} per second, median {:.2} ms, 99th percentile {:.2} ms", frame.frames, frame.average_fps, frame.median_ms, frame.p99_ms));
    }
    for finding in &report.findings {
        out.push_str(&format!("\n  [{}] {}", finding.area, finding.text));
    }
    out
}

fn run(mut args: Args) -> Result<u8, String> {
    let cache_dir = args.path("--cache")?;
    let own_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("orion-data")));
    let config = derive(&mut args, cache_dir.as_deref().or(own_dir.as_deref()))?;
    let report_file = args.path("--report")?;
    let script = args.path("--input-script")?.map(|p| std::fs::read_to_string(&p).map_err(|e| format!("{} could not be read: {e}", p.display())).and_then(|t| orion_runtime::parse_script(&t))).transpose()?;
    let quiet = args.flag("--quiet");
    let verbose = args.flag("--verbose");
    let data_dir = args.path("--data")?;
    let save_dir = args.path("--save")?;
    let log_file = args.path("--log")?;
    let status_file = args.path("--status")?;
    let capture_file = args.path("--capture")?;
    let timeout = args.number::<f64>("--timeout")?.map(Duration::from_secs_f64);
    let headless = args.flag("--headless");
    let silent = args.flag("--silent-audio");
    let allow_network = args.flag("--allow-network");
    let isolate = !args.flag("--no-isolate");
    let rest = args.rest()?;
    let [module] = rest.as_slice() else { return Err("run needs one module".into()) };
    let module = PathBuf::from(module);

    // Without explicit folders the guest's files live beside the module.
    let home = module.parent().map(Path::to_owned).unwrap_or_default();
    let stem = module.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "guest".into());
    let options = RunOptions {
        data_dir: data_dir.or_else(|| Some(home.join("data")).filter(|d| d.is_dir())),
        save_dir: Some(save_dir.unwrap_or_else(|| home.join("orion-data").join(&stem).join("save"))),
        cache_dir: Some(cache_dir.unwrap_or_else(|| home.join("orion-data").join("cache"))),
        log_file,
        echo: if quiet { Some(Level::Error) } else if verbose { Some(Level::Debug) } else { Some(Level::Info) },
        status_file,
        capture_file,
        headless,
        audio: if silent { Backend::Silent } else { Backend::Auto },
        input_script: script,
        timeout,
        allow_network,
        isolate,
        title: format!("Orion: {stem}"),
        ..RunOptions::new(&module, config)
    };
    let report = orion_runtime::run(options);
    if let Some(path) = report_file {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| format!("{} could not be created: {e}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::write(&path, json).map_err(|e| format!("{} could not be written: {e}", path.display()))?;
    }
    if !quiet {
        eprintln!("{}", summary(&report));
    }
    let code = report.outcome.process_code() as u8;
    if report.threads.left_running > 0 {
        // Guest threads that never returned cannot be unwound; the process
        // ends here, with the report already written.
        std::process::exit(i32::from(code));
    }
    Ok(code)
}

fn monitor(args: Args) -> Result<u8, String> {
    let rest = args.rest()?;
    let [path] = rest.as_slice() else { return Err("monitor needs one status file".into()) };
    let mut last_ms = -1.0;
    let mut stale = 0;
    loop {
        let status: Option<serde_json::Value> = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok());
        let Some(status) = status else {
            stale += 1;
            if stale > 40 {
                return Err(format!("{path} never appeared"));
            }
            std::thread::sleep(Duration::from_millis(250));
            continue;
        };
        let number = |key: &str| status[key].as_f64().unwrap_or(0.0);
        let state = status["state"].as_str().unwrap_or("?").to_owned();
        if number("ms") != last_ms {
            last_ms = number("ms");
            stale = 0;
            println!(
                "{:>8.1} s  {:<8} frame {:>7}  {:>7.1} fps  {:>6.2} ms  memory {:>5} MiB  card {:>5} MiB  audio queue {:>5}  underruns {}  threads {}  handles {}  calls {}",
                last_ms / 1e3,
                state,
                number("frame"),
                number("recent_fps"),
                number("last_frame_ms"),
                number("memory_committed_bytes") as u64 >> 20,
                number("card_committed_bytes") as u64 >> 20,
                number("audio_queued_frames"),
                number("audio_underruns"),
                number("threads_running"),
                number("open_handles"),
                number("service_calls"),
            );
        } else {
            stale += 1;
        }
        if state != "running" {
            return Ok(0);
        }
        if stale > 20 {
            return Err("the status file stopped changing: the runtime is gone".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}
