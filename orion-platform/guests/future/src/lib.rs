//! A guest that claims an ABI the runtime does not speak. It must be refused
//! before any of its code runs.
#![no_std]

use orion_guest::say;

#[unsafe(no_mangle)]
pub static orion_guest_abi: u32 = 999;

#[unsafe(no_mangle)]
pub extern "C" fn orion_main() -> i32 {
    say!("this line must never be logged");
    0
}
