//! What an Orion guest program links against: the service imports, thin
//! wrappers over them, and the few routines a freestanding program must
//! bring itself.
#![no_std]
#![no_builtins]

use core::ffi::{c_char, c_void};
use core::fmt::{self, Write};

pub use orion_abi as abi;
pub use orion_abi::{AudioStats, FrameStats, MemStats, PadState, file_mode, gfx, log_level, pad, status};

/// The services, exactly as the runtime exports them.
pub mod sys {
    use orion_abi::{AudioStats, FrameStats, MemStats, PadState};

    #[link(name = "orion_abi", kind = "raw-dylib")]
    unsafe extern "C" {
        pub fn orion_abi_version() -> u32;
        pub fn orion_log(level: u32, message: *const u8, len: u64) -> i32;
        pub fn orion_abort(code: i32) -> i32;
        pub fn orion_mem_alloc(size: u64) -> *mut u8;
        pub fn orion_mem_free(block: *mut u8) -> i32;
        pub fn orion_mem_stats(out: *mut MemStats) -> i32;
        pub fn orion_time_ns() -> u64;
        pub fn orion_sleep_ns(duration: u64) -> i32;
        pub fn orion_thread_spawn(entry: u64, argument: u64) -> u32;
        pub fn orion_thread_join(handle: u32, timeout_ms: u32, exit_code: *mut i32) -> i32;
        pub fn orion_event_create(manual_reset: u32, signalled: u32) -> u32;
        pub fn orion_event_signal(handle: u32) -> i32;
        pub fn orion_event_reset(handle: u32) -> i32;
        pub fn orion_event_wait(handle: u32, timeout_ms: u32) -> i32;
        pub fn orion_mutex_create() -> u32;
        pub fn orion_mutex_lock(handle: u32, timeout_ms: u32) -> i32;
        pub fn orion_mutex_unlock(handle: u32) -> i32;
        pub fn orion_close(handle: u32) -> i32;
        pub fn orion_file_open(path: *const u8, len: u64, mode: u32) -> u32;
        pub fn orion_file_read(handle: u32, buffer: *mut u8, len: u64) -> i64;
        pub fn orion_file_write(handle: u32, buffer: *const u8, len: u64) -> i64;
        pub fn orion_file_size(handle: u32) -> i64;
        pub fn orion_file_seek(handle: u32, offset: u64) -> i64;
        pub fn orion_file_read_async(path: *const u8, len: u64) -> u32;
        pub fn orion_async_poll(handle: u32, size: *mut u64) -> i32;
        pub fn orion_async_take(handle: u32, buffer: *mut u8, len: u64) -> i64;
        pub fn orion_input_poll(slot: u32, out: *mut PadState) -> i32;
        pub fn orion_audio_open(rate: u32, channels: u32) -> i32;
        pub fn orion_audio_submit(samples: *const f32, frames: u32) -> i64;
        pub fn orion_audio_stats(out: *mut AudioStats) -> i32;
        pub fn orion_gfx_open(width: u32, height: u32, flags: u32) -> i32;
        pub fn orion_gfx_pipeline(vertex: *const u8, vertex_len: u64, pixel: *const u8, pixel_len: u64) -> i32;
        pub fn orion_gfx_vertex_buffer(data: *const u8, len: u64) -> i32;
        pub fn orion_gfx_pipeline_ex(vertex: *const u8, vertex_len: u64, pixel: *const u8, pixel_len: u64, flags: u32) -> i32;
        pub fn orion_gfx_index_buffer(data: *const u8, len: u64) -> i32;
        pub fn orion_gfx_texture(width: u32, height: u32, rgba: *const u8, len: u64) -> i32;
        pub fn orion_gfx_submit(commands: *const u8, len: u64) -> i32;
        pub fn orion_gfx_present(out: *mut FrameStats) -> i32;
        pub fn orion_net_listen(port: u32) -> u32;
        pub fn orion_net_port(handle: u32) -> i32;
        pub fn orion_net_accept(handle: u32, timeout_ms: u32) -> u32;
        pub fn orion_net_connect(address: *const u8, len: u64, port: u32) -> u32;
        pub fn orion_net_send(handle: u32, buffer: *const u8, len: u64) -> i64;
        pub fn orion_net_recv(handle: u32, buffer: *mut u8, len: u64, timeout_ms: u32) -> i64;
    }
}

