//! What a stack overflow's report says past its first line.
//!
//! The thread that overflowed has a page or two left, too little to describe
//! anything, and an unwind from the top of a runaway recursion only repeats
//! the recursion. What names the cause is at the other end of the stack: who
//! started the thread and which modules (a mod's hook, say) it went through
//! before it began to turn. So a thread of its own reads the stack from its
//! base, while the one that overflowed waits, for a bounded time.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{
    CreateThread, GetCurrentThreadId, WaitForSingleObject,
};

use super::{
    SEH_LOG, SehStderr, Text, diagnostic_bytes, diagnostic_read, instruction_bytes, module_of,
    report_line, report_to_sinks,
};

/// How long the faulting thread waits. The reader takes milliseconds; it can
/// hang only on a lock the faulting thread holds.
const WAIT_MS: u32 = 2000;
/// Words read from the base of the stack.
const WORDS: usize = 1024;
/// Calls named, from the oldest.
const CALLS: usize = 24;

/// Plain values only: a reader that outlives the wait must not hold a pointer
/// into a stack that goes on.
#[derive(Clone, Copy)]
struct Fault {
    at: usize,
    thread: u32,
    /// rax rbx rcx rdx rsi rdi rsp rbp r8 to r15.
    registers: [u64; 16],
    low: usize,
    high: usize,
    to_file: bool,
}

static BUSY: AtomicBool = AtomicBool::new(false);
static FAULT: std::sync::RwLock<Option<Fault>> = std::sync::RwLock::new(None);

/// Has the overflow of the calling thread described. A second one at the same
/// time keeps its first line only.
pub(super) fn describe(at: usize, context: &super::CONTEXT, to_file: bool) {
    if BUSY.swap(true, Ordering::Acquire) {
        return;
    }
    let (mut low, mut high) = (0, 0);
    // SAFETY: writes the current thread's stack bounds; reads its id.
    let thread = unsafe {
        super::GetCurrentThreadStackLimits(&mut low, &mut high);
        GetCurrentThreadId()
    };
    let c = context;
    let fault = Fault {
        at,
        thread,
        registers: [
            c.Rax, c.Rbx, c.Rcx, c.Rdx, c.Rsi, c.Rdi, c.Rsp, c.Rbp, c.R8, c.R9, c.R10, c.R11,
            c.R12, c.R13, c.R14, c.R15,
        ],
        low,
        high,
        to_file,
    };
    match FAULT.try_write() {
        Ok(mut slot) => *slot = Some(fault),
        Err(_) => {
            BUSY.store(false, Ordering::Release);
            return;
        }
    }
    // SAFETY: a plain thread with the default stack; it takes no argument.
    let reader = unsafe {
        CreateThread(
            std::ptr::null(),
            0,
            Some(read),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
        )
    };
    if reader.is_null() {
        BUSY.store(false, Ordering::Release);
        return;
    }
    // SAFETY: the handle just made. A reader still running keeps BUSY.
    unsafe {
        WaitForSingleObject(reader, WAIT_MS);
        CloseHandle(reader);
    }
}

unsafe extern "system" fn read(_: *mut core::ffi::c_void) -> u32 {
    let fault = FAULT.try_read().ok().and_then(|slot| *slot);
    if let Some(fault) = fault {
        let mut file = SEH_LOG.get().filter(|_| fault.to_file);
        let file = file.as_mut().map(|f| f as &mut dyn std::io::Write);
        report_to_sinks(file, &mut SehStderr, |out| {
            write(&fault, &mut |l| report_line(out, l))
        });
    }
    BUSY.store(false, Ordering::Release);
    0
}

fn write(fault: &Fault, line: &mut dyn FnMut(&str)) {
    let r = &fault.registers;
    let mut text = Text::<512>::new();
    let _ = write!(
        text,
        "  thread {}, stack {:#x} to {:#x} ({} KB)",
        fault.thread,
        fault.low,
        fault.high,
        fault.high.saturating_sub(fault.low) / 1024
    );
    line(text.as_str());
    for (names, values) in [
        (
            ["rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rsp", "rbp"],
            &r[..8],
        ),
        (
            ["r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15"],
            &r[8..],
        ),
    ] {
        let mut text = Text::<512>::new();
        let _ = text.write_str(" ");
        for (name, value) in names.iter().zip(values) {
            let _ = write!(text, " {name} {value:#x}");
        }
        line(text.as_str());
    }
    let mut text = Text::<1024>::new();
    let _ = match module_of(fault.at) {
        Some(module) => write!(text, "  code {} in {module}", instruction_bytes(fault.at)),
        None => write!(
            text,
            "  code {} in no module: made at run time, as a hook's is",
            instruction_bytes(fault.at)
        ),
    };
    line(text.as_str());

    line("  calls from the start of the thread, the oldest first:");
    let mut named = 0;
    let mut last = 0;
    for index in 1..=WORDS {
        let Some(at) = fault
            .high
            .checked_sub(index * 8)
            .filter(|&at| at >= fault.low.max(r[6] as usize))
        else {
            break;
        };
        let Some(word) = diagnostic_bytes::<8>(at).map(u64::from_le_bytes) else {
            break;
        };
        let word = word as usize;
        if word == last || !follows_a_call(word) {
            continue;
        }
        last = word;
        let mut text = Text::<1024>::new();
        let _ = match module_of(word) {
            Some(module) => write!(text, "    {module}"),
            None => write!(text, "    {word:#x} in no module"),
        };
        line(text.as_str());
        named += 1;
        if named == CALLS {
            break;
        }
    }
    if named == 0 {
        line("    none readable");
    }
}

