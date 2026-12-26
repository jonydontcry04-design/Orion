//! The services a guest imports from `orion_abi.dll`. Each is a plain C
//! function. Nothing a guest passes is trusted: pointers are checked against
//! the address space before use, handles against the table, paths against the
//! mounts, command buffers by the graphics subsystem.
//!
//! Every call is counted and timed, and a panic inside a service ends that
//! call with an error instead of the process.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orion_abi::{AudioStats, FrameStats, MemStats, PadState, file_mode, gfx::open_flags, status};
use orion_audio::AudioOut;
use orion_core::cache::DiskCache;
use orion_core::log::Level;
use orion_core::memory::{guest_slice, guest_slice_mut};
use orion_core::vfs::VfsError;
use orion_gfx::{Gfx, GfxOptions};
use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, CreateThread, ExitThread, GetExitCodeThread, ReleaseMutex, ResetEvent, STACK_SIZE_PARAM_IS_A_RESERVATION, SetEvent, WaitForSingleObject,
};

use crate::{GUEST, HOST, Object, Outcome, Process, SERVICE, STATE, Win, lock, process};

const MAX_PATH_BYTES: usize = 1024;
const MAX_LOG_BYTES: usize = 4096;
const MAX_SHADER_BYTES: usize = 1 << 20;
const MAX_IO_BYTES: usize = 1 << 30;
const MAX_ASYNC_BYTES: u64 = 256 << 20;
const MAX_SLEEP_NS: u64 = 10_000_000_000;
const MAX_GUEST_THREADS: u64 = 256;
const GUEST_STACK_BYTES: usize = 2 << 20;

/// The value a service returns when it could not even start.
trait Failed {
    fn failed() -> Self;
}
impl Failed for i32 {
    fn failed() -> Self {
        status::IO
    }
}
impl Failed for i64 {
    fn failed() -> Self {
        i64::from(status::IO)
    }
}
impl Failed for u32 {
    fn failed() -> Self {
        0
    }
}
impl Failed for u64 {
    fn failed() -> Self {
        0
    }
}
impl Failed for *mut u8 {
    fn failed() -> Self {
        std::ptr::null_mut()
    }
}

struct Scope {
    index: usize,
    started: Instant,
    process: &'static Process,
}

impl Drop for Scope {
    fn drop(&mut self) {
        self.process.calls[self.index].fetch_add(1, Relaxed);
        self.process.call_ns[self.index].fetch_add(self.started.elapsed().as_nanos() as u64, Relaxed);
        STATE.with(|s| s.set(GUEST));
    }
}

macro_rules! services {
    ($( fn $name:ident($p:ident $(, $arg:ident: $ty:ty)*) -> $ret:ty $body:block )*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[repr(usize)]
        enum Id { $($name,)* COUNT }
        pub const COUNT: usize = Id::COUNT as usize;
        pub const NAMES: [&str; COUNT] = [$(stringify!($name),)*];
        $(
            unsafe extern "C" fn $name($($arg: $ty),*) -> $ret {
                let Some($p) = process() else { return <$ret as Failed>::failed() };
                STATE.with(|s| s.set(SERVICE));
                let _scope = Scope { index: Id::$name as usize, started: Instant::now(), process: $p };
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> $ret { $body })) {
                    Ok(value) => value,
                    Err(_) => {
                        $p.log.error("runtime", concat!("service ", stringify!($name), " failed inside the runtime"));
                        <$ret as Failed>::failed()
                    }
                }
            }
        )*
        /// The address a guest import binds to, by name.
        pub fn resolve(name: &str) -> Option<usize> {
            match name {
                $(stringify!($name) => Some($name as *const () as usize),)*
                _ => None,
            }
        }
    };
}