// The wrappers below pass only pointers taken from live references, with
// their true lengths; the runtime checks them again on its side.

pub fn log(level: u32, message: &str) -> i32 {
    unsafe { sys::orion_log(level, message.as_ptr(), message.len() as u64) }
}

pub fn abort(code: i32) -> ! {
    unsafe { sys::orion_abort(code) };
    loop {
        core::hint::spin_loop();
    }
}

pub fn time_ns() -> u64 {
    unsafe { sys::orion_time_ns() }
}

pub fn sleep_ms(ms: u64) {
    unsafe { sys::orion_sleep_ns(ms * 1_000_000) };
}

/// A zeroed block from the runtime, or null when the budget refuses it.
pub fn alloc(size: usize) -> *mut u8 {
    unsafe { sys::orion_mem_alloc(size as u64) }
}

pub fn free(block: *mut u8) -> i32 {
    unsafe { sys::orion_mem_free(block) }
}

/// A zeroed slice that lives until [`free_slice`]. Only for types for which
/// all-zero bytes are a value.
pub fn alloc_slice<T: Copy>(count: usize) -> Option<&'static mut [T]> {
    let block = alloc(count.max(1) * size_of::<T>());
    // SAFETY: the block is page aligned, zeroed and at least this long.
    (!block.is_null()).then(|| unsafe { core::slice::from_raw_parts_mut(block.cast::<T>(), count) })
}

pub fn free_slice<T>(slice: &'static mut [T]) -> i32 {
    free(slice.as_mut_ptr().cast())
}

pub fn mem_stats() -> MemStats {
    let mut stats = MemStats::default();
    unsafe { sys::orion_mem_stats(&mut stats) };
    stats
}

pub fn spawn(entry: extern "C" fn(u64) -> i32, argument: u64) -> u32 {
    unsafe { sys::orion_thread_spawn(entry as usize as u64, argument) }
}

/// Waits for a thread; its exit code, or the status that stopped the wait.
pub fn join(handle: u32, timeout_ms: u32) -> Result<i32, i32> {
    let mut code = 0;
    match unsafe { sys::orion_thread_join(handle, timeout_ms, &mut code) } {
        status::OK => Ok(code),
        failed => Err(failed),
    }
}

pub fn close(handle: u32) -> i32 {
    unsafe { sys::orion_close(handle) }
}

pub fn file_open(path: &str, mode: u32) -> u32 {
    unsafe { sys::orion_file_open(path.as_ptr(), path.len() as u64, mode) }
}

pub fn file_read(handle: u32, buffer: &mut [u8]) -> i64 {
    unsafe { sys::orion_file_read(handle, buffer.as_mut_ptr(), buffer.len() as u64) }
}

pub fn file_write(handle: u32, data: &[u8]) -> i64 {
    unsafe { sys::orion_file_write(handle, data.as_ptr(), data.len() as u64) }
}

pub fn read_async(path: &str) -> u32 {
    unsafe { sys::orion_file_read_async(path.as_ptr(), path.len() as u64) }
}

/// The size of a finished background read, `TIMEOUT` while it is pending.
pub fn async_poll(handle: u32) -> Result<u64, i32> {
    let mut size = 0;
    match unsafe { sys::orion_async_poll(handle, &mut size) } {
        status::OK => Ok(size),
        other => Err(other),
    }
}

pub fn async_take(handle: u32, buffer: &mut [u8]) -> i64 {
    unsafe { sys::orion_async_take(handle, buffer.as_mut_ptr(), buffer.len() as u64) }
}

pub fn input(slot: u32) -> Option<PadState> {
    let mut state = PadState::default();
    (unsafe { sys::orion_input_poll(slot, &mut state) } == status::OK).then_some(state)
}

pub fn audio_submit(samples: &[f32], channels: usize) -> i64 {
    unsafe { sys::orion_audio_submit(samples.as_ptr(), (samples.len() / channels) as u32) }
}

pub fn audio_stats() -> Option<AudioStats> {
    let mut stats = AudioStats::default();
    (unsafe { sys::orion_audio_stats(&mut stats) } == status::OK).then_some(stats)
}

pub fn gfx_pipeline(vertex: &str, pixel: &str) -> i32 {
    unsafe { sys::orion_gfx_pipeline(vertex.as_ptr(), vertex.len() as u64, pixel.as_ptr(), pixel.len() as u64) }
}

