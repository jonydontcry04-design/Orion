//! The title's waits for its own threads, timed while long frames are
//! traced in detail (`LARP_LOG_HITCH_DETAIL=1` with `LARP_HITCH_MS`).
//!
//! The title's threads wait for one another with the system's calls:
//! events and semaphores, condition variables, watched words, locks. The
//! layer does not implement those; they are the host's. With the trace on,
//! the title's imports of them are bound here instead: each call is passed
//! on unchanged, and around it the time is taken with the place in the
//! title that called (`larp_gpu::title_waited`). The calls that end a wait
//! are bound too, so the wait can name the thread that woke it and how
//! long the waiter then took to run (`larp_gpu::title_signalled`).
//!
//! With the trace off nothing here is exported, and the title's imports
//! are the host's own functions as before.
#![allow(non_snake_case)]

use std::cell::Cell;
use std::ffi::c_void;
use std::time::Instant;

use crate::{HleExport, hle_export, runtime};

mod host {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn WaitForSingleObjectEx(handle: *mut c_void, ms: u32, alertable: i32) -> u32;
        pub fn WaitForMultipleObjectsEx(count: u32, handles: *const *mut c_void, all: i32, ms: u32, alertable: i32) -> u32;
        pub fn SleepConditionVariableCS(variable: *mut c_void, section: *mut c_void, ms: u32) -> i32;
        pub fn SleepConditionVariableSRW(variable: *mut c_void, lock: *mut c_void, ms: u32, flags: u32) -> i32;
        pub fn EnterCriticalSection(section: *mut c_void);
        pub fn TryEnterCriticalSection(section: *mut c_void) -> i32;
        pub fn LeaveCriticalSection(section: *mut c_void);
        pub fn AcquireSRWLockExclusive(lock: *mut c_void);
        pub fn AcquireSRWLockShared(lock: *mut c_void);
        pub fn TryAcquireSRWLockExclusive(lock: *mut c_void) -> u8;
        pub fn TryAcquireSRWLockShared(lock: *mut c_void) -> u8;
        pub fn ReleaseSRWLockExclusive(lock: *mut c_void);
        pub fn ReleaseSRWLockShared(lock: *mut c_void);
        pub fn SetEvent(event: *mut c_void) -> i32;
        pub fn ReleaseSemaphore(semaphore: *mut c_void, count: i32, previous: *mut i32) -> i32;
        pub fn WakeConditionVariable(variable: *mut c_void);
        pub fn WakeAllConditionVariable(variable: *mut c_void);
        pub fn GetLastError() -> u32;
        pub fn SetLastError(error: u32);
    }

    // The watched-word calls are exported by the synchronization API set.
    #[link(name = "synchronization")]
    unsafe extern "system" {
        pub fn WaitOnAddress(address: *const c_void, compare: *const c_void, size: usize, ms: u32) -> i32;
        pub fn WakeByAddressSingle(address: *const c_void);
        pub fn WakeByAddressAll(address: *const c_void);
    }
}

/// The kinds, as `larp_gpu::title_waited` numbers them.
const SINGLE: usize = 0;
const MULTIPLE: usize = 1;
const CONDITION: usize = 2;
const ADDRESS: usize = 3;
const SECTION: usize = 4;
const SRW: usize = 5;
pub(super) const SLEEP: usize = 6;

thread_local! {
    /// The return address of the wait this thread is entering.
    static CALLER: Cell<usize> = const { Cell::new(0) };
}

extern "system" fn note_caller(at: usize) {
    CALLER.set(at);
}

/// The place in the title's image the wait was called from; 0: not in it.
fn place() -> usize {
    runtime::main_image().and_then(|base| CALLER.get().checked_sub(base)).unwrap_or(0)
}

/// Makes `wait`, and reports its time for the object `of` names from its
/// result. The thread's last error is the wait's own afterwards.
fn timed<R>(kind: usize, wait: impl FnOnce() -> R, of: impl FnOnce(&R) -> usize) -> R {
    let place = place();
    let began = Instant::now();
    let result = wait();
    // SAFETY: plain calls on this thread's own value.
    let error = unsafe { host::GetLastError() };
    larp_gpu::title_waited(kind, place, of(&result), began);
    // SAFETY: as above.
    unsafe { host::SetLastError(error) };
    result
}