fn text<'a>(pointer: *const u8, len: u64, most: usize) -> Result<&'a str, i32> {
    if len as usize > most {
        return Err(status::BAD_ARGUMENT);
    }
    // SAFETY: the slice lives only for the service call that asked for it.
    let bytes = unsafe { guest_slice(pointer, len as usize) }.ok_or(status::BAD_POINTER)?;
    std::str::from_utf8(bytes).map_err(|_| status::BAD_ARGUMENT)
}

fn bytes<'a>(pointer: *const u8, len: u64) -> Result<&'a [u8], i32> {
    if len as usize > MAX_IO_BYTES {
        return Err(status::BAD_ARGUMENT);
    }
    // SAFETY: as in `text`.
    unsafe { guest_slice(pointer, len as usize) }.ok_or(status::BAD_POINTER)
}

fn bytes_mut<'a>(pointer: *mut u8, len: u64) -> Result<&'a mut [u8], i32> {
    if len as usize > MAX_IO_BYTES {
        return Err(status::BAD_ARGUMENT);
    }
    // SAFETY: as in `text`.
    unsafe { guest_slice_mut(pointer, len as usize) }.ok_or(status::BAD_POINTER)
}

/// Writes a plain value into guest memory after checking the destination.
fn put<T: Copy>(pointer: *mut T, value: T) -> i32 {
    // SAFETY: the range is checked writable; the write needs no alignment.
    match unsafe { guest_slice_mut(pointer.cast::<u8>(), size_of::<T>()) } {
        Some(_) => {
            unsafe { pointer.write_unaligned(value) };
            status::OK
        }
        None => status::BAD_POINTER,
    }
}

fn wait(handle: &Win, timeout_ms: u32) -> i32 {
    // SAFETY: the handle is alive for as long as the reference is.
    match unsafe { WaitForSingleObject(handle.0, timeout_ms) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => status::OK,
        WAIT_TIMEOUT => status::TIMEOUT,
        _ => status::IO,
    }
}

fn insert(p: &Process, object: Object) -> u32 {
    lock(&p.handles).insert(object).unwrap_or(0)
}

fn io_status(error: &std::io::Error) -> i32 {
    use std::io::ErrorKind::*;
    match error.kind() {
        NotFound => status::NOT_FOUND,
        PermissionDenied => status::DENIED,
        TimedOut | WouldBlock => status::TIMEOUT,
        UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe => status::END,
        _ => status::IO,
    }
}

fn vfs_status(error: VfsError) -> i32 {
    match error {
        VfsError::BadPath => status::BAD_ARGUMENT,
        VfsError::NoSuchMount => status::NOT_FOUND,
        VfsError::ReadOnly => status::DENIED,
    }
}

/// Graphics failures are logged a few times, then only counted: a guest that
/// submits a bad buffer every frame must not fill the disk.
fn gfx_failed(p: &Process, what: &str, error: &orion_gfx::GfxError) -> i32 {
    if p.gfx_errors.fetch_add(1, Relaxed) < 16 {
        p.log.warn("gfx", &format!("{what}: {error}"));
    }
    error.status()
}

pub(crate) struct Start {
    pub entry: usize,
    pub argument: u64,
    pub main: bool,
}

/// Where every guest thread begins and, when its code returns, ends.
pub(crate) unsafe extern "system" fn guest_thread(parameter: *mut c_void) -> u32 {
    // SAFETY: the parameter is the box `spawn` leaked for this thread alone.
    let start = unsafe { Box::from_raw(parameter.cast::<Start>()) };
    STATE.with(|s| s.set(GUEST));
    let code = if start.main {
        // SAFETY: the address is the module's entry export; the loader bound
        // and protected the image it lies in.
        let entry: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(start.entry) };
        unsafe { entry() }
    } else {
        // SAFETY: the address was checked to lie inside the guest's image.
        let entry: unsafe extern "C" fn(u64) -> i32 = unsafe { std::mem::transmute(start.entry) };
        unsafe { entry(start.argument) }
    };
    STATE.with(|s| s.set(HOST));
    if let Some(p) = process() {
        p.threads_running.fetch_sub(1, Relaxed);
        if start.main {
            p.finish(Outcome::exited(code));
        }
    }
    code as u32
}

