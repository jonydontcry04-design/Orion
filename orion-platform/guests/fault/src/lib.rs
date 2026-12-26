//! Misbehaves on purpose, one way per run, so the lab can check that the
//! runtime contains each kind of failure. `data:/fault.cfg` names the way.
#![no_std]

use core::arch::asm;
use core::hint::black_box;

use orion_guest::{file_mode, say, status, sys};

#[unsafe(no_mangle)]
pub static orion_guest_abi: u32 = orion_guest::abi::ABI_VERSION;

#[inline(never)]
fn null_write() {
    unsafe { core::ptr::write_volatile(black_box(core::ptr::null_mut::<u32>()), 1) };
}

#[inline(never)]
fn recurse(depth: u64) -> u64 {
    let mut pad = [0u8; 512];
    pad[(depth % 512) as usize] = depth as u8;
    let pad = black_box(pad);
    if depth == u64::MAX { 0 } else { recurse(depth + 1) + u64::from(pad[0]) }
}

extern "C" fn faulting_thread(_: u64) -> i32 {
    orion_guest::sleep_ms(50);
    null_write();
    0
}

extern "C" fn sleeper(_: u64) -> i32 {
    loop {
        orion_guest::sleep_ms(50);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn orion_main() -> i32 {
    let mut text = [0u8; 32];
    let file = orion_guest::file_open("data:/fault.cfg", file_mode::READ);
    let len = orion_guest::file_read(file, &mut text).max(0) as usize;
    orion_guest::close(file);
    let mode = core::str::from_utf8(&text[..len]).unwrap_or("").trim();
    say!("fault: mode '{mode}'");
    match mode {
        "null" => null_write(),
        "illegal" => unsafe { asm!("ud2") },
        "divide" => unsafe { asm!("xor edx, edx", "xor ecx, ecx", "div ecx", out("eax") _, out("edx") _, out("ecx") _) },
        "stack" => {
            black_box(recurse(0));
        }
        "wild" => {
            // A call through a pointer that leads nowhere.
            let nowhere: extern "C" fn() = unsafe { core::mem::transmute(black_box(0x10usize)) };
            nowhere();
        }
        "abort" => orion_guest::abort(42),
        "panic" => panic!("a deliberate panic"),
        "hang" => loop {
            orion_guest::sleep_ms(50);
        },
        "spin" => loop {
            core::hint::spin_loop();
        },
        "thread" => {
            let thread = orion_guest::spawn(faulting_thread, 0);
            let _ = orion_guest::join(thread, 30_000);
            return 7;
        }
        "orphan" => {
            // Returns while a thread it started is still running.
            orion_guest::spawn(sleeper, 0);
            orion_guest::sleep_ms(20);
            return 0;
        }
        "leak" => {
            // Returns without giving anything back.
            for _ in 0..3 {
                black_box(orion_guest::alloc(1 << 16));
            }
            black_box(unsafe { sys::orion_event_create(0, 0) });
            black_box(orion_guest::file_open("save:/leaked.bin", file_mode::WRITE));
            return 0;
        }
        "hog" => {
            // Asks for memory until the budget says no, then gives it back.
            let mut blocks = [core::ptr::null_mut::<u8>(); 4096];
            let mut held = 0;
            while held < blocks.len() {
                let block = orion_guest::alloc(16 << 20);
                if block.is_null() {
                    break;
                }
                // Touch it, so the memory is really in use.
                unsafe { block.write_volatile(1) };
                blocks[held] = block;
                held += 1;
            }
            let stats = orion_guest::mem_stats();
            say!("fault: refused after {held} blocks of 16 MiB; budget {} MiB, committed {} MiB", stats.budget_bytes >> 20, stats.committed_bytes >> 20);
            let honest = held < blocks.len() && stats.refused > 0 && stats.committed_bytes <= stats.budget_bytes;
            blocks[..held].iter().for_each(|&block| {
                orion_guest::free(block);
            });
            return if honest && orion_guest::mem_stats().committed_bytes == 0 { 0 } else { 1 };
        }
        "flood" => {
            // Logs until the runtime stops accepting lines.
            for line in 0..1_000_000u32 {
                if orion_guest::log(0, "flood") == status::OUT_OF_BUDGET {
                    say!("fault: the log refused line {line}");
                    return 0;
                }
            }
            return 1;
        }
        _ => return 1,
    }
    // Reached only if a fault was not a fault.
    9
}
