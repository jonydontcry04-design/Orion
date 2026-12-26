//! The smallest Orion guest: says hello and returns.
#![no_std]

use orion_guest::{say, sys};

#[unsafe(no_mangle)]
pub static orion_guest_abi: u32 = orion_guest::abi::ABI_VERSION;

#[unsafe(no_mangle)]
pub extern "C" fn orion_main() -> i32 {
    let version = unsafe { sys::orion_abi_version() };
    say!("hello from a guest; the runtime speaks ABI {version}");
    0
}