/// Whether the bytes before `address` are a call: data on the stack that only
/// looks like code is left out. Stale return addresses can remain.
fn follows_a_call(address: usize) -> bool {
    let mut before = [0; 7];
    // A hook's first call can lie at the very start of its memory, with nothing readable ahead of it.
    let own_page = (address & 0xfff).min(before.len());
    let readable = address > before.len() && diagnostic_read(address - before.len(), &mut before)
        || own_page != 0 && diagnostic_read(address - own_page, &mut before[7 - own_page..]);
    readable && ends_in_call(&before)
}

fn ends_in_call(b: &[u8; 7]) -> bool {
    // `ff /2` with a register, or memory with no, 8-bit or 32-bit displacement (rip-relative too).
    let indirect = |at: usize, len: usize| {
        let (mode, reg, rm) = (b[at + 1] >> 6, (b[at + 1] >> 3) & 7, b[at + 1] & 7);
        let sib = usize::from(mode != 3 && rm == 4);
        let displacement = match mode {
            0 if rm == 5 => 4,
            0 | 3 => 0,
            1 => 1,
            _ => 4,
        };
        b[at] == 0xff && reg == 2 && 2 + sib + displacement == len
    };
    b[2] == 0xe8
        || [2, 3, 4, 6, 7]
            .into_iter()
            .any(|len| indirect(7 - len, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_return_address_is_told_from_data() {
        for call in [
            [0, 0, 0xe8, 1, 2, 3, 4],
            [0, 0, 0, 0, 0, 0xff, 0xd0],       // call rax
            [0, 0, 0, 0, 0xff, 0x50, 0x18],    // call [rax+0x18]
            [0, 0, 0, 0xff, 0x54, 0x24, 0x20], // call [rsp+0x20]
            [0, 0xff, 0x15, 1, 2, 3, 4],       // call [rip+...]
            [0xff, 0x94, 0x24, 1, 2, 3, 4],    // call [rsp+...]
        ] {
            assert!(ends_in_call(&call), "{call:x?}");
        }
        for other in [
            [0; 7],
            [0xcc; 7],
            [0, 0, 0, 0, 0, 0xff, 0xe0],
            [0, 0, 0, 0, 0xe8, 1, 2],
        ] {
            assert!(!ends_in_call(&other), "{other:x?}");
        }
    }

    /// The failure seen with two hooked controller readers: code in no module
    /// that calls itself, on a thread with nothing else to say who it was.
    #[test]
    fn a_hook_that_calls_itself_is_traced_to_the_thread_that_entered_it() {
        const CHILD: &str = "LARP_TEST_STACK_OVERFLOW_LOG";
        if let Some(log) = std::env::var_os(CHILD) {
            super::super::log_crashes_to(log.into());
            super::super::report_crashes();
            super::super::report_unhandled_crashes();
            use windows_sys::Win32::System::Memory::{
                MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc,
            };
            // SAFETY: a fresh page, given `call self`, entered as a function without arguments.
            let hook: extern "system" fn() = unsafe {
                let page = VirtualAlloc(
                    std::ptr::null(),
                    0x1000,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_EXECUTE_READWRITE,
                );
                assert!(!page.is_null());
                std::ptr::copy_nonoverlapping(
                    [0xe8_u8, 0xfb, 0xff, 0xff, 0xff].as_ptr(),
                    page.cast(),
                    5,
                );
                std::mem::transmute(page)
            };
            let _ = std::thread::spawn(move || hook()).join();
            unreachable!("the overflow ends the process");
        }
        let exe = std::env::current_exe().unwrap();
        let log = exe.with_file_name(format!("stack-overflow-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&log);
        let output = std::process::Command::new(&exe)
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, &log)
            .output()
            .unwrap();
        let file = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(
            output.status.code(),
            Some(0xC000_00FD_u32 as i32),
            "{stderr}"
        );
        let binary = exe
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();
        for report in [&stderr, &file] {
            let lower = report.to_ascii_lowercase();
            let first = lower
                .find("exception 0xc00000fd at ")
                .unwrap_or_else(|| panic!("no report:\n{report}"));
            let rest = &lower[first..];
            assert!(rest.contains("\n  rax 0x"), "{report}");
            assert!(rest.contains("\n  code e8 fb ff ff ff"), "{report}");
            assert!(rest.contains("in no module: made at run time"), "{report}");
            let calls = rest
                .find("the oldest first:")
                .unwrap_or_else(|| panic!("no calls:\n{report}"));
            let ours = rest[calls..]
                .find(&format!("    {binary}+0x"))
                .expect("the thread's own code is named");
            let hook = rest[calls..]
                .find(" in no module")
                .expect("the hook is reached");
            assert!(ours < hook, "{report}");
        }
    }
}
