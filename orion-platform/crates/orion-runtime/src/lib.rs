//! The Orion runtime: loads one guest program, runs it against the service
//! table, contains its faults, and reports what happened.
//!
//! One host process runs one guest. That keeps the state global and simple,
//! and it makes the operating system's process boundary the outer wall: a
//! guest that corrupts memory takes down its own host and nothing else.
//!
//! Inside the process the guest is held by three things: its imports are
//! bound only to the services in [`services`], every pointer and handle it
//! passes is checked, and a fault raised by its code ends the guest with a
//! report instead of crashing the host.

mod services;

use std::cell::Cell;
use std::fs::File;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use orion_audio::AudioOut;
use orion_core::cache::CacheStats;
use orion_core::config::EngineConfig;
use orion_core::handles::HandleTable;
use orion_core::jobs::{JobPool, JobStats};
use orion_core::log::{Level, Log};
use orion_core::memory::MemoryManager;
use orion_core::telemetry::{self, Finding};
use orion_core::vfs::Vfs;
use orion_gfx::{Gfx, GfxStats};
use orion_input::{Input, InputStats};
use orion_loader::ModuleReport;
use serde::Serialize;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::Threading::{CreateEventW, ExitThread, GetCurrentProcess, GetCurrentThreadId, SetEvent, WaitForMultipleObjects, WaitForSingleObject};

pub use orion_audio::Backend;
pub use orion_input::{ScriptStep, parse_script};
pub use services::NAMES as SERVICE_NAMES;

const HOST: u8 = 0;
const GUEST: u8 = 1;
const SERVICE: u8 = 2;

thread_local! {
    /// What the current thread is running: host code, guest code, or a
    /// service on a guest's behalf. The fault handler reads it.
    static STATE: Cell<u8> = const { Cell::new(HOST) };
}

/// A system handle that closes itself and may cross threads.
pub(crate) struct Win(pub HANDLE);
// SAFETY: kernel handles are process-wide; any thread may use or close one.
unsafe impl Send for Win {}
unsafe impl Sync for Win {}
impl Drop for Win {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value and closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Lets a value live in the process state although its type holds raw
/// pointers. Each use is guarded by a mutex.
pub(crate) struct Shared<T>(pub T);
// SAFETY: the wrapped values (the memory manager's block map, the input and
// audio state) are only reached through a mutex, one thread at a time.
unsafe impl<T> Send for Shared<T> {}
unsafe impl<T> Sync for Shared<T> {}

/// A background read: empty while pending, then the bytes or a status.
pub(crate) type AsyncRead = Arc<Mutex<Option<Result<Vec<u8>, i32>>>>;

pub(crate) enum Object {
    Thread(Arc<Win>),
    Event(Arc<Win>),
    Mutex(Arc<Win>),
    File(Arc<Mutex<File>>),
    Async(AsyncRead),
    Listener(Arc<TcpListener>),
    Stream(Arc<TcpStream>),
}

impl Object {
    fn kind(&self) -> &'static str {
        match self {
            Self::Thread(_) => "thread",
            Self::Event(_) => "event",
            Self::Mutex(_) => "mutex",
            Self::File(_) => "file",
            Self::Async(_) => "pending read",
            Self::Listener(_) => "listener",
            Self::Stream(_) => "connection",
        }
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Debug)]
pub struct RunOptions {
    pub module: PathBuf,
    pub config: EngineConfig,
    /// Read-only files the guest sees as `data:/`.
    pub data_dir: Option<PathBuf>,
    /// The guest's own writable files, `save:/`.
    pub save_dir: Option<PathBuf>,
    /// Shader and pipeline caches, and the guest's `cache:/`.
    pub cache_dir: Option<PathBuf>,
    pub log_file: Option<PathBuf>,
    pub echo: Option<Level>,
    /// Updated a few times a second with what the run is doing.
    pub status_file: Option<PathBuf>,
    /// Save the last presented frame here as a BMP image.
    pub capture_file: Option<PathBuf>,
    /// Never open a window, whatever the guest asks.
    pub headless: bool,
    pub audio: Backend,
    pub input_script: Option<Vec<ScriptStep>>,
    pub timeout: Option<Duration>,
    /// Let the guest connect beyond this machine.
    pub allow_network: bool,
    /// Put the process in a job that caps its memory and forbids children.
    pub isolate: bool,
    pub title: String,
    pub max_guest_log_lines: u64,
    pub max_write_bytes: u64,
}

