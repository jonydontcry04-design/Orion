//! What the desktop application does, without its window: the program
//! library, settings, running a program on the engine, following it, the
//! system monitor and the diagnostic lab. The window only forwards commands
//! here, so everything it offers can be tested without it.

use std::fs::File;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use orion_hw::HardwareReport;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::GetSystemTimes;

const NO_WINDOW: u32 = 0x0800_0000;
const LOG_TAIL_LINES: usize = 400;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub width: u32,
    pub height: u32,
    pub vsync: bool,
    pub headless: bool,
    pub silent_audio: bool,
    pub allow_network: bool,
    pub memory_mb: u32,
    pub timeout_s: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { width: 0, height: 0, vsync: true, headless: false, silent_audio: false, allow_network: false, memory_mb: 0, timeout_s: 0 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LastRun {
    pub when_unix: u64,
    pub outcome: String,
    pub exit_code: Option<i64>,
    pub duration_ms: f64,
    pub detail: Option<String>,
    pub run_dir: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Program {
    pub id: String,
    pub name: String,
    pub path: String,
    pub added_unix: u64,
    /// What the loader said about the module when it was added.
    pub module: Value,
    pub runs: u32,
    pub last: Option<LastRun>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Store {
    programs: Vec<Program>,
    settings: Settings,
}

struct Running {
    program: String,
    dir: PathBuf,
    child: Child,
    started_unix: u64,
}

struct LabRun {
    dir: PathBuf,
    child: Child,
}

pub struct Backend {
    data: PathBuf,
    engine: Option<PathBuf>,
    lab: Option<PathBuf>,
    samples: Option<PathBuf>,
    store: Mutex<Store>,
    running: Mutex<Option<Running>>,
    lab_run: Mutex<Option<LabRun>>,
    hardware: Mutex<Option<HardwareReport>>,
    cpu: Mutex<Option<(u64, u64)>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

/// One row per lab test: how many of its runs passed, why one did not, and
/// its first measurement.
fn lab_results(run: &Value) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    for outcome in run["outcomes"].as_array().into_iter().flatten().flat_map(|round| round.as_array().into_iter().flatten()) {
        let at = rows.iter().position(|r| r["id"] == outcome["id"]).unwrap_or_else(|| {
            rows.push(json!({ "id": outcome["id"], "runs": 0, "passed": 0, "detail": "", "metric": outcome["measurements"][0] }));
            rows.len() - 1
        });
        let row = &mut rows[at];
        row["runs"] = json!(row["runs"].as_u64().unwrap_or(0) + 1);
        if outcome["status"] == "passed" {
            row["passed"] = json!(row["passed"].as_u64().unwrap_or(0) + 1);
        } else if row["detail"] == "" {
            row["detail"] = json!(format!("{}: {}", outcome["status"].as_str().unwrap_or("?"), outcome["detail"].as_str().unwrap_or("")));
        }
    }
    rows
}

/// Finds the engine, the lab and the sample programs: beside the application
/// when installed, in the build tree otherwise.
fn locate(here: &Path) -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
    let file = |name: &str| Some(here.join(name)).filter(|p| p.is_file());
    let profile = here.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let built = here.join("..").join("..").join("guests").join("target").join("x86_64-pc-windows-msvc").join(profile);
    let samples = [here.join("guests"), built].into_iter().find(|d| d.join("hello.dll").is_file());
    (file("orion.exe"), file("orion-lab.exe"), samples)
}

impl Backend {
    pub fn new(data: &Path, here: &Path) -> Self {
        let _ = std::fs::create_dir_all(data);
        let store = std::fs::read_to_string(data.join("library.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let (engine, lab, samples) = locate(here);
        Self { data: data.to_owned(), engine, lab, samples, store: Mutex::new(store), running: Mutex::new(None), lab_run: Mutex::new(None), hardware: Mutex::new(None), cpu: Mutex::new(None) }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data
    }

    fn save(&self, store: &Store) -> Result<(), String> {
        let text = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
        let scratch = self.data.join("library.tmp");
        std::fs::write(&scratch, text).and_then(|()| std::fs::rename(&scratch, self.data.join("library.json"))).map_err(|e| format!("la biblioteca no se pudo guardar: {e}"))
    }

    fn engine(&self) -> Result<&Path, String> {
        self.engine.as_deref().ok_or_else(|| "no se encontró orion.exe junto a la aplicación".to_owned())
    }

    fn hardware(&self) -> HardwareReport {
        let mut slot = lock(&self.hardware);
        let report = match slot.as_ref() {
            Some(known) => orion_hw::detect_with(Some(known)),
            None => orion_hw::detect_cached(&self.data.join("cache").join("hardware.json")).0,
        };
        *slot = Some(report.clone());
        report
    }

    /// Processor, memory and graphics-card memory in use right now.
    fn system(&self) -> Value {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: three live out-parameters.
        let cpu = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok().and_then(|()| {
            let (idle, total) = (ticks(idle), ticks(kernel) + ticks(user));
            let before = lock(&self.cpu).replace((idle, total));
            before.filter(|&(_, t)| total > t).map(|(i, t)| 100.0 * (1.0 - (idle - i) as f64 / (total - t) as f64))
        });
        let hardware = self.hardware();
        let card = hardware.adapters.iter().filter(|a| !a.software).max_by_key(|a| a.dedicated_video_mb);
        json!({
            "cpu_percent": cpu,
            "ram_total_mb": hardware.memory.physical_mb,
            "ram_used_mb": hardware.memory.physical_mb.saturating_sub(hardware.memory.physical_free_mb),
            "card": card.map(|a| a.name.clone()),
            "vram_total_mb": card.map(|a| a.dedicated_video_mb),
            "vram_used_mb": card.and_then(|a| a.local_memory.as_ref()).map(|m| m.usage_mb),
            "vram_budget_mb": card.and_then(|a| a.local_memory.as_ref()).map(|m| m.budget_mb),
        })
    }

    fn engine_json(&self, args: &[&str]) -> Result<Value, String> {
        let out = Command::new(self.engine()?).args(args).creation_flags(NO_WINDOW).stdin(Stdio::null()).output().map_err(|e| format!("el motor no arrancó: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().trim_start_matches("orion: ").to_owned());
        }
        serde_json::from_slice(&out.stdout).map_err(|e| format!("respuesta del motor ilegible: {e}"))
    }

    /// Adds a program after the engine's loader has checked it. Nothing in
    /// the module runs for this.
    pub fn add(&self, path: &Path) -> Result<Value, String> {
        let path = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
        let text = path.to_string_lossy().trim_start_matches(r"\\?\").to_owned();
        let module = self.engine_json(&["info", &text])?;
        let mut store = lock(&self.store);
        if let Some(existing) = store.programs.iter().find(|p| p.path.eq_ignore_ascii_case(&text)) {
            return Ok(json!({ "id": existing.id, "already": true }));
        }
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "programa".into());
        let mut id = name.to_lowercase().replace(|c: char| !c.is_ascii_alphanumeric(), "-");
        while store.programs.iter().any(|p| p.id == id) {
            id.push('2');
        }
        store.programs.push(Program { id: id.clone(), name, path: text, added_unix: now(), module, runs: 0, last: None });
        self.save(&store)?;
        Ok(json!({ "id": id, "already": false }))
    }

    fn add_samples(&self) -> Result<Value, String> {
        let dir = self.samples.as_ref().ok_or("esta instalación no incluye programas de ejemplo")?;
        let mut added = 0;
        for name in ["hello", "render", "scene", "world"] {
            if self.add(&dir.join(format!("{name}.dll")))?["already"] == false {
                added += 1;
            }
        }
        Ok(json!({ "added": added }))
    }

    fn start(&self, id: &str) -> Result<Value, String> {
        let mut running = lock(&self.running);
        if running.as_mut().is_some_and(|r| r.child.try_wait().ok().flatten().is_none()) {
            return Err("ya hay un programa en ejecución".into());
        }
        let (program, settings) = {
            let store = lock(&self.store);
            (store.programs.iter().find(|p| p.id == id).cloned().ok_or("ese programa ya no está en la biblioteca")?, store.settings.clone())
        };
        let started = now();
        let dir = self.data.join("runs").join(format!("{id}-{started}"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut command = Command::new(self.engine()?);
        command.arg("run").arg(&program.path).arg("--quiet");
        command.arg("--status").arg(dir.join("status.json")).arg("--report").arg(dir.join("report.json")).arg("--log").arg(dir.join("run.log"));
        command.arg("--capture").arg(dir.join("last-frame.bmp"));
        command.arg("--cache").arg(self.data.join("cache")).arg("--save").arg(self.data.join("saves").join(id));
        for (on, flag) in [(settings.vsync, "--vsync"), (settings.headless, "--headless"), (settings.silent_audio, "--silent-audio"), (settings.allow_network, "--allow-network")] {
            if on {
                command.arg(flag);
            }
        }
        for (value, flag) in [(settings.width, "--width"), (settings.height, "--height"), (settings.memory_mb, "--memory-mb"), (settings.timeout_s, "--timeout")] {
            if value > 0 {
                command.arg(flag).arg(value.to_string());
            }
        }
        let errors = File::create(dir.join("engine-errors.txt")).map_err(|e| e.to_string())?;
        let child = command.creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(errors).spawn().map_err(|e| format!("el motor no arrancó: {e}"))?;
        *running = Some(Running { program: id.to_owned(), dir: dir.clone(), child, started_unix: started });
        Ok(json!({ "run_dir": dir }))
    }

    /// Ends the program this application started, if it is still running.
    pub fn stop(&self) -> Value {
        let mut running = lock(&self.running);
        let stopped = running.as_mut().is_some_and(|r| r.child.try_wait().ok().flatten().is_none() && r.child.kill().is_ok());
        json!({ "stopped": stopped })
    }

    fn poll(&self) -> Value {
        let mut running = lock(&self.running);
        let mut answer = json!({ "active": false, "system": self.system() });
        let Some(run) = running.as_mut() else { return answer };
        let read = |name: &str| std::fs::read_to_string(run.dir.join(name)).ok();
        let exit = run.child.try_wait().ok().flatten();
        let log = read("run.log").unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        answer["program"] = json!(run.program);
        answer["status"] = read("status.json").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        answer["log"] = json!(lines[lines.len().saturating_sub(LOG_TAIL_LINES)..]);
        answer["run_dir"] = json!(run.dir);
        let Some(exit) = exit else {
            answer["active"] = json!(true);
            return answer;
        };
        let report: Option<Value> = read("report.json").and_then(|t| serde_json::from_str(&t).ok());
        let errors = read("engine-errors.txt").unwrap_or_default();
        let last = LastRun {
            when_unix: run.started_unix,
            outcome: report.as_ref().and_then(|r| r["outcome"]["kind"].as_str()).unwrap_or(if exit.code() == Some(2) { "rechazado" } else { "detenido" }).to_owned(),
            exit_code: report.as_ref().and_then(|r| r["outcome"]["exit_code"].as_i64()),
            duration_ms: report.as_ref().and_then(|r| r["duration_ms"].as_f64()).unwrap_or(0.0),
            detail: report.as_ref().and_then(|r| r["outcome"]["detail"].as_str().map(str::to_owned)).or_else(|| Some(errors.trim().to_owned()).filter(|e| !e.is_empty())),
            run_dir: run.dir.to_string_lossy().into_owned(),
        };
        answer["finished"] = json!({ "process_code": exit.code(), "last": last, "report": report, "frame": run.dir.join("last-frame.bmp").is_file() });
        let mut store = lock(&self.store);
        if let Some(program) = store.programs.iter_mut().find(|p| p.id == run.program) {
            program.runs += 1;
            program.last = Some(last);
        }
        let _ = self.save(&store);
        *running = None;
        answer
    }

    fn lab_start(&self, quick: bool) -> Result<Value, String> {
        let lab = self.lab.as_ref().ok_or("no se encontró orion-lab.exe junto a la aplicación")?;
        let mut slot = lock(&self.lab_run);
        if slot.as_mut().is_some_and(|r| r.child.try_wait().ok().flatten().is_none()) {
            return Err("el diagnóstico ya está en marcha".into());
        }
        let dir = self.data.join("lab").join(format!("run-{}", now()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut command = Command::new(lab);
        command.arg("run").arg("--repeat").arg("1").arg("--out").arg(&dir);
        if quick {
            command.arg("--tests").arg("engine.boot,engine.services,engine.faults,engine.image");
        }
        let progress = File::create(dir.join("progress.txt")).map_err(|e| e.to_string())?;
        let child = command.creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(progress).spawn().map_err(|e| format!("el laboratorio no arrancó: {e}"))?;
        *slot = Some(LabRun { dir, child });
        Ok(json!({ "started": true }))
    }

    fn lab_poll(&self) -> Value {
        let mut slot = lock(&self.lab_run);
        let Some(run) = slot.as_mut() else { return json!({ "state": "idle" }) };
        let read = |name: &str| std::fs::read_to_string(run.dir.join(name)).ok();
        let progress = read("progress.txt").unwrap_or_default();
        match run.child.try_wait().ok().flatten() {
            None => json!({ "state": "running", "progress": progress }),
            Some(exit) => json!({
                "state": "done", "code": exit.code(), "progress": progress, "dir": run.dir,
                "summary": read("summary.md"),
                "results": read("results.json").and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|r| lab_results(&r)),
            }),
        }
    }

    fn open(&self, what: &str, path: Option<&str>) -> Result<Value, String> {
        let target = match what {
            "data" => self.data.clone(),
            "run" => {
                // Only folders this application made are opened.
                let dir = PathBuf::from(path.ok_or("falta la carpeta")?);
                if !dir.starts_with(&self.data) || !dir.is_dir() {
                    return Err("esa carpeta no pertenece a Orion".into());
                }
                dir
            }
            _ => return Err("destino desconocido".into()),
        };
        Command::new("explorer.exe").arg(target).spawn().map(|_| json!({})).map_err(|e| e.to_string())
    }

    /// One command from the window.
    pub fn handle(&self, command: &str, args: &Value) -> Result<Value, String> {
        let text = |key: &str| args[key].as_str().ok_or_else(|| format!("falta '{key}'"));
        match command {
            "state" => {
                let store = lock(&self.store);
                Ok(json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "engine": self.engine.is_some(), "lab": self.lab.is_some(), "samples": self.samples.is_some(),
                    "data_dir": self.data, "programs": store.programs, "settings": store.settings,
                }))
            }
            "hardware" => Ok(json!({ "hardware": self.hardware(), "config": self.engine_json(&["config"]).ok() })),
            "add" => self.add(Path::new(text("path")?)),
            "add_samples" => self.add_samples(),
            "remove" => {
                let id = text("id")?;
                let mut store = lock(&self.store);
                store.programs.retain(|p| p.id != id);
                self.save(&store).map(|()| json!({}))
            }
            "settings" => {
                let settings: Settings = serde_json::from_value(args.clone()).map_err(|e| format!("ajustes no válidos: {e}"))?;
                if settings.width > 16384 || settings.height > 16384 || settings.memory_mb > 1 << 20 {
                    return Err("valor fuera de rango".into());
                }
                let mut store = lock(&self.store);
                store.settings = settings;
                self.save(&store).map(|()| json!({}))
            }
            "run" => self.start(text("id")?),
            "stop" => Ok(self.stop()),
            "poll" => Ok(self.poll()),
            "lab_start" => self.lab_start(args["quick"].as_bool().unwrap_or(true)),
            "lab_poll" => Ok(self.lab_poll()),
            "open" => self.open(text("what")?, args["path"].as_str()),
            other => Err(format!("orden desconocida: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The built engine: the tests drive the real one.
    fn built() -> PathBuf {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("target");
        ["release", "debug"].iter().map(|p| target.join(p)).find(|d| d.join("orion.exe").is_file() && locate(d).2.is_some()).expect("build the engine and the guests first (build.ps1)")
    }

    fn fresh(name: &str) -> Backend {
        let data = std::env::temp_dir().join(format!("orion-desktop-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        Backend::new(&data, &built())
    }

    fn finish(b: &Backend) -> Value {
        for _ in 0..600 {
            let poll = b.handle("poll", &Value::Null).unwrap();
            if poll["active"] == false {
                return poll;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the program never finished");
    }

    #[test]
    fn a_program_is_added_run_and_remembered() {
        let b = fresh("run");
        assert_eq!(b.handle("add_samples", &Value::Null).unwrap()["added"], 4);
        assert_eq!(b.handle("add_samples", &Value::Null).unwrap()["added"], 0);
        b.handle("settings", &json!({ "headless": true, "silent_audio": true, "vsync": false })).unwrap();
        b.handle("run", &json!({ "id": "hello" })).unwrap();
        let poll = finish(&b);
        assert_eq!(poll["finished"]["last"]["outcome"], "exited", "{poll}");
        assert_eq!(poll["finished"]["process_code"], 0);
        assert!(poll["log"].as_array().is_some_and(|l| !l.is_empty()));
        // A second application instance sees the same library and history.
        let again = Backend::new(b.data_dir(), &built());
        let state = again.handle("state", &Value::Null).unwrap();
        let hello = state["programs"].as_array().unwrap().iter().find(|p| p["id"] == "hello").unwrap();
        assert_eq!(hello["runs"], 1);
        assert_eq!(state["settings"]["headless"], true);
        let _ = std::fs::remove_dir_all(b.data_dir());
    }

    #[test]
    fn what_the_loader_refuses_never_enters_the_library() {
        let b = fresh("refuse");
        let rogue = locate(&built()).2.unwrap().join("rogue.dll");
        let error = b.add(&rogue).unwrap_err();
        assert!(error.contains("kernel32") || error.contains("refused"), "{error}");
        assert!(b.add(Path::new("no-such-file.dll")).is_err());
        assert_eq!(b.handle("state", &Value::Null).unwrap()["programs"].as_array().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(b.data_dir());
    }

    #[test]
    fn a_running_program_can_be_stopped() {
        let b = fresh("stop");
        let dir = locate(&built()).2.unwrap();
        b.add(&dir.join("fault.dll")).unwrap();
        // The fault program's "hang" mode waits forever.
        let data = dir.join("data");
        let made = !data.is_dir();
        std::fs::create_dir_all(&data).unwrap();
        let config = data.join("fault.cfg");
        let before = std::fs::read(&config).ok();
        std::fs::write(&config, "hang").unwrap();
        b.handle("settings", &json!({ "headless": true, "silent_audio": true })).unwrap();
        b.handle("run", &json!({ "id": "fault" })).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(600));
        assert_eq!(b.handle("poll", &Value::Null).unwrap()["active"], true);
        assert!(b.handle("run", &json!({ "id": "fault" })).is_err());
        assert_eq!(b.stop()["stopped"], true);
        let poll = finish(&b);
        assert_eq!(poll["finished"]["last"]["outcome"], "detenido");
        match before {
            Some(bytes) => std::fs::write(&config, bytes).unwrap(),
            None if made => std::fs::remove_dir_all(&data).unwrap(),
            None => std::fs::remove_file(&config).unwrap(),
        }
        let _ = std::fs::remove_dir_all(b.data_dir());
    }

    #[test]
    fn the_diagnostic_reports_each_test_it_ran() {
        let b = fresh("lab");
        b.handle("lab_start", &json!({ "quick": true })).unwrap();
        assert!(b.handle("lab_start", &json!({ "quick": true })).is_err());
        let mut done = Value::Null;
        for _ in 0..600 {
            done = b.handle("lab_poll", &Value::Null).unwrap();
            if done["state"] == "done" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(done["code"], 0, "{done}");
        let rows = done["results"].as_array().unwrap();
        assert_eq!(rows.iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), ["engine.boot", "engine.services", "engine.faults", "engine.image"]);
        assert!(rows.iter().all(|r| r["runs"] == 1 && r["passed"] == 1 && r["metric"]["value"].is_number()), "{rows:?}");
        let _ = std::fs::remove_dir_all(b.data_dir());
    }

    #[test]
    fn the_system_monitor_reports_real_numbers() {
        let b = fresh("system");
        b.system();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let s = b.system();
        assert!(s["ram_total_mb"].as_u64().unwrap() > 1024);
        assert!(s["ram_used_mb"].as_u64().unwrap() > 0);
        assert!((0.0..=100.0).contains(&s["cpu_percent"].as_f64().unwrap()), "{s}");
        assert!(b.handle("open", &json!({ "what": "run", "path": "C:\\Windows" })).is_err());
        let _ = std::fs::remove_dir_all(b.data_dir());
    }
}