pub(crate) fn spawn(p: &Process, start: Start) -> Option<Win> {
    let parameter = Box::into_raw(Box::new(start));
    p.threads_running.fetch_add(1, Relaxed);
    // SAFETY: the start routine takes ownership of the leaked box.
    let thread = unsafe { CreateThread(None, GUEST_STACK_BYTES, Some(guest_thread), Some(parameter.cast()), STACK_SIZE_PARAM_IS_A_RESERVATION, None) };
    match thread {
        Ok(handle) => {
            p.threads_spawned.fetch_add(1, Relaxed);
            Some(Win(handle))
        }
        Err(_) => {
            p.threads_running.fetch_sub(1, Relaxed);
            // SAFETY: the thread never started, so the box is still ours.
            drop(unsafe { Box::from_raw(parameter) });
            None
        }
    }
}

fn read_whole(path: &std::path::Path) -> Result<Vec<u8>, i32> {
    let mut file = File::open(path).map_err(|e| io_status(&e))?;
    let len = file.metadata().map_err(|e| io_status(&e))?.len();
    if len > MAX_ASYNC_BYTES {
        return Err(status::OUT_OF_BUDGET);
    }
    let mut data = Vec::with_capacity(len as usize);
    file.read_to_end(&mut data).map_err(|e| io_status(&e))?;
    Ok(data)
}