pub fn gfx_pipeline_with(vertex: &str, pixel: &str, flags: u32) -> i32 {
    unsafe { sys::orion_gfx_pipeline_ex(vertex.as_ptr(), vertex.len() as u64, pixel.as_ptr(), pixel.len() as u64, flags) }
}

pub fn gfx_index_buffer(indices: &[u32]) -> i32 {
    unsafe { sys::orion_gfx_index_buffer(indices.as_ptr().cast(), size_of_val(indices) as u64) }
}

pub fn gfx_vertex_buffer(vertices: &[gfx::Vertex]) -> i32 {
    unsafe { sys::orion_gfx_vertex_buffer(vertices.as_ptr().cast(), size_of_val(vertices) as u64) }
}

pub fn gfx_texture(width: u32, height: u32, rgba: &[u8]) -> i32 {
    unsafe { sys::orion_gfx_texture(width, height, rgba.as_ptr(), rgba.len() as u64) }
}

pub fn gfx_submit(commands: &[u8]) -> i32 {
    unsafe { sys::orion_gfx_submit(commands.as_ptr(), commands.len() as u64) }
}

pub fn gfx_present() -> Result<FrameStats, i32> {
    let mut stats = FrameStats::default();
    match unsafe { sys::orion_gfx_present(&mut stats) } {
        status::OK => Ok(stats),
        failed => Err(failed),
    }
}

/// Builds a graphics command buffer in memory the caller provides.
pub struct Commands<'a> {
    buffer: &'a mut [u8],
    len: usize,
    overflowed: bool,
}

impl<'a> Commands<'a> {
    pub fn new(buffer: &'a mut [u8]) -> Self {
        Self { buffer, len: 0, overflowed: false }
    }

    fn word(&mut self, bytes: [u8; 4]) {
        match self.buffer.get_mut(self.len..self.len + 4) {
            Some(slot) => {
                slot.copy_from_slice(&bytes);
                self.len += 4;
            }
            None => self.overflowed = true,
        }
    }

    pub fn clear(&mut self, colour: [f32; 4]) {
        self.word(gfx::CLEAR.to_le_bytes());
        colour.iter().for_each(|c| self.word(c.to_le_bytes()));
    }

    pub fn pipeline(&mut self, id: u32) {
        self.word(gfx::PIPELINE.to_le_bytes());
        self.word(id.to_le_bytes());
    }

    pub fn vertices(&mut self, id: u32) {
        self.word(gfx::VERTICES.to_le_bytes());
        self.word(id.to_le_bytes());
    }

    pub fn texture(&mut self, id: u32) {
        self.word(gfx::TEXTURE.to_le_bytes());
        self.word(id.to_le_bytes());
    }

    pub fn constants(&mut self, values: &[f32; 16]) {
        self.word(gfx::CONSTANTS.to_le_bytes());
        values.iter().for_each(|v| self.word(v.to_le_bytes()));
    }

    pub fn draw(&mut self, vertices: u32, first: u32, instances: u32) {
        self.word(gfx::DRAW.to_le_bytes());
        [vertices, first, instances].iter().for_each(|v| self.word(v.to_le_bytes()));
    }

    pub fn indices(&mut self, id: u32) {
        self.word(gfx::INDICES.to_le_bytes());
        self.word(id.to_le_bytes());
    }

    pub fn draw_indexed(&mut self, indices: u32, first: u32, instances: u32, base_vertex: u32) {
        self.word(gfx::DRAW_INDEXED.to_le_bytes());
        [indices, first, instances, base_vertex].iter().for_each(|v| self.word(v.to_le_bytes()));
    }

    /// The commands written so far; `None` if they did not fit.
    pub fn bytes(&self) -> Option<&[u8]> {
        (!self.overflowed).then(|| &self.buffer[..self.len])
    }
}

/// Sine of an angle given in turns (1.0 is a full circle).
pub fn sin_turns(turns: f32) -> f32 {
    let t = turns - (turns as i64) as f32;
    let t = if t < 0.0 { t + 1.0 } else { t };
    // Fold into a quarter turn, then a polynomial good to about 1e-4.
    let (quarter, sign) = match t {
        t if t < 0.25 => (t, 1.0),
        t if t < 0.5 => (0.5 - t, 1.0),
        t if t < 0.75 => (t - 0.5, -1.0),
        t => (1.0 - t, -1.0),
    };
    let x = quarter * core::f32::consts::TAU;
    let x2 = x * x;
    sign * x * (1.0 - x2 / 6.0 * (1.0 - x2 / 20.0 * (1.0 - x2 / 42.0)))
}

