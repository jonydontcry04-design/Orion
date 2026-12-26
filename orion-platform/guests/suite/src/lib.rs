//! Exercises every Orion service except graphics and checks the answers,
//! including the answers to wrong arguments. Returns the number of checks
//! that failed.
#![no_std]

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use orion_guest::{file_mode, log_level, say, status, sys};

#[unsafe(no_mangle)]
pub static orion_guest_abi: u32 = orion_guest::abi::ABI_VERSION;

static PASSED: AtomicU32 = AtomicU32::new(0);
static FAILED: AtomicU32 = AtomicU32::new(0);

fn check(name: &str, ok: bool) {
    if ok {
        PASSED.fetch_add(1, Relaxed);
    } else {
        FAILED.fetch_add(1, Relaxed);
        let mut line = orion_guest::Text::<240>::default();
        let _ = core::fmt::Write::write_fmt(&mut line, format_args!("check failed: {name}"));
        orion_guest::log(log_level::ERROR, line.as_str());
    }
}

const DATA_BYTES: usize = 1 << 20;

/// The byte the lab's data file holds at each offset.
fn data_byte(i: usize) -> u8 {
    (i.wrapping_mul(31).wrapping_add(7) >> 3) as u8
}

fn memory() {
    let before = orion_guest::mem_stats();
    let Some(block) = orion_guest::alloc_slice::<u64>(1 << 17) else { return check("memory: 1 MiB block", false) };
    check("memory: blocks arrive zeroed", block.iter().all(|&v| v == 0));
    for (i, value) in block.iter_mut().enumerate() {
        *value = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    check("memory: pattern reads back", block.iter().enumerate().all(|(i, &v)| v == (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)));
    let during = orion_guest::mem_stats();
    check("memory: commit is counted", during.committed_bytes == before.committed_bytes + (1 << 20) && during.live_allocations == before.live_allocations + 1);
    let address = block.as_mut_ptr().cast::<u8>();
    check("memory: free", orion_guest::free(address) == status::OK);
    check("memory: double free is refused", orion_guest::free(address) == status::BAD_POINTER);
    check("memory: zero size is refused", orion_guest::alloc(0).is_null());
    check("memory: beyond the budget is refused", unsafe { sys::orion_mem_alloc(1 << 50) }.is_null());
    let after = orion_guest::mem_stats();
    check("memory: refusal is counted, nothing leaked", after.refused > before.refused && after.committed_bytes == before.committed_bytes);
    check("memory: stats to a bad pointer", unsafe { sys::orion_mem_stats(core::ptr::null_mut()) } == status::BAD_POINTER);
}

fn time() {
    let mut last = orion_guest::time_ns();
    let mut monotonic = true;
    for _ in 0..1000 {
        let now = orion_guest::time_ns();
        monotonic &= now >= last;
        last = now;
    }
    check("time: never goes back", monotonic);
    let start = orion_guest::time_ns();
    orion_guest::sleep_ms(20);
    let slept = orion_guest::time_ns() - start;
    check("time: a 20 ms sleep takes 20 to 100 ms", (20_000_000..100_000_000).contains(&slept));
    check("time: an absurd sleep is refused", unsafe { sys::orion_sleep_ns(u64::MAX) } == status::BAD_ARGUMENT);
}

static mut SHARED: u64 = 0;

extern "C" fn adder(argument: u64) -> i32 {
    let (index, mutex) = ((argument >> 32) as i32, argument as u32);
    for _ in 0..2000 {
        if unsafe { sys::orion_mutex_lock(mutex, 5000) } != status::OK {
            return -1;
        }
        // The mutex is what makes this plain read-modify-write correct.
        unsafe { SHARED += 1 };
        unsafe { sys::orion_mutex_unlock(mutex) };
    }
    100 + index
}

fn threads() {
    let mutex = unsafe { sys::orion_mutex_create() };
    check("threads: mutex", mutex != 0);
    let mut handles = [0u32; 4];
    for (i, handle) in handles.iter_mut().enumerate() {
        *handle = orion_guest::spawn(adder, (i as u64) << 32 | u64::from(mutex));
    }
    check("threads: four started", handles.iter().all(|&h| h != 0));
    let mut codes_right = true;
    for (i, &handle) in handles.iter().enumerate() {
        codes_right &= orion_guest::join(handle, 10_000) == Ok(100 + i as i32);
        orion_guest::close(handle);
    }
    check("threads: each returned its own exit code", codes_right);
    check("threads: 8000 guarded increments", unsafe { SHARED } == 8000);
    check("threads: unlocking a mutex not held is refused", unsafe { sys::orion_mutex_unlock(mutex) } == status::DENIED);
    orion_guest::close(mutex);
    check("threads: an entry outside the program is refused", unsafe { sys::orion_thread_spawn(0x1000, 0) } == 0);
    check("threads: joining a bad handle", unsafe { sys::orion_thread_join(0xDEAD, 0, core::ptr::null_mut()) } == status::BAD_HANDLE);
}

extern "C" fn responder(argument: u64) -> i32 {
    let (wait_on, answer_on) = ((argument >> 32) as u32, argument as u32);
    if unsafe { sys::orion_event_wait(wait_on, 5000) } != status::OK {
        return 1;
    }
    unsafe { sys::orion_event_signal(answer_on) };
    0
}

fn events() {
    let (ask, answer) = unsafe { (sys::orion_event_create(0, 0), sys::orion_event_create(0, 0)) };
    check("events: created", ask != 0 && answer != 0);
    let thread = orion_guest::spawn(responder, u64::from(ask) << 32 | u64::from(answer));
    check("events: nothing signalled yet", unsafe { sys::orion_event_wait(answer, 10) } == status::TIMEOUT);
    unsafe { sys::orion_event_signal(ask) };
    check("events: the other thread answered", unsafe { sys::orion_event_wait(answer, 5000) } == status::OK);
    check("events: an auto-reset event is consumed", unsafe { sys::orion_event_wait(answer, 10) } == status::TIMEOUT);
    check("events: thread ended", orion_guest::join(thread, 5000) == Ok(0));
    check("events: waiting on a thread handle is refused", unsafe { sys::orion_event_wait(thread, 0) } == status::BAD_HANDLE);
    for handle in [thread, ask, answer] {
        orion_guest::close(handle);
    }
    check("events: closing twice is refused", orion_guest::close(ask) == status::BAD_HANDLE);
}

fn files() {
    let Some(buffer) = orion_guest::alloc_slice::<u8>(DATA_BYTES) else { return check("files: buffer", false) };

    let file = orion_guest::file_open("save:/suite/state.bin", file_mode::WRITE);
    check("files: create in save:/", file != 0);
    for (i, byte) in buffer[..4096].iter_mut().enumerate() {
        *byte = (i * 7) as u8;
    }
    check("files: write", orion_guest::file_write(file, &buffer[..4096]) == 4096);
    orion_guest::close(file);

    let file = orion_guest::file_open("save:/suite/state.bin", file_mode::READ);
    check("files: size", unsafe { sys::orion_file_size(file) } == 4096);
    buffer[..4096].fill(0);
    check("files: read back", orion_guest::file_read(file, &mut buffer[..4096]) == 4096 && buffer[..4096].iter().enumerate().all(|(i, &b)| b == (i * 7) as u8));
    check("files: end of file reads nothing", orion_guest::file_read(file, &mut buffer[..16]) == 0);
    check("files: seek", unsafe { sys::orion_file_seek(file, 100) } == 100 && orion_guest::file_read(file, &mut buffer[..4]) == 4 && buffer[0] == (100 * 7) as u8);
    check("files: writing to a file opened for reading fails", orion_guest::file_write(file, &buffer[..4]) < 0);
    check("files: reading into the program's own code is refused", unsafe { sys::orion_file_read(file, orion_main as *mut u8, 16) } == i64::from(status::BAD_POINTER));
    orion_guest::close(file);

    for path in ["save:/../escape.txt", "save:/a/../../escape.txt", "C:\\Windows\\win.ini", "/Windows/win.ini", "save:/NUL", "host:/x", ""] {
        check("files: a path outside the mounts is refused", orion_guest::file_open(path, file_mode::READ) == 0 && orion_guest::file_open(path, file_mode::WRITE) == 0);
    }
    check("files: data:/ cannot be written", orion_guest::file_open("data:/suite-data.bin", file_mode::WRITE) == 0);
    check("files: a missing file does not open", orion_guest::file_open("data:/no-such-file.bin", file_mode::READ) == 0);

    let data = orion_guest::file_open("data:/suite-data.bin", file_mode::READ);
    check("files: the lab's data file opens", data != 0);
    let mut read = 0;
    while read < DATA_BYTES {
        match orion_guest::file_read(data, &mut buffer[read..]) {
            n if n > 0 => read += n as usize,
            _ => break,
        }
    }
    check("files: 1 MiB of data reads intact", read == DATA_BYTES && buffer.iter().enumerate().all(|(i, &b)| b == data_byte(i)));
    orion_guest::close(data);

    // The same file again, read by the runtime's workers while this thread
    // is free to do something else.
    buffer.fill(0);
    let pending = orion_guest::read_async("data:/suite-data.bin");
    check("files: background read queued", pending != 0);
    let mut polls = 0u32;
    let size = loop {
        match orion_guest::async_poll(pending) {
            Err(status::TIMEOUT) if polls < 5000 => {
                polls += 1;
                orion_guest::sleep_ms(1);
            }
            other => break other,
        }
    };
    check("files: background read finished", size == Ok(DATA_BYTES as u64));
    check("files: a short buffer is refused", orion_guest::async_take(pending, &mut buffer[..16]) == i64::from(status::BAD_ARGUMENT));
    check("files: background read intact", orion_guest::async_take(pending, buffer) == DATA_BYTES as i64 && buffer.iter().enumerate().all(|(i, &b)| b == data_byte(i)));
    orion_guest::close(pending);

    let missing = orion_guest::read_async("data:/no-such-file.bin");
    let mut answer = Err(status::TIMEOUT);
    for _ in 0..5000 {
        answer = orion_guest::async_poll(missing);
        if answer != Err(status::TIMEOUT) {
            break;
        }
        orion_guest::sleep_ms(1);
    }
    check("files: a background read of a missing file says so", answer == Err(status::NOT_FOUND));
    orion_guest::close(missing);
    check("files: a background read outside the mounts is refused", orion_guest::read_async("save:/../x") == 0);
    orion_guest::free_slice(buffer);
}

fn input() {
    check("input: slot 0 answers", orion_guest::input(0).is_some());
    check("input: slot 9 does not exist", orion_guest::input(9).is_none());
    check("input: a bad pointer is refused", unsafe { sys::orion_input_poll(0, 8 as *mut _) } == status::BAD_POINTER);
    let Some(first) = orion_guest::input(0) else { return };
    if first.source != 3 {
        say!("input: no script is playing (source {}); the scripted checks are skipped", first.source);
        return;
    }
    // The lab's script holds A from 100 ms and adds START at 300 ms.
    let (mut saw_a, mut saw_start, mut sequence_moved) = (false, false, false);
    for _ in 0..1500 {
        let Some(state) = orion_guest::input(0) else { break };
        saw_a |= state.buttons & orion_guest::pad::A != 0;
        saw_start |= state.buttons & orion_guest::pad::START != 0;
        sequence_moved |= state.sequence != first.sequence;
        if saw_a && saw_start {
            break;
        }
        orion_guest::sleep_ms(1);
    }
    check("input: the script's A arrived", saw_a);
    check("input: the script's START arrived", saw_start);
    check("input: the sequence number moved", sequence_moved);
}

fn audio() {
    const RATE: u32 = 48_000;
    const CHUNK: usize = 480;
    check("audio: a stream with no channels is refused", unsafe { sys::orion_audio_open(RATE, 0) } != status::OK);
    check("audio: stats before opening", orion_guest::audio_stats().is_none());
    check("audio: open 48 kHz stereo", unsafe { sys::orion_audio_open(RATE, 2) } == status::OK);
    check("audio: a second stream is refused", unsafe { sys::orion_audio_open(RATE, 2) } == status::BAD_ARGUMENT);
    let Some(samples) = orion_guest::alloc_slice::<f32>(CHUNK * 2) else { return check("audio: buffer", false) };
    // Half a second of a quiet 440 Hz tone, fed as the device takes it.
    let (mut sent, mut stalls) = (0u64, 0u32);
    while sent < u64::from(RATE) / 2 && stalls < 4000 {
        for (i, frame) in samples.chunks_exact_mut(2).enumerate() {
            let value = 0.05 * orion_guest::sin_turns((sent + i as u64) as f32 * 440.0 / RATE as f32);
            frame.fill(value);
        }
        let mut offset = 0;
        while offset < CHUNK && stalls < 4000 {
            match orion_guest::audio_submit(&samples[offset * 2..], 2) {
                taken if taken > 0 => offset += taken as usize,
                _ => {
                    stalls += 1;
                    orion_guest::sleep_ms(1);
                }
            }
        }
        sent += offset as u64;
    }
    check("audio: half a second was accepted", sent == u64::from(RATE) / 2);
    let mut stats = orion_guest::audio_stats().unwrap_or_default();
    for _ in 0..2000 {
        if stats.played_frames >= sent {
            break;
        }
        orion_guest::sleep_ms(1);
        stats = orion_guest::audio_stats().unwrap_or_default();
    }
    check("audio: everything submitted was played", stats.submitted_frames == sent && stats.played_frames >= sent);
    check("audio: the device reported its format", stats.rate == RATE && stats.period_ns > 0 && stats.backend != 0);
    say!("audio: backend {}, period {} us, {} underruns while feeding", stats.backend, stats.period_ns / 1000, stats.underruns);
    check("audio: a misaligned pointer is refused", unsafe { sys::orion_audio_submit((samples.as_ptr() as usize + 1) as *const f32, 4) } == i64::from(status::BAD_POINTER));
    orion_guest::free_slice(samples);
}

extern "C" fn client(port: u64) -> i32 {
    let address = "127.0.0.1";
    let stream = unsafe { sys::orion_net_connect(address.as_ptr(), address.len() as u64, port as u32) };
    if stream == 0 {
        return 1;
    }
    let message = b"ping-orion";
    let mut reply = [0u8; 10];
    let sent = unsafe { sys::orion_net_send(stream, message.as_ptr(), message.len() as u64) };
    let mut got = 0;
    while got < reply.len() {
        match unsafe { sys::orion_net_recv(stream, reply[got..].as_mut_ptr(), (reply.len() - got) as u64, 3000) } {
            n if n > 0 => got += n as usize,
            _ => break,
        }
    }
    // The other side hangs up after answering.
    let ended = unsafe { sys::orion_net_recv(stream, reply.as_mut_ptr(), 1, 3000) } == i64::from(status::END);
    orion_guest::close(stream);
    if sent == 10 && &reply == b"PING-ORION" && ended { 0 } else { 2 }
}

fn net() {
    let listener = unsafe { sys::orion_net_listen(0) };
    check("net: listen on this machine", listener != 0);
    let port = unsafe { sys::orion_net_port(listener) };
    check("net: the system chose a port", port > 0);
    check("net: nobody is connecting yet", unsafe { sys::orion_net_accept(listener, 20) } == 0);
    let thread = orion_guest::spawn(client, port as u64);
    let stream = unsafe { sys::orion_net_accept(listener, 5000) };
    check("net: accepted the program's own client", stream != 0);
    let mut message = [0u8; 10];
    let mut got = 0;
    while got < message.len() {
        match unsafe { sys::orion_net_recv(stream, message[got..].as_mut_ptr(), (message.len() - got) as u64, 3000) } {
            n if n > 0 => got += n as usize,
            _ => break,
        }
    }
    message.make_ascii_uppercase();
    check("net: answer sent", unsafe { sys::orion_net_send(stream, message.as_ptr(), 10) } == 10);
    orion_guest::close(stream);
    check("net: the client saw the answer and the hang-up", orion_guest::join(thread, 10_000) == Ok(0));
    orion_guest::close(thread);
    orion_guest::close(listener);
    // An address reserved for documentation: no machine answers there, and
    // the runtime must refuse before trying.
    let outside = "192.0.2.1";
    let start = orion_guest::time_ns();
    check("net: another machine is refused", unsafe { sys::orion_net_connect(outside.as_ptr(), outside.len() as u64, 80) } == 0);
    check("net: the refusal is immediate", orion_guest::time_ns() - start < 500_000_000);
    check("net: sending on a bad handle", unsafe { sys::orion_net_send(0xBEEF, message.as_ptr(), 1) } == i64::from(status::BAD_HANDLE));
}

fn hostile() {
    check("hostile: log from a null pointer", unsafe { sys::orion_log(1, core::ptr::null(), 5) } == status::BAD_POINTER);
    check("hostile: log of an absurd length", unsafe { sys::orion_log(1, b"x".as_ptr(), 1 << 40) } == status::BAD_ARGUMENT);
    check("hostile: log from unmapped memory", unsafe { sys::orion_log(1, 0x10000 as *const u8, 16) } == status::BAD_POINTER);
    check("hostile: log of bytes that are not text", unsafe { sys::orion_log(1, [0xFFu8, 0xFE].as_ptr(), 2) } == status::BAD_ARGUMENT);
    check("hostile: graphics before opening", unsafe { sys::orion_gfx_submit(b"abcd".as_ptr(), 4) } == status::BAD_HANDLE && unsafe { sys::orion_gfx_present(core::ptr::null_mut()) } == status::BAD_HANDLE);
    check("hostile: a file path from a bad pointer", unsafe { sys::orion_file_open(0x8 as *const u8, 12, 0) } == 0);
    check("hostile: an unknown file mode", orion_guest::file_open("save:/suite/state.bin", 77) == 0);
    check("hostile: handle zero", orion_guest::close(0) == status::BAD_HANDLE);
}

#[unsafe(no_mangle)]
pub extern "C" fn orion_main() -> i32 {
    memory();
    time();
    threads();
    events();
    files();
    input();
    audio();
    net();
    hostile();
    let (passed, failed) = (PASSED.load(Relaxed), FAILED.load(Relaxed));
    say!("suite: {passed} checks passed, {failed} failed");
    failed as i32
}
