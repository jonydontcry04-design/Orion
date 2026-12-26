//! A guest that tries to import a system function directly instead of an
//! Orion service. The loader must refuse to bind it.
#![no_std]

use orion_guest::say;

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
}

#[unsafe(no_mangle)]
pub static orion_guest_abi: u32 = orion_guest::abi::ABI_VERSION;

#[unsafe(no_mangle)]
pub extern "C" fn orion_main() -> i32 {
    let id = unsafe { GetCurrentProcessId() };
    say!("this line must never be logged ({id})");
    0
}
