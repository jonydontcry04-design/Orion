//! Orion Auto-Lab: detect the machine, check it against a profile, run the lab
//! tests a number of times, and write what was measured as JSON, CSV and a
//! readable summary. Two runs can be compared metric by metric.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use orion_hw::HardwareReport;
use orion_lab::{Area, Context, Outcome, Status};
use orion_profile::{TitleProfile, Verdict};
use serde::{Deserialize, Serialize};

mod report;

pub const SCHEMA: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Run {
    pub schema: u32,
    pub version: String,
    pub started_unix: u64,
    pub repeats: u32,
    pub hardware: HardwareReport,
    pub profile: Option<Verdict>,
    /// One list of outcomes per repeat.
    pub outcomes: Vec<Vec<Outcome>>,
    pub summary: Vec<Metric>,
    pub notes: Vec<String>,
    pub pending: Vec<(Area, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Metric {
    pub test: String,
    pub metric: String,
    pub unit: String,
    pub higher_is_better: bool,
    pub runs: u32,
    pub median: f64,
    pub min: f64,
    pub max: f64,
    /// Range as a share of the median, in percent.
    pub spread_percent: f64,
}

const HELP: &str = "\
orion-lab: Orion Auto-Lab

  orion-lab hw [--out FILE]                 detect hardware and capabilities
  orion-lab list                            list the lab tests
  orion-lab check --profile FILE            compare this machine with a profile
  orion-lab run [--repeat N] [--tests a,b] [--profile FILE] [--out DIR]
                [--engine ORION_EXE] [--guests DIR]
                                            run lab tests and write a report
  orion-lab compare RUN_A RUN_B [--out FILE]
                                            compare two runs (folders or results.json)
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
        "hw" => hw(args),
        "list" => list(args),
        "check" => check(args),
        "run" => run(args),
        "compare" => compare(args),
        other => Err(format!("unknown command {other}\n\n{HELP}")),
    };
    match result {
        Ok(code) => code,
        Err(message) => {
            eprintln!("orion-lab: {message}");
            ExitCode::from(2)
        }
    }
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{} could not be created: {e}", parent.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{} could not be written: {e}", path.display()))
}

fn hw(mut args: Args) -> Result<ExitCode, String> {
    let out = args.value("--out")?;
    args.rest()?;
    let json = orion_hw::detect().to_json();
    match out {
        Some(path) => write(Path::new(&path), &json)?,
        None => println!("{json}"),
    }
    Ok(ExitCode::SUCCESS)
}

fn list(args: Args) -> Result<ExitCode, String> {
    args.rest()?;
    for test in orion_lab::catalogue() {
        println!("{:<14} {:?}: {}", test.id, test.area, test.about);
    }
    for (area, why) in orion_lab::pending() {
        println!("{:<14} {:?}: {why}", "(pending)", area);
    }
    Ok(ExitCode::SUCCESS)
}

fn verdict(profile: &Path, hardware: &HardwareReport) -> Result<(TitleProfile, Verdict), String> {
    let profile = TitleProfile::load(profile).map_err(|e| e.to_string())?;
    let adapter = hardware.primary_adapter().ok_or("no hardware graphics adapter was found")?;
    let verdict = orion_profile::evaluate(&profile, hardware, adapter);
    Ok((profile, verdict))
}

/// The runtime and its guest programs: where they were said to be, or beside
/// this program (an installed copy), or where a build of the source leaves them.
fn find_engine(engine: Option<String>, guests: Option<String>) -> (Option<PathBuf>, Option<PathBuf>) {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_owned)).unwrap_or_default();
    let engine = engine.map(PathBuf::from).or_else(|| Some(here.join("orion.exe"))).filter(|p| p.is_file());
    let profile = here.file_name().map(|n| n.to_owned()).unwrap_or_default();
    let built = here.join("..").join("..").join("guests").join("target").join("x86_64-pc-windows-msvc").join(profile);
    let guests = guests.map(PathBuf::from).or_else(|| [here.join("guests"), built].into_iter().find(|d| d.is_dir()));
    (engine, guests)
}