/// The title's entry of a wait: notes the return address, which is on the
/// stack only here, then goes on to the wait with its arguments and stack
/// as the title left them.
macro_rules! entry {
    ($name:ident => $inner:ident) => {
        #[unsafe(naked)]
        extern "system" fn $name() {
            core::arch::naked_asm!(
                "sub rsp, 0x48",
                "mov [rsp + 0x20], rcx",
                "mov [rsp + 0x28], rdx",
                "mov [rsp + 0x30], r8",
                "mov [rsp + 0x38], r9",
                "mov rcx, [rsp + 0x48]",
                "call {note}",
                "mov rcx, [rsp + 0x20]",
                "mov rdx, [rsp + 0x28]",
                "mov r8, [rsp + 0x30]",
                "mov r9, [rsp + 0x38]",
                "add rsp, 0x48",
                "jmp {inner}",
                note = sym note_caller,
                inner = sym $inner,
            )
        }
    };
}

entry!(WaitForSingleObject => wait_single);
entry!(WaitForSingleObjectEx => wait_single_ex);
entry!(WaitForMultipleObjects => wait_multiple);
entry!(WaitForMultipleObjectsEx => wait_multiple_ex);
entry!(SleepConditionVariableCS => sleep_condition_cs);
entry!(SleepConditionVariableSRW => sleep_condition_srw);
entry!(WaitOnAddress => wait_on_address);
entry!(EnterCriticalSection => enter_section);
entry!(AcquireSRWLockExclusive => acquire_exclusive);
entry!(AcquireSRWLockShared => acquire_shared);

extern "system" fn wait_single(handle: *mut c_void, ms: u32) -> u32 {
    wait_single_ex(handle, ms, 0)
}

extern "system" fn wait_single_ex(handle: *mut c_void, ms: u32, alertable: i32) -> u32 {
    // SAFETY: the title's own call, passed on as it is.
    timed(SINGLE, || unsafe { host::WaitForSingleObjectEx(handle, ms, alertable) }, |_| handle as usize)
}

extern "system" fn wait_multiple(count: u32, handles: *const *mut c_void, all: i32, ms: u32) -> u32 {
    wait_multiple_ex(count, handles, all, ms, 0)
}

/// The handle whose signal ended a wait for any of `count`: the result is
/// its index. A wait for all of them, a timeout or a failure names none.
fn ended_by(result: u32, count: u32, all: i32, handles: *const *mut c_void) -> usize {
    if all != 0 || result >= count || handles.is_null() {
        return 0;
    }
    // SAFETY: the title passed `count` handles, and the index is below it.
    unsafe { *handles.add(result as usize) as usize }
}

extern "system" fn wait_multiple_ex(count: u32, handles: *const *mut c_void, all: i32, ms: u32, alertable: i32) -> u32 {
    // SAFETY: the title's own call, passed on as it is.
    timed(MULTIPLE, || unsafe { host::WaitForMultipleObjectsEx(count, handles, all, ms, alertable) }, |&result| {
        ended_by(result, count, all, handles)
    })
}

extern "system" fn sleep_condition_cs(variable: *mut c_void, section: *mut c_void, ms: u32) -> i32 {
    // SAFETY: the title's own call, passed on as it is.
    timed(CONDITION, || unsafe { host::SleepConditionVariableCS(variable, section, ms) }, |_| variable as usize)
}

extern "system" fn sleep_condition_srw(variable: *mut c_void, lock: *mut c_void, ms: u32, flags: u32) -> i32 {
    // SAFETY: the title's own call, passed on as it is.
    timed(CONDITION, || unsafe { host::SleepConditionVariableSRW(variable, lock, ms, flags) }, |_| variable as usize)
}

extern "system" fn wait_on_address(address: *const c_void, compare: *const c_void, size: usize, ms: u32) -> i32 {
    // SAFETY: the title's own call, passed on as it is.
    timed(ADDRESS, || unsafe { host::WaitOnAddress(address, compare, size, ms) }, |_| address as usize)
}

// A lock that is free is taken without a wait and is not timed: only the
// calls that find it held are, which is the time the title lost to it.

extern "system" fn enter_section(section: *mut c_void) {
    // SAFETY: the title's own lock; a successful try is the entry it asked for.
    if unsafe { host::TryEnterCriticalSection(section) } != 0 {
        return;
    }
    // SAFETY: as above.
    timed(SECTION, || unsafe { host::EnterCriticalSection(section) }, |_| section as usize)
}

extern "system" fn acquire_exclusive(lock: *mut c_void) {
    // SAFETY: the title's own lock; a successful try is the hold it asked for.
    if unsafe { host::TryAcquireSRWLockExclusive(lock) } != 0 {
        return;
    }
    // SAFETY: as above.
    timed(SRW, || unsafe { host::AcquireSRWLockExclusive(lock) }, |_| lock as usize)
}