impl RunOptions {
    pub fn new(module: &Path, config: EngineConfig) -> Self {
        Self {
            module: module.to_owned(),
            config,
            data_dir: None,
            save_dir: None,
            cache_dir: None,
            log_file: None,
            echo: None,
            status_file: None,
            capture_file: None,
            headless: false,
            audio: Backend::Auto,
            input_script: None,
            timeout: None,
            allow_network: false,
            isolate: true,
            title: "Orion".into(),
            max_guest_log_lines: 100_000,
            max_write_bytes: 4 << 30,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Outcome {
    /// `exited`, `aborted`, `fault`, `timeout` or `refused`.
    pub kind: String,
    pub exit_code: Option<i32>,
    pub detail: Option<String>,
}

impl Outcome {
    fn new(kind: &str, exit_code: Option<i32>, detail: Option<String>) -> Self {
        Self { kind: kind.to_owned(), exit_code, detail }
    }
    fn exited(code: i32) -> Self {
        Self::new("exited", Some(code), None)
    }
    /// The host process's exit code for this outcome.
    pub fn process_code(&self) -> i32 {
        match (self.kind.as_str(), self.exit_code) {
            ("exited", Some(0)) => 0,
            ("exited", _) => 10,
            ("aborted", _) => 11,
            ("fault", _) => 12,
            ("timeout", _) => 13,
            _ => 14,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct MemoryReport {
    pub budget_bytes: u64,
    pub peak_bytes: u64,
    pub refused: u64,
    /// Blocks the guest never freed; the host released them.
    pub leaked_blocks: u64,
    pub leaked_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ThreadReport {
    pub spawned: u64,
    /// Guest threads still running when the run ended.
    pub left_running: i64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct FileReport {
    pub opened: u64,
    pub refused: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct NetReport {
    pub opened: u64,
    pub refused: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct AudioReport {
    pub backend: &'static str,
    pub rate: u32,
    pub submitted_frames: u64,
    pub played_frames: u64,
    pub underruns: u64,
    pub period_ms: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ServiceReport {
    pub name: &'static str,
    pub calls: u64,
    pub mean_ns: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RunReport {
    pub abi_version: u32,
    pub outcome: Outcome,
    /// The guest returned, no thread was left behind and nothing leaked.
    pub clean_shutdown: bool,
    pub duration_ms: f64,
    pub load_ms: f64,
    pub module: Option<ModuleReport>,
    pub config: EngineConfig,
    pub isolated: bool,
    pub memory: MemoryReport,
    pub threads: ThreadReport,
    /// Handles the guest never closed, by kind.
    pub leaked_handles: Vec<String>,
    pub files: FileReport,
    pub net: NetReport,
    pub jobs: JobStats,
    pub audio: Option<AudioReport>,
    pub input: InputStats,
    pub gfx: Option<GfxStats>,
    pub last_frame: Option<LastFrame>,
    pub cache: Option<CacheStats>,
    pub services: Vec<ServiceReport>,
    pub service_calls: u64,
    pub service_ms: f64,
    /// Lines by level: debug, info, warning, error.
    pub log_lines: [u64; 4],
    pub findings: Vec<Finding>,
}

pub(crate) struct Process {
    options: RunOptions,
    log: Log,
    started: Instant,
    module_base: usize,
    module_size: usize,
    finished: Win,
    outcome: Mutex<Option<Outcome>>,
    memory: Mutex<Shared<MemoryManager>>,
    handles: Mutex<HandleTable<Object>>,
    vfs: Vfs,
    jobs: JobPool,
    input: Mutex<Shared<Input>>,
    audio: Mutex<Option<(Shared<AudioOut>, u32)>>,
    gfx: Mutex<Option<Gfx>>,
    vsync: AtomicBool,
    gfx_errors: AtomicU64,
    guest_log_lines: AtomicU64,
    threads_spawned: AtomicU64,
    threads_running: AtomicI64,
    files_opened: AtomicU64,
    files_denied: AtomicU64,
    bytes_read: AtomicU64,
    bytes_written: AtomicU64,
    net_opened: AtomicU64,
    net_denied: AtomicU64,
    net_bytes: AtomicU64,
    frame: AtomicU64,
    last_frame_ns: AtomicU64,
    card_committed: AtomicU64,
    calls: [AtomicU64; services::COUNT],
    call_ns: [AtomicU64; services::COUNT],
}

static PROCESS: OnceLock<Process> = OnceLock::new();

pub(crate) fn process() -> Option<&'static Process> {
    PROCESS.get()
}

impl Process {
    /// Records how the run ended, once, and wakes the host.
    fn finish(&self, outcome: Outcome) {
        let mut slot = lock(&self.outcome);
        if slot.is_none() {
            *slot = Some(outcome);
        }
        drop(slot);
        // SAFETY: the event lives as long as the process state.
        unsafe {
            let _ = SetEvent(self.finished.0);
        }
    }
}

// What the fault handler leaves for the landing routine. The handler runs in
// the middle of the faulting instruction, so it only stores plain words.
static FAULT_TAKEN: AtomicBool = AtomicBool::new(false);
static FAULT_CODE: AtomicU32 = AtomicU32::new(0);
static FAULT_ADDRESS: AtomicUsize = AtomicUsize::new(0);
static FAULT_AT: AtomicUsize = AtomicUsize::new(0);
static EMERGENCY_STACK: AtomicUsize = AtomicUsize::new(0);
const EMERGENCY_STACK_BYTES: usize = 256 * 1024;
const STACK_OVERFLOW: u32 = 0xC000_00FD;

fn fault_name(code: u32) -> &'static str {
    match code {
        0xC000_0005 => "access violation",
        0xC000_001D => "illegal instruction",
        0xC000_0094 => "integer division by zero",
        0xC000_0095 => "integer overflow",
        0xC000_0096 => "privileged instruction",
        STACK_OVERFLOW => "stack overflow",
        0xC000_008C => "array bounds exceeded",
        0xC000_0006 => "page could not be read",
        0xC000_0409 => "stack buffer overrun",
        0x8000_0003 => "breakpoint",
        _ => "hardware exception",
    }
}

/// Runs first for every exception in the process. It acts only on a hard
/// fault raised while a guest thread was in guest code; everything else is
/// passed on untouched.
unsafe extern "system" fn on_exception(info: *mut EXCEPTION_POINTERS) -> i32 {
    const CONTINUE_SEARCH: i32 = 0;
    const CONTINUE_EXECUTION: i32 = -1;
    // SAFETY: the system passes valid record and context pointers.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
    let code = record.ExceptionCode.0 as u32;
    if code >> 28 != 0xC && code != 0x8000_0003 {
        return CONTINUE_SEARCH;
    }
    let Some(p) = process() else { return CONTINUE_SEARCH };
    let at = context.Rip as usize;
    let in_module = at.wrapping_sub(p.module_base) < p.module_size;
    let in_guest = STATE.try_with(|s| s.get() == GUEST).unwrap_or(false);
    if !in_module && !in_guest {
        return CONTINUE_SEARCH;
    }
    if !FAULT_TAKEN.swap(true, Relaxed) {
        FAULT_CODE.store(code, Relaxed);
        FAULT_AT.store(at, Relaxed);
        FAULT_ADDRESS.store(if record.NumberParameters >= 2 { record.ExceptionInformation[1] } else { 0 }, Relaxed);
    }
    // Resume the thread in host code that ends it. A thread that ran out of
    // stack gets a spare one; the others keep theirs, below the fault.
    let spare = EMERGENCY_STACK.load(Relaxed);
    let stack = if code == STACK_OVERFLOW && spare != 0 { spare + EMERGENCY_STACK_BYTES - 64 } else { context.Rsp as usize - 512 };
    context.Rsp = ((stack & !0xF) - 8) as u64;
    context.Rip = fault_landing as *const () as usize as u64;
    CONTINUE_EXECUTION
}

/// Where a faulted guest thread resumes: it records the fault and ends.
extern "C" fn fault_landing() -> ! {
    STATE.with(|s| s.set(HOST));
    if let Some(p) = process() {
        let (code, at, address) = (FAULT_CODE.load(Relaxed), FAULT_AT.load(Relaxed), FAULT_ADDRESS.load(Relaxed));
        let place = match at.wrapping_sub(p.module_base) {
            offset if offset < p.module_size => format!("guest module + {offset:#x}"),
            _ => format!("{at:#x}, outside the guest module"),
        };
        let mut detail = format!("{} ({code:#010x}) at {place}", fault_name(code));
        if code == 0xC000_0005 {
            detail.push_str(&format!(", touching address {address:#x}"));
        }
        // SAFETY: a plain query.
        detail.push_str(&format!(", on thread {}", unsafe { GetCurrentThreadId() }));
        p.log.error("runtime", &format!("the guest faulted: {detail}"));
        p.log.flush();
        p.threads_running.fetch_sub(1, Relaxed);
        p.finish(Outcome::new("fault", None, Some(detail)));
    }
    // SAFETY: ends only this guest thread; it holds no host lock, because the
    // handler acts only on faults raised in guest code.
    unsafe { ExitThread(0xC0DE_DEAD) }
}

/// Caps the process's memory and forbids child processes.
fn isolate(memory_mb: u64) -> bool {
    // SAFETY: job creation and assignment with a live, correctly sized block.
    unsafe {
        let Ok(job) = CreateJobObjectW(None, None) else { return false };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        // The guest's budget plus room for the runtime, drivers and caches.
        limits.ProcessMemoryLimit = (memory_mb as usize).saturating_add(2048).saturating_mul(1 << 20);
        let set = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limits as *const _ as *const _, size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32);
        // The job handle is kept open on purpose: the limits last as long as
        // the process does.
        set.is_ok() && AssignProcessToJobObject(job, GetCurrentProcess()).is_ok()
    }
}

#[derive(Serialize)]
struct Status<'a> {
    state: &'a str,
    ms: f64,
    frame: u64,
    recent_fps: f64,
    last_frame_ms: f64,
    memory_committed_bytes: u64,
    memory_budget_bytes: u64,
    card_committed_bytes: u64,
    audio_queued_frames: u64,
    audio_underruns: u64,
    threads_running: i64,
    open_handles: usize,
    service_calls: u64,
    jobs_queued_peak: u64,
    log_lines: [u64; 4],
}

fn write_status(p: &Process, path: &Path, state: &str, last: &mut (Instant, u64)) {
    let frame = p.frame.load(Relaxed);
    let now = Instant::now();
    let span = now.duration_since(last.0).as_secs_f64();
    let recent_fps = if span > 0.0 { (frame - last.1) as f64 / span } else { 0.0 };
    *last = (now, frame);
    let memory = lock(&p.memory).0.stats();
    let audio = lock(&p.audio).as_ref().map(|(a, _)| a.0.stats()).unwrap_or_default();
    let status = Status {
        state,
        ms: p.started.elapsed().as_secs_f64() * 1e3,
        frame,
        recent_fps,
        last_frame_ms: p.last_frame_ns.load(Relaxed) as f64 / 1e6,
        memory_committed_bytes: memory.committed_bytes,
        memory_budget_bytes: memory.budget_bytes,
        card_committed_bytes: p.card_committed.load(Relaxed),
        audio_queued_frames: audio.queued_frames,
        audio_underruns: audio.underruns,
        threads_running: p.threads_running.load(Relaxed),
        open_handles: lock(&p.handles).len(),
        service_calls: p.calls.iter().map(|c| c.load(Relaxed)).sum(),
        jobs_queued_peak: p.jobs.stats().peak_queue,
        log_lines: p.log.counts(),
    };
    // Written beside the file and renamed, so a reader never sees half of it.
    let scratch = path.with_extension("tmp");
    if let Ok(text) = serde_json::to_string(&status)
        && std::fs::write(&scratch, text).is_ok()
    {
        let _ = std::fs::rename(&scratch, path);
    }
}

fn refused(options: RunOptions, log: &Log, detail: String, module: Option<ModuleReport>, load_ms: f64) -> RunReport {
    log.error("runtime", &format!("the module was refused: {detail}"));
    log.flush();
    RunReport {
        abi_version: orion_abi::ABI_VERSION,
        outcome: Outcome::new("refused", None, Some(detail)),
        clean_shutdown: false,
        duration_ms: 0.0,
        load_ms,
        module,
        config: options.config,
        isolated: false,
        memory: MemoryReport::default(),
        threads: ThreadReport::default(),
        leaked_handles: Vec::new(),
        files: FileReport::default(),
        net: NetReport::default(),
        jobs: JobStats::default(),
        audio: None,
        input: InputStats::default(),
        gfx: None,
        last_frame: None,
        cache: None,
        services: Vec::new(),
        service_calls: 0,
        service_ms: 0.0,
        log_lines: log.counts(),
        findings: Vec::new(),
    }
}

/// Loads and runs the guest named in `options` and reports what happened.
/// One run per process: a second call is refused.
pub fn run(options: RunOptions) -> RunReport {
    let log = Log::new(options.log_file.as_deref(), options.echo).unwrap_or_else(|_| Log::new(None, options.echo).expect("a log without a file cannot fail"));
    for reason in &options.config.reasons {
        log.info("config", reason);
    }
    if PROCESS.get().is_some() {
        return refused(options, &log, "this process already ran a guest".into(), None, 0.0);
    }

    let load_started = Instant::now();
    let data = match std::fs::read(&options.module) {
        Ok(data) => data,
        Err(e) => {
            let detail = format!("{} could not be read: {e}", options.module.display());
            return refused(options, &log, detail, None, 0.0);
        }
    };
    let name = options.module.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let module = match orion_loader::load(&data, &name, &services::resolve) {
        Ok(module) => module,
        Err(e) => return refused(options, &log, format!("{e}"), None, load_started.elapsed().as_secs_f64() * 1e3),
    };
    drop(data);
    let load_ms = load_started.elapsed().as_secs_f64() * 1e3;
    let module_report = module.report().clone();

    if let Some(version) = module.export(orion_abi::VERSION_EXPORT) {
        // SAFETY: the export lies inside the mapped image; the read needs no
        // alignment.
        let built_for = unsafe { (version as *const u32).read_unaligned() };
        if built_for != orion_abi::ABI_VERSION {
            let detail = format!("built for ABI {built_for}; this runtime speaks ABI {}", orion_abi::ABI_VERSION);
            return refused(options, &log, detail, Some(module_report), load_ms);
        }
    }
    let Some(entry) = module.export(orion_abi::ENTRY_EXPORT) else {
        let detail = format!("no '{}' export", orion_abi::ENTRY_EXPORT);
        return refused(options, &log, detail, Some(module_report), load_ms);
    };
    log.info(
        "loader",
        &format!(
            "{name}: {} bytes mapped at {:#x}, {} relocations, {} services bound, {:.0} us",
            module_report.image_bytes, module_report.base, module_report.relocations_applied, module_report.services_bound.len(), module_report.load_us
        ),
    );

    let mut vfs = Vfs::default();
    for (mount, dir, writable) in [("data", &options.data_dir, false), ("save", &options.save_dir, true)] {
        if let Some(dir) = dir {
            if writable {
                let _ = std::fs::create_dir_all(dir);
            }
            vfs.mount(mount, dir, writable);
        }
    }
    if let Some(dir) = &options.cache_dir {
        let guest_cache = dir.join("guest");
        let _ = std::fs::create_dir_all(&guest_cache);
        vfs.mount("cache", &guest_cache, true);
    }

    // SAFETY: an unnamed manual-reset event with default security.
    let Ok(finished) = (unsafe { CreateEventW(None, true, false, None) }) else {
        return refused(options, &log, "the system gave no event".into(), Some(module_report), load_ms);
    };
    let isolated = options.isolate && isolate(options.config.guest_memory_mb);
    if options.isolate && !isolated {
        log.warn("runtime", "the process could not be placed in a job; it runs without the memory cap");
    }
    let timeout = options.timeout;
    let status_file = options.status_file.clone();
    let state = Process {
        log,
        started: Instant::now(),
        module_base: module.base(),
        module_size: module.size(),
        finished: Win(finished),
        outcome: Mutex::new(None),
        memory: Mutex::new(Shared(MemoryManager::new(options.config.guest_memory_mb << 20))),
        handles: Mutex::new(HandleTable::new(4096)),
        vfs,
        jobs: JobPool::new(options.config.worker_threads),
        input: Mutex::new(Shared(Input::new(options.input_script.clone()))),
        audio: Mutex::new(None),
        gfx: Mutex::new(None),
        vsync: AtomicBool::new(false),
        gfx_errors: AtomicU64::new(0),
        guest_log_lines: AtomicU64::new(0),
        threads_spawned: AtomicU64::new(0),
        threads_running: AtomicI64::new(0),
        files_opened: AtomicU64::new(0),
        files_denied: AtomicU64::new(0),
        bytes_read: AtomicU64::new(0),
        bytes_written: AtomicU64::new(0),
        net_opened: AtomicU64::new(0),
        net_denied: AtomicU64::new(0),
        net_bytes: AtomicU64::new(0),
        frame: AtomicU64::new(0),
        last_frame_ns: AtomicU64::new(0),
        card_committed: AtomicU64::new(0),
        calls: [const { AtomicU64::new(0) }; services::COUNT],
        call_ns: [const { AtomicU64::new(0) }; services::COUNT],
        options,
    };
    let Ok(()) = PROCESS.set(state) else { unreachable!("checked above; runs do not overlap") };
    let p = process().expect("just set");

    EMERGENCY_STACK.store(Box::leak(vec![0u8; EMERGENCY_STACK_BYTES].into_boxed_slice()).as_ptr() as usize, Relaxed);
    // SAFETY: the handler is a plain function that lives for the process.
    unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) };

    let Some(main) = services::spawn(p, services::Start { entry, argument: 0, main: true }) else {
        p.finish(Outcome::new("refused", None, Some("the guest's main thread could not be created".into())));
        return report(p, Some(module_report), load_ms, isolated, module);
    };

    // The host waits for the guest to return, fault or abort, writing the
    // status file meanwhile, and gives up at the time limit.
    let mut last = (Instant::now(), 0);
    let handles = [main.0, p.finished.0];
    loop {
        // SAFETY: both handles are alive for the whole wait.
        let woke = unsafe { WaitForMultipleObjects(&handles, false, 250) };
        if woke.0 < WAIT_OBJECT_0.0 + 2 {
            break;
        }
        if let Some(path) = &status_file {
            write_status(p, path, "running", &mut last);
        }
        if timeout.is_some_and(|limit| p.started.elapsed() >= limit) {
            p.log.error("runtime", &format!("the guest did not finish within {:.1} s", timeout.unwrap_or_default().as_secs_f64()));
            p.finish(Outcome::new("timeout", None, Some(format!("still running after {:.1} s", timeout.unwrap_or_default().as_secs_f64()))));
            break;
        }
    }
    // The main thread signals the event just before it returns; give it the
    // moment it needs to be gone.
    // SAFETY: a live thread handle.
    unsafe { WaitForSingleObject(main.0, 200) };
    let report = report(p, Some(module_report), load_ms, isolated, module);
    if let Some(path) = &status_file {
        write_status(p, path, &report.outcome.kind, &mut last);
    }
    report
}

#[derive(Clone, Debug, Serialize)]
pub struct LastFrame {
    pub width: u32,
    pub height: u32,
    /// A checksum of the pixels: equal frames have equal checksums.
    pub checksum: String,
    /// Average red, green and blue, 0 to 255.
    pub mean_rgb: [f64; 3],
    /// Share of pixels that differ from the top-left one, in percent.
    pub varied_percent: f64,
    pub saved_to: Option<PathBuf>,
}

fn last_frame_of(device: &mut Gfx, save: Option<&Path>) -> Option<LastFrame> {
    let stats = device.stats();
    if stats.frames == 0 {
        return None;
    }
    let pixels = device.capture().ok()?;
    let count = (pixels.len() / 4).max(1) as f64;
    let mut sums = [0u64; 3];
    let mut varied = 0u64;
    for pixel in pixels.as_chunks::<4>().0 {
        for (sum, value) in sums.iter_mut().zip(pixel) {
            *sum += u64::from(*value);
        }
        varied += u64::from(pixel[..3] != pixels[..3]);
    }
    let saved_to = save.and_then(|path| {
        // A 32-bit top-down bitmap: blue, green, red, unused.
        let (width, height) = (stats.width, stats.height);
        let mut file = Vec::with_capacity(54 + pixels.len());
        file.extend_from_slice(b"BM");
        file.extend_from_slice(&(54 + pixels.len() as u32).to_le_bytes());
        file.extend_from_slice(&[0; 4]);
        file.extend_from_slice(&54u32.to_le_bytes());
        file.extend_from_slice(&40u32.to_le_bytes());
        file.extend_from_slice(&(width as i32).to_le_bytes());
        file.extend_from_slice(&(-(height as i32)).to_le_bytes());
        file.extend_from_slice(&1u16.to_le_bytes());
        file.extend_from_slice(&32u16.to_le_bytes());
        file.extend_from_slice(&[0; 24]);
        for pixel in pixels.as_chunks::<4>().0 {
            file.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
        if let Some(parent) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(path, file).ok().map(|()| path.to_owned())
    });
    Some(LastFrame {
        width: stats.width,
        height: stats.height,
        checksum: orion_core::hash::key(&[&pixels]),
        mean_rgb: sums.map(|s| s as f64 / count),
        varied_percent: varied as f64 / count * 100.0,
        saved_to,
    })
}

fn report(p: &'static Process, module_report: Option<ModuleReport>, load_ms: f64, isolated: bool, module: orion_loader::Module) -> RunReport {
    let duration_ms = p.started.elapsed().as_secs_f64() * 1e3;
    let outcome = lock(&p.outcome).clone().unwrap_or_else(|| Outcome::new("fault", None, Some("the guest's main thread ended without returning".into())));
    p.jobs.wait_idle();

    let left_running = p.threads_running.load(Relaxed).max(0);
    // A guest thread may still be inside a graphics or audio call; wait
    // briefly for the lock rather than hang the report on it.
    let patiently = |ready: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_millis(500);
        while !ready() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    patiently(&|| p.audio.try_lock().is_ok());
    let audio = p.audio.try_lock().ok().and_then(|mut audio| {
        let stats = audio.as_ref().map(|(a, _)| a.0.stats())?;
        if left_running == 0 {
            *audio = None;
        }
        Some(AudioReport {
            backend: match stats.backend {
                orion_audio::BACKEND_DEVICE => "device",
                orion_audio::BACKEND_SILENT => "silent",
                _ => "none",
            },
            rate: stats.rate,
            submitted_frames: stats.submitted_frames,
            played_frames: stats.played_frames,
            underruns: stats.underruns,
            period_ms: stats.period_ns as f64 / 1e6,
        })
    });
    patiently(&|| p.gfx.try_lock().is_ok());
    let mut last_frame = None;
    let (gfx, cache) = match p.gfx.try_lock() {
        Ok(mut gfx) => {
            if left_running == 0 && let Some(device) = gfx.as_mut() {
                // The thread that opened the device is gone; the host takes it over.
                device.adopt();
                last_frame = last_frame_of(device, p.options.capture_file.as_deref());
            }
            let stats = gfx.as_ref().map(|g| (g.stats(), g.cache_stats()));
            // With no guest thread left, the device can be released in order.
            if left_running == 0 {
                *gfx = None;
            }
            stats.unzip()
        }
        Err(_) => (None, None),
    };

    let (memory, leaked_handles) = {
        let mut memory = lock(&p.memory);
        let stats = memory.0.stats();
        let leaked = if left_running == 0 { memory.0.release_all() as u64 } else { stats.live_allocations };
        let report = MemoryReport { budget_bytes: stats.budget_bytes, peak_bytes: stats.peak_bytes, refused: stats.refused, leaked_blocks: leaked, leaked_bytes: stats.committed_bytes };
        let mut handles = lock(&p.handles);
        // The guest's own thread handles are not leaks worth naming when the
        // threads have ended; everything else it left open is.
        let left: Vec<String> = handles.drain().iter().map(|o| o.kind().to_owned()).collect();
        (report, left)
    };

    let services: Vec<ServiceReport> = services::NAMES
        .iter()
        .enumerate()
        .filter_map(|(i, name)| {
            let calls = p.calls[i].load(Relaxed);
            (calls > 0).then(|| ServiceReport { name, calls, mean_ns: p.call_ns[i].load(Relaxed) as f64 / calls as f64 })
        })
        .collect();
    let service_calls = services.iter().map(|s| s.calls).sum();
    let service_ms = p.call_ns.iter().map(|n| n.load(Relaxed)).sum::<u64>() as f64 / 1e6;
    let jobs = p.jobs.stats();

    let findings = telemetry::diagnose(&telemetry::Inputs {
        run_ms: duration_ms,
        frame: gfx.as_ref().and_then(|g| g.frame),
        record_ms: gfx.as_ref().map_or(0.0, |g| g.record_ms),
        wait_ms: gfx.as_ref().map_or(0.0, |g| g.wait_ms),
        present_ms: gfx.as_ref().map_or(0.0, |g| g.present_ms),
        vsync: p.vsync.load(Relaxed),
        service_ms,
        service_calls,
        compile_ms: gfx.as_ref().map_or(0.0, |g| g.compile_ms),
        pipeline_ms: gfx.as_ref().map_or(0.0, |g| g.pipeline_ms),
        shaders_compiled: gfx.as_ref().map_or(0, |g| g.shaders_compiled),
        shader_cache_hits: gfx.as_ref().map_or(0, |g| g.shader_cache_hits),
        pipelines_cold: gfx.as_ref().map_or(0, |g| g.pipelines_cold),
        pipelines_from_cache: gfx.as_ref().map_or(0, |g| g.pipelines_from_cache),
        card_committed_bytes: gfx.as_ref().map_or(0, |g| g.card_peak_bytes),
        card_budget_bytes: gfx.as_ref().map_or(0, |g| g.card_budget_bytes),
        card_refusals: gfx.as_ref().map_or(0, |g| g.card_refusals),
        memory_peak_bytes: memory.peak_bytes,
        memory_budget_bytes: memory.budget_bytes,
        memory_refusals: memory.refused,
        audio_underruns: audio.as_ref().map_or(0, |a| a.underruns),
        audio_played_frames: audio.as_ref().map_or(0, |a| a.played_frames),
        job_peak_queue: jobs.peak_queue,
        job_mean_wait_us: jobs.mean_wait_us,
        job_workers: jobs.workers,
    });

    let clean_shutdown = outcome.kind == "exited" && left_running == 0 && memory.leaked_blocks == 0 && leaked_handles.is_empty();
    if left_running == 0 {
        // No guest code can run any more: its image can be unmapped.
        drop(module);
    } else {
        // Guest threads still execute from the image; it stays mapped until
        // the process ends.
        std::mem::forget(module);
    }
    p.log.info("runtime", &format!("{} after {duration_ms:.1} ms{}", outcome.kind, outcome.exit_code.map(|c| format!(", code {c}")).unwrap_or_default()));
    p.log.flush();
    RunReport {
        abi_version: orion_abi::ABI_VERSION,
        outcome,
        clean_shutdown,
        duration_ms,
        load_ms,
        module: module_report,
        config: p.options.config.clone(),
        isolated,
        memory,
        threads: ThreadReport { spawned: p.threads_spawned.load(Relaxed), left_running },
        leaked_handles,
        files: FileReport {
            opened: p.files_opened.load(Relaxed),
            refused: p.files_denied.load(Relaxed),
            bytes_read: p.bytes_read.load(Relaxed),
            bytes_written: p.bytes_written.load(Relaxed),
        },
        net: NetReport { opened: p.net_opened.load(Relaxed), refused: p.net_denied.load(Relaxed), bytes: p.net_bytes.load(Relaxed) },
        jobs,
        audio,
        input: lock(&p.input).0.stats(),
        gfx,
        last_frame,
        cache,
        services,
        service_calls,
        service_ms,
        log_lines: p.log.counts(),
        findings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_service_has_one_name_and_resolves_to_its_own_address() {
        let mut seen = std::collections::BTreeSet::new();
        for name in SERVICE_NAMES {
            assert!(name.starts_with("orion_"), "{name}");
            let address = services::resolve(name).unwrap_or_else(|| panic!("{name} does not resolve"));
            assert!(seen.insert(address), "{name} shares an address");
        }
        assert_eq!(services::resolve("orion_nothing"), None);
        assert_eq!(services::resolve("CreateFileW"), None);
    }

    #[test]
    fn outcomes_map_to_distinct_process_codes() {
        let codes: Vec<i32> = [Outcome::exited(0), Outcome::exited(3), Outcome::new("aborted", Some(1), None), Outcome::new("fault", None, None), Outcome::new("timeout", None, None), Outcome::new("refused", None, None)]
            .iter()
            .map(Outcome::process_code)
            .collect();
        assert_eq!(codes, [0, 10, 11, 12, 13, 14]);
    }

    #[test]
    fn a_file_that_is_not_a_module_is_refused_with_a_reason() {
        let path = std::env::temp_dir().join(format!("orion-not-a-module-{}.bin", std::process::id()));
        std::fs::write(&path, b"this is not a program").unwrap();
        let config = orion_core::config::derive(&orion_hw::detect(), None, None, &Default::default());
        let report = run(RunOptions { isolate: false, ..RunOptions::new(&path, config) });
        let _ = std::fs::remove_file(&path);
        assert_eq!(report.outcome.kind, "refused");
        assert!(report.outcome.detail.is_some());
        assert!(!report.clean_shutdown);
    }
}