fn check(mut args: Args) -> Result<ExitCode, String> {
    let profile = args.value("--profile")?.ok_or("check needs --profile FILE")?;
    args.rest()?;
    let hardware = orion_hw::detect();
    let (_, verdict) = verdict(Path::new(&profile), &hardware)?;
    print!("{}", report::verdict_text(&verdict));
    Ok(if verdict.status == orion_profile::Status::Met { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

fn run(mut args: Args) -> Result<ExitCode, String> {
    let repeats: u32 = match args.value("--repeat")? {
        Some(text) => text.parse().ok().filter(|n| (1..=50).contains(n)).ok_or("--repeat takes a number from 1 to 50")?,
        None => 3,
    };
    let wanted = args.value("--tests")?;
    let profile_path = args.value("--profile")?;
    let out = args.value("--out")?;
    let engine = args.value("--engine")?;
    let guests = args.value("--guests")?;
    args.rest()?;
    let (engine_exe, guest_dir) = find_engine(engine, guests);

    let started_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let dir = out.map_or_else(|| PathBuf::from("runs").join(format!("run-{started_unix}")), PathBuf::from);

    let hardware = orion_hw::detect();
    let (profile, profile_verdict) = match &profile_path {
        Some(path) => verdict(Path::new(path), &hardware).map(|(p, v)| (Some(p), Some(v)))?,
        None => (None, None),
    };

    let catalogue = orion_lab::catalogue();
    let mut selected: Vec<String> = match (&wanted, &profile) {
        (Some(list), _) => list.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
        (None, Some(profile)) if !profile.lab_tests.is_empty() => profile.lab_tests.clone(),
        _ => catalogue.iter().map(|t| t.id.to_owned()).collect(),
    };
    selected.dedup();
    if let Some(unknown) = selected.iter().find(|id| !catalogue.iter().any(|t| t.id == id.as_str())) {
        return Err(format!("there is no lab test called {unknown}; see `orion-lab list`"));
    }

    std::fs::create_dir_all(&dir).map_err(|e| format!("{} could not be created: {e}", dir.display()))?;
    let context = Context { work_dir: dir.clone(), card_budget_mb: profile_verdict.as_ref().and_then(|v| v.card_budget_mb), engine_exe, guest_dir };
    let mut outcomes = Vec::new();
    for repeat in 1..=repeats {
        let mut round = Vec::new();
        for test in catalogue.iter().filter(|t| selected.iter().any(|id| id == t.id)) {
            eprint!("[{repeat}/{repeats}] {:<14} ", test.id);
            let outcome = orion_lab::run(test, &context);
            eprintln!("{:?} in {:.2} s {}", outcome.status, outcome.seconds, outcome.detail);
            round.push(outcome);
        }
        outcomes.push(round);
    }

    let summary = summarise(&outcomes);
    let notes = report::notes(&hardware, &outcomes, &summary);
    let run = Run {
        schema: SCHEMA,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        started_unix,
        repeats,
        hardware,
        profile: profile_verdict,
        outcomes,
        summary,
        notes,
        pending: orion_lab::pending().iter().map(|(a, why)| (*a, (*why).to_owned())).collect(),
    };
    write(&dir.join("results.json"), &serde_json::to_string_pretty(&run).map_err(|e| e.to_string())?)?;
    write(&dir.join("results.csv"), &report::csv(&run.summary))?;
    write(&dir.join("hardware.json"), &run.hardware.to_json())?;
    write(&dir.join("summary.md"), &report::summary(&run))?;
    println!("{}", dir.display());

    let failed = run.outcomes.iter().flatten().any(|o| o.status == Status::Failed);
    Ok(if failed { ExitCode::from(1) } else { ExitCode::SUCCESS })
}

/// Per metric, across the repeats in which its test passed.
pub fn summarise(outcomes: &[Vec<Outcome>]) -> Vec<Metric> {
    let mut samples: BTreeMap<(usize, String, usize, String), (String, bool, Vec<f64>)> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for outcome in outcomes.iter().flatten().filter(|o| o.status == Status::Passed) {
        let test = match order.iter().position(|id| *id == outcome.id) {
            Some(at) => at,
            None => {
                order.push(outcome.id.clone());
                order.len() - 1
            }
        };
        for (at, m) in outcome.measurements.iter().enumerate() {
            let entry = samples
                .entry((test, outcome.id.clone(), at, m.name.clone()))
                .or_insert_with(|| (m.unit.clone(), m.higher_is_better, Vec::new()));
            entry.2.push(m.value);
        }
    }
    samples
        .into_iter()
        .map(|((_, test, _, metric), (unit, higher_is_better, mut values))| {
            let median = orion_lab::percentile(&mut values, 50.0);
            let (min, max) = (values[0], values[values.len() - 1]);
            let spread_percent = if median.abs() > f64::EPSILON { (max - min) / median.abs() * 100.0 } else { 0.0 };
            Metric { test, metric, unit, higher_is_better, runs: values.len() as u32, median, min, max, spread_percent }
        })
        .collect()
}

fn load_run(path: &str) -> Result<Run, String> {
    let mut path = PathBuf::from(path);
    if path.is_dir() {
        path.push("results.json");
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{} could not be read: {e}", path.display()))?;
    let run: Run = serde_json::from_str(&text).map_err(|e| format!("{} is not a run: {e}", path.display()))?;
    if run.schema != SCHEMA {
        return Err(format!("{} has schema {}, this build reads {SCHEMA}", path.display(), run.schema));
    }
    Ok(run)
}

fn compare(mut args: Args) -> Result<ExitCode, String> {
    let out = args.value("--out")?;
    let paths = args.rest()?;
    let [a, b] = paths.as_slice() else { return Err("compare takes two runs".into()) };
    let text = report::comparison(&load_run(a)?, &load_run(b)?);
    match out {
        Some(path) => write(Path::new(&path), &text)?,
        None => print!("{text}"),
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use orion_lab::Measurement;

    use super::*;

    fn outcome(id: &str, status: Status, values: &[(&str, f64)]) -> Outcome {
        Outcome {
            id: id.into(),
            area: Area::Cpu,
            status,
            detail: String::new(),
            seconds: 0.1,
            measurements: values.iter().map(|(n, v)| Measurement::up(n, *v, "u")).collect(),
        }
    }

    #[test]
    fn a_summary_takes_the_median_and_the_range_of_passed_repeats_only() {
        let outcomes = vec![
            vec![outcome("a.x", Status::Passed, &[("m", 10.0)])],
            vec![outcome("a.x", Status::Passed, &[("m", 12.0)])],
            vec![outcome("a.x", Status::Passed, &[("m", 11.0)])],
            vec![outcome("a.x", Status::Failed, &[("m", 999.0)])],
        ];
        let summary = summarise(&outcomes);
        assert_eq!(summary.len(), 1);
        let m = &summary[0];
        assert_eq!((m.runs, m.median, m.min, m.max), (3, 11.0, 10.0, 12.0));
        assert!((m.spread_percent - 200.0 / 11.0).abs() < 1e-9);
    }

    #[test]
    fn a_summary_keeps_the_order_tests_and_metrics_were_reported_in() {
        let outcomes = vec![vec![
            outcome("z.first", Status::Passed, &[("b", 1.0), ("a", 2.0)]),
            outcome("a.second", Status::Passed, &[("c", 3.0)]),
        ]];
        let names: Vec<_> = summarise(&outcomes).into_iter().map(|m| format!("{}/{}", m.test, m.metric)).collect();
        assert_eq!(names, ["z.first/b", "z.first/a", "a.second/c"]);
    }

    #[test]
    fn options_are_taken_with_their_values_and_strangers_are_refused() {
        let mut args = Args(vec!["--repeat".into(), "5".into(), "x".into()]);
        assert_eq!(args.value("--repeat").unwrap().as_deref(), Some("5"));
        assert_eq!(args.value("--out").unwrap(), None);
        assert_eq!(args.rest().unwrap(), ["x"]);
        assert!(Args(vec!["--bogus".into()]).rest().is_err());
        assert!(Args(vec!["--out".into()]).value("--out").is_err());
    }
}