extern "system" fn acquire_shared(lock: *mut c_void) {
    // SAFETY: the title's own lock; a successful try is the hold it asked for.
    if unsafe { host::TryAcquireSRWLockShared(lock) } != 0 {
        return;
    }
    // SAFETY: as above.
    timed(SRW, || unsafe { host::AcquireSRWLockShared(lock) }, |_| lock as usize)
}

// The calls that end a wait: noted before they are made, so that the
// waiter never runs ahead of the note.

extern "system" fn SetEvent(event: *mut c_void) -> i32 {
    larp_gpu::title_signalled(event as usize);
    // SAFETY: the title's own call, passed on as it is.
    unsafe { host::SetEvent(event) }
}

extern "system" fn ReleaseSemaphore(semaphore: *mut c_void, count: i32, previous: *mut i32) -> i32 {
    larp_gpu::title_signalled(semaphore as usize);
    // SAFETY: the title's own call, passed on as it is.
    unsafe { host::ReleaseSemaphore(semaphore, count, previous) }
}

extern "system" fn WakeConditionVariable(variable: *mut c_void) {
    larp_gpu::title_signalled(variable as usize);
    // SAFETY: the title's own call, passed on as it is.
    unsafe { host::WakeConditionVariable(variable) }
}

extern "system" fn WakeAllConditionVariable(variable: *mut c_void) {
    larp_gpu::title_signalled(variable as usize);
    // SAFETY: the title's own call, passed on as it is.
    unsafe { host::WakeAllConditionVariable(variable) }
}

extern "system" fn WakeByAddressSingle(address: *const c_void) {
    larp_gpu::title_signalled(address as usize);
    // SAFETY: the title's own call, passed on as it is.
    unsafe { host::WakeByAddressSingle(address) }
}

extern "system" fn WakeByAddressAll(address: *const c_void) {
    larp_gpu::title_signalled(address as usize);
    // SAFETY: the title's own call, passed on as it is.
    unsafe { host::WakeByAddressAll(address) }
}

extern "system" fn LeaveCriticalSection(section: *mut c_void) {
    larp_gpu::title_signalled(section as usize);
    // SAFETY: the title's own call, passed on as it is.
    unsafe { host::LeaveCriticalSection(section) }
}

extern "system" fn ReleaseSRWLockExclusive(lock: *mut c_void) {
    larp_gpu::title_signalled(lock as usize);
    // SAFETY: the title's own call, passed on as it is.
    unsafe { host::ReleaseSRWLockExclusive(lock) }
}

extern "system" fn ReleaseSRWLockShared(lock: *mut c_void) {
    larp_gpu::title_signalled(lock as usize);
    // SAFETY: the title's own call, passed on as it is.
    unsafe { host::ReleaseSRWLockShared(lock) }
}

