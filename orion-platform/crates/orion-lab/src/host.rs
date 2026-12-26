//! Lab tests that need only the host: processor, memory and storage.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::time::Instant;

use crate::{Context, LabError, LabResult, Measurement};

const MIB: usize = 1024 * 1024;

fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn work(seed: u64, rounds: u64) -> u64 {
    (0..rounds).fold(seed, |acc, i| mix(acc ^ i))
}

pub(crate) fn cpu_scaling(_: &Context) -> LabResult {
    const ROUNDS: u64 = 60_000_000;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());

    let started = Instant::now();
    let single = std::hint::black_box(work(1, ROUNDS));
    let one = started.elapsed().as_secs_f64();

    let started = Instant::now();
    let results: Vec<u64> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads).map(|_| scope.spawn(|| std::hint::black_box(work(1, ROUNDS)))).collect();
        handles.into_iter().map(|h| h.join().expect("the worker does not panic")).collect()
    });
    let all = started.elapsed().as_secs_f64();
    if results.iter().any(|&r| r != single) {
        return Err(LabError::Failed("the same work gave different results on different threads".into()));
    }

    let rate = |seconds: f64, workers: usize| ROUNDS as f64 * workers as f64 / seconds / 1e6;
    let efficiency = rate(all, threads) / (rate(one, 1) * threads as f64) * 100.0;
    Ok(vec![
        Measurement::up("one_thread", rate(one, 1), "Mrounds/s"),
        Measurement::up("all_threads", rate(all, threads), "Mrounds/s"),
        Measurement::up("scaling_efficiency", efficiency, "%"),
        Measurement::up("threads", threads as f64, "count"),
    ])
}

pub(crate) fn memory(_: &Context) -> LabResult {
    const SIZE: usize = 1024 * MIB;
    let words = SIZE / 8;
    let mut block: Vec<u64> = Vec::new();
    block.try_reserve_exact(words).map_err(|e| LabError::failed("1 GiB could not be reserved", e))?;

    let started = Instant::now();
    block.extend((0..words as u64).map(mix));
    let fill = started.elapsed().as_secs_f64();

    let started = Instant::now();
    let wrong = block.iter().enumerate().filter(|&(i, &word)| word != mix(i as u64)).count();
    let check = started.elapsed().as_secs_f64();
    if wrong > 0 {
        return Err(LabError::Failed(format!(
            "{wrong} of {words} words read back differently from what was written; the machine's memory is not reliable"
        )));
    }
    Ok(vec![
        Measurement::up("fill", SIZE as f64 / MIB as f64 / fill, "MiB/s"),
        Measurement::up("read_back", SIZE as f64 / MIB as f64 / check, "MiB/s"),
        Measurement::down("wrong_words", 0.0, "count"),
    ])
}

pub(crate) fn storage(context: &Context) -> LabResult {
    const SIZE: usize = 128 * MIB;
    const BLOCK: usize = 4096;
    const RANDOM_READS: u64 = 20_000;
    let path = context.work_dir.join("orion-lab-storage.bin");
    let result = storage_at(&path, SIZE, BLOCK, RANDOM_READS);
    let _ = std::fs::remove_file(&path);
    result
}

fn storage_at(path: &std::path::Path, size: usize, block: usize, random_reads: u64) -> LabResult {
    let chunk: Vec<u8> = (0..MIB as u64).map(|i| mix(i) as u8).collect();

    let started = Instant::now();
    let mut file = File::create(path).map_err(|e| LabError::failed("the test file could not be created", e))?;
    for _ in 0..size / MIB {
        file.write_all(&chunk).map_err(|e| LabError::failed("the test file could not be written", e))?;
    }
    file.sync_all().map_err(|e| LabError::failed("the test file could not be flushed", e))?;
    let write = started.elapsed().as_secs_f64();
    drop(file);

    let mut file = File::open(path).map_err(|e| LabError::failed("the test file could not be reopened", e))?;
    let mut buffer = vec![0u8; MIB];
    let started = Instant::now();
    let mut total = 0usize;
    loop {
        let n = file.read(&mut buffer).map_err(|e| LabError::failed("the sequential read stopped", e))?;
        if n == 0 {
            break;
        }
        if buffer[..n] != chunk[..n] {
            return Err(LabError::Failed("the file read back differently from what was written".into()));
        }
        total += n;
    }
    let sequential = started.elapsed().as_secs_f64();
    if total != size {
        return Err(LabError::Failed(format!("{total} bytes were read of {size} written")));
    }

    let mut small = vec![0u8; block];
    let blocks = (size / block) as u64;
    let started = Instant::now();
    for i in 0..random_reads {
        let at = mix(i) % blocks * block as u64;
        file.seek(SeekFrom::Start(at)).map_err(|e| LabError::failed("a seek failed", e))?;
        file.read_exact(&mut small).map_err(|e| LabError::failed("a random read failed", e))?;
    }
    let random = started.elapsed().as_secs_f64();

    let mib = size as f64 / MIB as f64;
    Ok(vec![
        Measurement::up("write_flushed", mib / write, "MiB/s"),
        // The system's file cache serves these reads: they measure the read
        // path, not the drive.
        Measurement::up("sequential_read_cached", mib / sequential, "MiB/s"),
        Measurement::up("random_4k_read_cached", random_reads as f64 / random, "reads/s"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_work_is_deterministic() {
        assert_eq!(work(1, 1000), work(1, 1000));
        assert_ne!(work(1, 1000), work(2, 1000));
    }

    #[test]
    fn storage_round_trips_a_small_file_and_cleans_up() {
        let path = std::env::temp_dir().join(format!("orion-lab-test-{}.bin", std::process::id()));
        let measurements = storage_at(&path, 2 * MIB, 4096, 200).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(measurements.len(), 3);
        assert!(measurements.iter().all(|m| m.value.is_finite() && m.value > 0.0));
    }
}