services! {
    fn orion_abi_version(_p) -> u32 {
        orion_abi::ABI_VERSION
    }

    fn orion_log(p, level: u32, message: *const u8, len: u64) -> i32 {
        let message = match text(message, len, MAX_LOG_BYTES) {
            Ok(message) => message,
            Err(code) => return code,
        };
        if p.guest_log_lines.fetch_add(1, Relaxed) >= p.options.max_guest_log_lines {
            return status::OUT_OF_BUDGET;
        }
        p.log.write(Level::from_abi(level), "guest", message);
        status::OK
    }

    fn orion_abort(p, code: i32) -> i32 {
        p.log.error("guest", &format!("the guest aborted with code {code}"));
        p.threads_running.fetch_sub(1, Relaxed);
        p.finish(Outcome::new("aborted", Some(code), None));
        STATE.with(|s| s.set(HOST));
        // SAFETY: ends only the calling guest thread, which owns no host locks.
        unsafe { ExitThread(code as u32) }
    }

    fn orion_mem_alloc(p, size: u64) -> *mut u8 {
        let Ok(size) = usize::try_from(size) else { return std::ptr::null_mut() };
        lock(&p.memory).0.alloc(size).unwrap_or(std::ptr::null_mut())
    }

    fn orion_mem_free(p, block: *mut u8) -> i32 {
        match lock(&p.memory).0.free(block) {
            Ok(()) => status::OK,
            Err(_) => status::BAD_POINTER,
        }
    }

    fn orion_mem_stats(p, out: *mut MemStats) -> i32 {
        let stats = lock(&p.memory).0.stats();
        put(out, stats)
    }

    fn orion_time_ns(p) -> u64 {
        p.started.elapsed().as_nanos() as u64
    }

    fn orion_sleep_ns(_p, duration: u64) -> i32 {
        if duration > MAX_SLEEP_NS {
            return status::BAD_ARGUMENT;
        }
        std::thread::sleep(Duration::from_nanos(duration));
        status::OK
    }

    fn orion_thread_spawn(p, entry: u64, argument: u64) -> u32 {
        // Guest threads start in guest code and nowhere else.
        if (entry as usize).wrapping_sub(p.module_base) >= p.module_size {
            return 0;
        }
        if p.threads_running.load(Relaxed) >= MAX_GUEST_THREADS as i64 {
            return 0;
        }
        match spawn(p, Start { entry: entry as usize, argument, main: false }) {
            Some(thread) => insert(p, Object::Thread(Arc::new(thread))),
            None => 0,
        }
    }

    fn orion_thread_join(p, handle: u32, timeout_ms: u32, exit_code: *mut i32) -> i32 {
        let thread = match lock(&p.handles).get(handle) {
            Some(Object::Thread(thread)) => thread.clone(),
            _ => return status::BAD_HANDLE,
        };
        let waited = wait(&thread, timeout_ms);
        if waited != status::OK {
            return waited;
        }
        let mut code = 0u32;
        // SAFETY: a live thread handle and a live out value.
        if unsafe { GetExitCodeThread(thread.0, &mut code) }.is_err() {
            return status::IO;
        }
        if exit_code.is_null() { status::OK } else { put(exit_code, code as i32) }
    }

    fn orion_event_create(p, manual_reset: u32, signalled: u32) -> u32 {
        // SAFETY: an unnamed event with default security.
        match unsafe { CreateEventW(None, manual_reset != 0, signalled != 0, None) } {
            Ok(event) => insert(p, Object::Event(Arc::new(Win(event)))),
            Err(_) => 0,
        }
    }

    fn orion_event_signal(p, handle: u32) -> i32 {
        match lock(&p.handles).get(handle) {
            // SAFETY: the handle is alive while the table holds it.
            Some(Object::Event(event)) => if unsafe { SetEvent(event.0) }.is_ok() { status::OK } else { status::IO },
            _ => status::BAD_HANDLE,
        }
    }

    fn orion_event_reset(p, handle: u32) -> i32 {
        match lock(&p.handles).get(handle) {
            // SAFETY: as above.
            Some(Object::Event(event)) => if unsafe { ResetEvent(event.0) }.is_ok() { status::OK } else { status::IO },
            _ => status::BAD_HANDLE,
        }
    }

    fn orion_event_wait(p, handle: u32, timeout_ms: u32) -> i32 {
        let event = match lock(&p.handles).get(handle) {
            Some(Object::Event(event)) => event.clone(),
            _ => return status::BAD_HANDLE,
        };
        wait(&event, timeout_ms)
    }

    fn orion_mutex_create(p) -> u32 {
        // SAFETY: an unnamed, unowned mutex with default security.
        match unsafe { CreateMutexW(None, false, None) } {
            Ok(mutex) => insert(p, Object::Mutex(Arc::new(Win(mutex)))),
            Err(_) => 0,
        }
    }

    fn orion_mutex_lock(p, handle: u32, timeout_ms: u32) -> i32 {
        let mutex = match lock(&p.handles).get(handle) {
            Some(Object::Mutex(mutex)) => mutex.clone(),
            _ => return status::BAD_HANDLE,
        };
        wait(&mutex, timeout_ms)
    }

    fn orion_mutex_unlock(p, handle: u32) -> i32 {
        match lock(&p.handles).get(handle) {
            // SAFETY: as above; the system refuses a release by a non-owner.
            Some(Object::Mutex(mutex)) => if unsafe { ReleaseMutex(mutex.0) }.is_ok() { status::OK } else { status::DENIED },
            _ => status::BAD_HANDLE,
        }
    }

    fn orion_close(p, handle: u32) -> i32 {
        match lock(&p.handles).remove(handle) {
            Some(_) => status::OK,
            None => status::BAD_HANDLE,
        }
    }

    fn orion_file_open(p, path: *const u8, len: u64, mode: u32) -> u32 {
        let Ok(path) = text(path, len, MAX_PATH_BYTES) else { return 0 };
        let write = mode != file_mode::READ;
        let resolved = match p.vfs.resolve(path, write) {
            Ok(resolved) => resolved,
            Err(e) => {
                p.files_denied.fetch_add(1, Relaxed);
                p.log.debug("files", &format!("'{path}' refused: {}", status::name(vfs_status(e))));
                return 0;
            }
        };
        let mut options = OpenOptions::new();
        match mode {
            file_mode::READ => options.read(true),
            file_mode::WRITE => options.write(true).create(true).truncate(true),
            file_mode::APPEND => options.append(true).create(true),
            _ => return 0,
        };
        if write && let Some(parent) = resolved.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match options.open(&resolved.path) {
            Ok(file) => {
                p.files_opened.fetch_add(1, Relaxed);
                insert(p, Object::File(Arc::new(Mutex::new(file))))
            }
            Err(_) => 0,
        }
    }

    fn orion_file_read(p, handle: u32, buffer: *mut u8, len: u64) -> i64 {
        let file = match lock(&p.handles).get(handle) {
            Some(Object::File(file)) => file.clone(),
            _ => return i64::from(status::BAD_HANDLE),
        };
        let buffer = match bytes_mut(buffer, len) {
            Ok(buffer) => buffer,
            Err(code) => return i64::from(code),
        };
        match lock(&file).read(buffer) {
            Ok(read) => {
                p.bytes_read.fetch_add(read as u64, Relaxed);
                read as i64
            }
            Err(e) => i64::from(io_status(&e)),
        }
    }

    fn orion_file_write(p, handle: u32, buffer: *const u8, len: u64) -> i64 {
        let file = match lock(&p.handles).get(handle) {
            Some(Object::File(file)) => file.clone(),
            _ => return i64::from(status::BAD_HANDLE),
        };
        let buffer = match bytes(buffer, len) {
            Ok(buffer) => buffer,
            Err(code) => return i64::from(code),
        };
        if p.bytes_written.load(Relaxed) + buffer.len() as u64 > p.options.max_write_bytes {
            return i64::from(status::OUT_OF_BUDGET);
        }
        match lock(&file).write_all(buffer) {
            Ok(()) => {
                p.bytes_written.fetch_add(buffer.len() as u64, Relaxed);
                buffer.len() as i64
            }
            Err(e) => i64::from(io_status(&e)),
        }
    }

    fn orion_file_size(p, handle: u32) -> i64 {
        match lock(&p.handles).get(handle) {
            Some(Object::File(file)) => lock(file).metadata().map_or_else(|e| i64::from(io_status(&e)), |m| m.len() as i64),
            _ => i64::from(status::BAD_HANDLE),
        }
    }

    fn orion_file_seek(p, handle: u32, offset: u64) -> i64 {
        match lock(&p.handles).get(handle) {
            Some(Object::File(file)) => lock(file).seek(SeekFrom::Start(offset)).map_or_else(|e| i64::from(io_status(&e)), |at| at as i64),
            _ => i64::from(status::BAD_HANDLE),
        }
    }

    fn orion_file_read_async(p, path: *const u8, len: u64) -> u32 {
        let Ok(path) = text(path, len, MAX_PATH_BYTES) else { return 0 };
        let Ok(resolved) = p.vfs.resolve(path, false) else {
            p.files_denied.fetch_add(1, Relaxed);
            return 0;
        };
        let slot: crate::AsyncRead = Arc::new(Mutex::new(None));
        let (result, process) = (slot.clone(), p);
        let queued = p.jobs.submit(move || {
            let read = read_whole(&resolved.path);
            if let Ok(data) = &read {
                process.bytes_read.fetch_add(data.len() as u64, Relaxed);
                process.files_opened.fetch_add(1, Relaxed);
            }
            *lock(&result) = Some(read);
        });
        if queued { insert(p, Object::Async(slot)) } else { 0 }
    }

    fn orion_async_poll(p, handle: u32, size: *mut u64) -> i32 {
        let slot = match lock(&p.handles).get(handle) {
            Some(Object::Async(slot)) => slot.clone(),
            _ => return status::BAD_HANDLE,
        };
        let state = lock(&slot);
        match &*state {
            None => status::TIMEOUT,
            Some(Err(code)) => *code,
            Some(Ok(data)) => if size.is_null() { status::OK } else { put(size, data.len() as u64) },
        }
    }

    fn orion_async_take(p, handle: u32, buffer: *mut u8, len: u64) -> i64 {
        let slot = match lock(&p.handles).get(handle) {
            Some(Object::Async(slot)) => slot.clone(),
            _ => return i64::from(status::BAD_HANDLE),
        };
        let buffer = match bytes_mut(buffer, len) {
            Ok(buffer) => buffer,
            Err(code) => return i64::from(code),
        };
        let state = lock(&slot);
        match &*state {
            None => i64::from(status::TIMEOUT),
            Some(Err(code)) => i64::from(*code),
            Some(Ok(data)) if data.len() > buffer.len() => i64::from(status::BAD_ARGUMENT),
            Some(Ok(data)) => {
                buffer[..data.len()].copy_from_slice(data);
                data.len() as i64
            }
        }
    }

    fn orion_input_poll(p, slot: u32, out: *mut PadState) -> i32 {
        match lock(&p.input).0.poll(slot) {
            Some(state) => put(out, state),
            None => status::BAD_ARGUMENT,
        }
    }

    fn orion_audio_open(p, rate: u32, channels: u32) -> i32 {
        let mut audio = lock(&p.audio);
        if audio.is_some() {
            return status::BAD_ARGUMENT;
        }
        match AudioOut::open(rate, channels, p.options.audio, 1.0) {
            Ok(out) => {
                if let Some(reason) = &out.fallback_reason {
                    p.log.warn("audio", &format!("no output device was used: {reason}"));
                }
                *audio = Some((crate::Shared(out), channels));
                status::OK
            }
            Err(e) => {
                p.log.warn("audio", &format!("the stream was refused: {e:?}"));
                status::BAD_ARGUMENT
            }
        }
    }

    fn orion_audio_submit(p, samples: *const f32, frames: u32) -> i64 {
        let audio = lock(&p.audio);
        let Some((out, channels)) = audio.as_ref() else { return i64::from(status::BAD_HANDLE) };
        if samples.align_offset(align_of::<f32>()) != 0 {
            return i64::from(status::BAD_POINTER);
        }
        let count = frames as usize * *channels as usize;
        // SAFETY: the byte range is checked readable and the pointer aligned.
        let Some(raw) = (unsafe { guest_slice(samples.cast::<u8>(), count * 4) }) else { return i64::from(status::BAD_POINTER) };
        // SAFETY: `count` whole floats fit in the checked range.
        let samples = unsafe { std::slice::from_raw_parts(raw.as_ptr().cast::<f32>(), count) };
        out.0.submit(samples) as i64
    }

    fn orion_audio_stats(p, out: *mut AudioStats) -> i32 {
        match lock(&p.audio).as_ref() {
            Some((audio, _)) => put(out, audio.0.stats()),
            None => status::BAD_HANDLE,
        }
    }

    fn orion_gfx_open(p, width: u32, height: u32, flags: u32) -> i32 {
        let mut gfx = lock(&p.gfx);
        if gfx.is_some() {
            return status::BAD_ARGUMENT;
        }
        let config = &p.options.config;
        let options = GfxOptions {
            width: if width == 0 { config.width } else { width },
            height: if height == 0 { config.height } else { height },
            headless: p.options.headless || flags & open_flags::HEADLESS != 0,
            vsync: config.vsync || flags & open_flags::VSYNC != 0,
            adapter: config.adapter.clone(),
            card_budget_bytes: config.card_budget_mb << 20,
            removal_diagnostics: config.removal_diagnostics,
            title: p.options.title.clone(),
        };
        let cache = DiskCache::new(p.options.cache_dir.as_ref().map(|d| d.join(&config.cache_scope)).as_deref());
        let (vsync, headless) = (options.vsync, options.headless);
        match Gfx::open(options, cache) {
            Ok(device) => {
                let stats = device.stats();
                p.log.info("gfx", &format!(
                    "{} opened {}x{} {}{}; card budget {} MiB",
                    stats.adapter, stats.width, stats.height,
                    if headless { "off screen" } else { "in a window" },
                    if vsync { ", paced by the display" } else { "" },
                    stats.card_budget_bytes >> 20,
                ));
                p.vsync.store(vsync, Relaxed);
                *gfx = Some(device);
                status::OK
            }
            Err(e) => gfx_failed(p, "the device could not be opened", &e),
        }
    }

    fn orion_gfx_pipeline(p, vertex: *const u8, vertex_len: u64, pixel: *const u8, pixel_len: u64) -> i32 {
        let (vertex, pixel) = match (text(vertex, vertex_len, MAX_SHADER_BYTES), text(pixel, pixel_len, MAX_SHADER_BYTES)) {
            (Ok(vertex), Ok(pixel)) => (vertex, pixel),
            (Err(code), _) | (_, Err(code)) => return code,
        };
        match lock(&p.gfx).as_mut() {
            Some(gfx) => gfx.create_pipeline(vertex, pixel).map_or_else(|e| gfx_failed(p, "pipeline", &e), |id| id as i32),
            None => status::BAD_HANDLE,
        }
    }

    fn orion_gfx_pipeline_ex(p, vertex: *const u8, vertex_len: u64, pixel: *const u8, pixel_len: u64, flags: u32) -> i32 {
        let (vertex, pixel) = match (text(vertex, vertex_len, MAX_SHADER_BYTES), text(pixel, pixel_len, MAX_SHADER_BYTES)) {
            (Ok(vertex), Ok(pixel)) => (vertex, pixel),
            (Err(code), _) | (_, Err(code)) => return code,
        };
        match lock(&p.gfx).as_mut() {
            Some(gfx) => gfx.create_pipeline_with(vertex, pixel, flags).map_or_else(|e| gfx_failed(p, "pipeline", &e), |id| id as i32),
            None => status::BAD_HANDLE,
        }
    }

    fn orion_gfx_index_buffer(p, data: *const u8, len: u64) -> i32 {
        let data = match bytes(data, len) {
            Ok(data) => data,
            Err(code) => return code,
        };
        match lock(&p.gfx).as_mut() {
            Some(gfx) => gfx.create_index_buffer(data).map_or_else(|e| gfx_failed(p, "index buffer", &e), |id| id as i32),
            None => status::BAD_HANDLE,
        }
    }

    fn orion_gfx_vertex_buffer(p, data: *const u8, len: u64) -> i32 {
        let data = match bytes(data, len) {
            Ok(data) => data,
            Err(code) => return code,
        };
        match lock(&p.gfx).as_mut() {
            Some(gfx) => gfx.create_vertex_buffer(data).map_or_else(|e| gfx_failed(p, "vertex buffer", &e), |id| id as i32),
            None => status::BAD_HANDLE,
        }
    }

    fn orion_gfx_texture(p, width: u32, height: u32, rgba: *const u8, len: u64) -> i32 {
        let rgba = match bytes(rgba, len) {
            Ok(rgba) => rgba,
            Err(code) => return code,
        };
        match lock(&p.gfx).as_mut() {
            Some(gfx) => gfx.create_texture(width, height, rgba).map_or_else(|e| gfx_failed(p, "texture", &e), |id| id as i32),
            None => status::BAD_HANDLE,
        }
    }

    fn orion_gfx_submit(p, commands: *const u8, len: u64) -> i32 {
        let commands = match bytes(commands, len) {
            Ok(commands) => commands,
            Err(code) => return code,
        };
        match lock(&p.gfx).as_mut() {
            Some(gfx) => gfx.submit(commands).map_or_else(|e| gfx_failed(p, "command buffer", &e), |()| status::OK),
            None => status::BAD_HANDLE,
        }
    }

    fn orion_gfx_present(p, out: *mut FrameStats) -> i32 {
        let mut gfx = lock(&p.gfx);
        let Some(gfx) = gfx.as_mut() else { return status::BAD_HANDLE };
        match gfx.present() {
            Ok(stats) => {
                p.frame.store(stats.frame, Relaxed);
                p.last_frame_ns.store(stats.last_frame_ns, Relaxed);
                p.card_committed.store(stats.card_committed_bytes, Relaxed);
                if out.is_null() { status::OK } else { put(out, stats) }
            }
            Err(e) => gfx_failed(p, "present", &e),
        }
    }

    fn orion_net_listen(p, port: u32) -> u32 {
        let Ok(port) = u16::try_from(port) else { return 0 };
        // Listening is always on the loopback address: a guest is never
        // reachable from another machine.
        match TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)) {
            Ok(listener) => {
                p.net_opened.fetch_add(1, Relaxed);
                insert(p, Object::Listener(Arc::new(listener)))
            }
            Err(_) => 0,
        }
    }

    fn orion_net_port(p, handle: u32) -> i32 {
        match lock(&p.handles).get(handle) {
            Some(Object::Listener(listener)) => listener.local_addr().map_or(status::IO, |a| i32::from(a.port())),
            _ => status::BAD_HANDLE,
        }
    }

    fn orion_net_accept(p, handle: u32, timeout_ms: u32) -> u32 {
        let listener = match lock(&p.handles).get(handle) {
            Some(Object::Listener(listener)) => listener.clone(),
            _ => return 0,
        };
        if listener.set_nonblocking(true).is_err() {
            return 0;
        }
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_nodelay(true);
                    return insert(p, Object::Stream(Arc::new(stream)));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(1)),
                Err(_) => return 0,
            }
        }
    }

    fn orion_net_connect(p, address: *const u8, len: u64, port: u32) -> u32 {
        let Ok(address) = text(address, len, 64) else { return 0 };
        let (Ok(ip), Ok(port)) = (address.parse::<IpAddr>(), u16::try_from(port)) else { return 0 };
        if !ip.is_loopback() && !p.options.allow_network {
            p.net_denied.fetch_add(1, Relaxed);
            p.log.warn("net", &format!("a connection to {ip} was refused: only this machine is allowed"));
            return 0;
        }
        match TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_secs(2)) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                p.net_opened.fetch_add(1, Relaxed);
                insert(p, Object::Stream(Arc::new(stream)))
            }
            Err(_) => 0,
        }
    }

    fn orion_net_send(p, handle: u32, buffer: *const u8, len: u64) -> i64 {
        let stream = match lock(&p.handles).get(handle) {
            Some(Object::Stream(stream)) => stream.clone(),
            _ => return i64::from(status::BAD_HANDLE),
        };
        let buffer = match bytes(buffer, len) {
            Ok(buffer) => buffer,
            Err(code) => return i64::from(code),
        };
        match (&*stream).write_all(buffer) {
            Ok(()) => {
                p.net_bytes.fetch_add(buffer.len() as u64, Relaxed);
                buffer.len() as i64
            }
            Err(e) => i64::from(io_status(&e)),
        }
    }

    fn orion_net_recv(p, handle: u32, buffer: *mut u8, len: u64, timeout_ms: u32) -> i64 {
        let stream = match lock(&p.handles).get(handle) {
            Some(Object::Stream(stream)) => stream.clone(),
            _ => return i64::from(status::BAD_HANDLE),
        };
        let buffer = match bytes_mut(buffer, len) {
            Ok(buffer) => buffer,
            Err(code) => return i64::from(code),
        };
        if buffer.is_empty() {
            return 0;
        }
        let _ = stream.set_read_timeout(Some(Duration::from_millis(u64::from(timeout_ms.max(1)))));
        match (&*stream).read(buffer) {
            Ok(0) => i64::from(status::END),
            Ok(read) => {
                p.net_bytes.fetch_add(read as u64, Relaxed);
                read as i64
            }
            Err(e) => i64::from(io_status(&e)),
        }
    }
}