/// The title's waits and signals, to bind in place of the host's.
pub(super) fn exports() -> Vec<HleExport> {
    vec![
        hle_export!(WaitForSingleObject),
        hle_export!(WaitForSingleObjectEx),
        hle_export!(WaitForMultipleObjects),
        hle_export!(WaitForMultipleObjectsEx),
        hle_export!(SleepConditionVariableCS),
        hle_export!(SleepConditionVariableSRW),
        hle_export!(WaitOnAddress),
        hle_export!(EnterCriticalSection),
        hle_export!(AcquireSRWLockExclusive),
        hle_export!(AcquireSRWLockShared),
        hle_export!(SetEvent),
        hle_export!(ReleaseSemaphore),
        hle_export!(WakeConditionVariable),
        hle_export!(WakeAllConditionVariable),
        hle_export!(WakeByAddressSingle),
        hle_export!(WakeByAddressAll),
        hle_export!(LeaveCriticalSection),
        hle_export!(ReleaseSRWLockExclusive),
        hle_export!(ReleaseSRWLockShared),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(attributes: *const c_void, manual: i32, initial: i32, name: *const u16) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    /// The entries as the title calls them: through the address it is bound to.
    fn bound<F: Copy>(name: &str) -> F {
        let export = exports().into_iter().find(|e| e.name == name).unwrap();
        assert_eq!(size_of::<F>(), size_of::<usize>());
        // SAFETY: the caller names the entry's own signature.
        unsafe { std::mem::transmute_copy(&export.address) }
    }

    #[test]
    fn a_wait_through_its_entry_returns_what_the_host_returns_and_keeps_the_last_error() {
        let single: extern "system" fn(*mut c_void, u32) -> u32 = bound("WaitForSingleObject");
        let multiple: extern "system" fn(u32, *const *mut c_void, i32, u32, i32) -> u32 = bound("WaitForMultipleObjectsEx");
        let set: extern "system" fn(*mut c_void) -> i32 = bound("SetEvent");
        // SAFETY: plain calls; the handles are closed below.
        let (first, second) = unsafe { (CreateEventW(null(), 0, 0, null()), CreateEventW(null(), 0, 0, null())) };
        assert!(!first.is_null() && !second.is_null());
        // Not signalled: the timeout, 258.
        assert_eq!(single(first, 0), 258);
        assert_eq!(set(second), 1);
        // The fifth argument is on the stack and reaches the host: the second handle ends the wait.
        assert_eq!(multiple(2, [first, second].as_ptr(), 0, 1000, 0), 1);
        // An invalid handle fails with the host's error, still there after the report.
        assert_eq!(single(null_mut(), 0), u32::MAX);
        // SAFETY: plain call.
        assert_eq!(unsafe { host::GetLastError() }, 6);
        // SAFETY: created above.
        unsafe { (CloseHandle(first), CloseHandle(second)) };
    }

    /// What the trace adds to one call, printed: `cargo test -p larp-hle
    /// --release --lib cost_of -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn cost_of_a_timed_wait_and_a_noted_signal() {
        let single: extern "system" fn(*mut c_void, u32) -> u32 = bound("WaitForSingleObject");
        let set: extern "system" fn(*mut c_void) -> i32 = bound("SetEvent");
        let leave: extern "system" fn(*mut c_void) = bound("ReleaseSRWLockExclusive");
        let enter: extern "system" fn(*mut c_void) = bound("AcquireSRWLockExclusive");
        // SAFETY: plain call; closed below.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        static LOCK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let lock = LOCK.as_ptr().cast::<c_void>();
        const N: u32 = 1_000_000;
        let per = |run: &dyn Fn()| {
            let began = Instant::now();
            for _ in 0..N {
                run();
            }
            began.elapsed().as_nanos() as f64 / f64::from(N)
        };
        // SAFETY: the same calls with and without the trace around them.
        let (wait_host, wait_traced) = (per(&|| unsafe { drop(host::WaitForSingleObjectEx(event, 0, 0)) }), per(&|| drop(single(event, 0))));
        let (set_host, set_traced) = (per(&|| unsafe { drop(host::SetEvent(event)) }), per(&|| drop(set(event))));
        let lock_host = per(&|| unsafe {
            host::AcquireSRWLockExclusive(lock);
            host::ReleaseSRWLockExclusive(lock);
        });
        let lock_traced = per(&|| {
            enter(lock);
            leave(lock);
        });
        println!("ns per call: wait {wait_host:.0} host, {wait_traced:.0} traced; signal {set_host:.0} host, {set_traced:.0} traced; free lock pair {lock_host:.0} host, {lock_traced:.0} traced");
        // SAFETY: created above.
        unsafe { CloseHandle(event) };
    }

    #[test]
    fn the_handle_that_ended_a_wait_for_any_is_named_and_no_other_result_names_one() {
        let handles = [0x10 as *mut c_void, 0x20 as *mut c_void];
        assert_eq!(ended_by(1, 2, 0, handles.as_ptr()), 0x20);
        // A wait for all, a timeout, an abandoned wait and a failure.
        assert_eq!(ended_by(0, 2, 1, handles.as_ptr()), 0);
        assert_eq!(ended_by(258, 2, 0, handles.as_ptr()), 0);
        assert_eq!(ended_by(0x80, 2, 0, handles.as_ptr()), 0);
        assert_eq!(ended_by(u32::MAX, 2, 0, handles.as_ptr()), 0);
    }

    #[test]
    fn a_held_lock_is_waited_for_and_a_free_one_is_taken_at_once() {
        let enter: extern "system" fn(*mut c_void) = bound("AcquireSRWLockExclusive");
        let release: extern "system" fn(*mut c_void) = bound("ReleaseSRWLockExclusive");
        // An SRW lock is one pointer, zero when free.
        static LOCK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let lock = LOCK.as_ptr().cast::<c_void>();
        enter(lock);
        let lock_addr = lock as usize;
        let waiter = std::thread::spawn(move || {
            let began = Instant::now();
            enter(lock_addr as *mut c_void);
            release(lock_addr as *mut c_void);
            began.elapsed()
        });
        std::thread::sleep(std::time::Duration::from_millis(60));
        release(lock);
        assert!(waiter.join().unwrap() >= std::time::Duration::from_millis(40));
        // Free again: taken and released without a wait.
        enter(lock);
        release(lock);
    }
}