/// A fixed line of text to format into, for logging without a heap.
pub struct Text<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Default for Text<N> {
    fn default() -> Self {
        Self { bytes: [0; N], len: 0 }
    }
}

impl<const N: usize> Text<N> {
    pub fn as_str(&self) -> &str {
        // Only whole `str`s are appended, and never split inside a character.
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for Text<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut take = s.len().min(N - self.len);
        while !s.is_char_boundary(take) {
            take -= 1;
        }
        self.bytes[self.len..self.len + take].copy_from_slice(&s.as_bytes()[..take]);
        self.len += take;
        Ok(())
    }
}

#[macro_export]
macro_rules! say {
    ($($arg:tt)*) => {{
        let mut line = $crate::Text::<240>::default();
        let _ = core::fmt::Write::write_fmt(&mut line, format_args!($($arg)*));
        $crate::log($crate::log_level::INFO, line.as_str());
    }};
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let mut line = Text::<240>::default();
    let _ = write!(line, "guest panic: {}", info.message());
    if let Some(at) = info.location() {
        let _ = write!(line, " at {}:{}", at.file(), at.line());
    }
    log(log_level::ERROR, line.as_str());
    abort(101)
}

// What the compiler expects every program to provide. Written as plain byte
// loops; `no_builtins` keeps them from being turned into calls to themselves.

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcpy(to: *mut c_void, from: *const c_void, n: usize) -> *mut c_void {
    let (dest, src) = (to.cast::<u8>(), from.cast::<u8>());
    let mut i = 0;
    while i < n {
        unsafe { *dest.add(i) = *src.add(i) };
        i += 1;
    }
    to
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memmove(to: *mut c_void, from: *const c_void, n: usize) -> *mut c_void {
    if (to as usize) <= (from as usize) {
        return unsafe { memcpy(to, from, n) };
    }
    let (dest, src) = (to.cast::<u8>(), from.cast::<u8>());
    let mut i = n;
    while i > 0 {
        i -= 1;
        unsafe { *dest.add(i) = *src.add(i) };
    }
    to
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memset(to: *mut c_void, value: i32, n: usize) -> *mut c_void {
    let dest = to.cast::<u8>();
    let mut i = 0;
    while i < n {
        unsafe { *dest.add(i) = value as u8 };
        i += 1;
    }
    to
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memcmp(left: *const c_void, right: *const c_void, n: usize) -> i32 {
    let (a, b) = (left.cast::<u8>(), right.cast::<u8>());
    let mut i = 0;
    while i < n {
        let (x, y) = unsafe { (*a.add(i), *b.add(i)) };
        if x != y {
            return x as i32 - y as i32;
        }
        i += 1;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn strlen(text: *const c_char) -> usize {
    let mut n = 0;
    while unsafe { *text.add(n) } != 0 {
        n += 1;
    }
    n
}

/// The linker asks for this whenever a program uses floating point.
#[unsafe(no_mangle)]
pub static _fltused: i32 = 0;

/// The core library's unwinding tables name this routine. Guests abort on
/// panic and never unwind, so it is never reached.
#[unsafe(no_mangle)]
pub extern "C" fn __CxxFrameHandler3() -> i32 {
    abort(102)
}

// The stack probe the compiler calls before a function takes more than a
// page of stack: touch every page on the way down so the guard page is hit
// in order. Size in rax; every register is preserved.
core::arch::global_asm!(
    ".globl __chkstk",
    "__chkstk:",
    "push rcx",
    "push rax",
    "lea rcx, [rsp + 24]",
    "cmp rax, 0x1000",
    "jb 3f",
    "2:",
    "sub rcx, 0x1000",
    "test qword ptr [rcx], rcx",
    "sub rax, 0x1000",
    "cmp rax, 0x1000",
    "ja 2b",
    "3:",
    "sub rcx, rax",
    "test qword ptr [rcx], rcx",
    "pop rax",
    "pop rcx",
    "ret",
);
