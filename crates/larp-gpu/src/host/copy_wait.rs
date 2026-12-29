//! The wait for the copy queue, taken by the submitting thread
//! (`crate::vendor::HostPolicy::copy_cpu_wait_ms`, `ORION_COPY_CPU_WAIT`).
//!
//! Measured while driving on an RX 7600: a copy is done 1.7 ms after it is
//! sent (median), the graphics queue comes to the submission behind it some
//! 18 ms later, and still stands about 0.3 ms at the wait it was given,
//! against 0.03 ms between submissions with none. So where the queue has
//! work enough ahead, the thread waits for the copies itself, for at most
//! the time the policy gives, and the queue is given no wait. If they are
//! not done by then the queue waits as before.
//!
//! More than half of the gap comes back between the submissions with no
//! wait: about 0.3 ms a frame is gained. Over six blocks of fast driving
//! that was 1.9 % more frames a second, ahead in all six, and 4.8 % on the
//! 1 % low, ahead in five and even in one. The thread stands 6 to 11 ms a
//! frame, which only a card behind the processor hides ([`AHEAD`]).
//!
//! Runtime only, so outside the pipeline manifest's inputs.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// Submissions the queue must have unfinished: fewer, and it could run dry
/// while the thread waits.
const AHEAD: u64 = 3;

/// Since the last frame line: waits the thread took to the end, those it
/// gave up, those not taken for want of work ahead, and microseconds spent.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn most_ms() -> u32 {
    crate::vendor::policy().copy_cpu_wait_ms
}

/// Whether `fence` reached `value` within the time asked for. `ahead`: how
/// many submissions the queue has unfinished.
pub(super) fn done_on_the_cpu(fence: &ID3D12Fence, value: u64, ahead: impl FnOnce() -> u64) -> bool {
    let most = most_ms();
    if most == 0 {
        return false;
    }
    if ahead() < AHEAD {
        COUNTS[2].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let from = Instant::now();
    let done = reached(fence, value, most);
    COUNTS[usize::from(!done)].fetch_add(1, Ordering::Relaxed);
    COUNTS[3].fetch_add(from.elapsed().as_micros() as u64, Ordering::Relaxed);
    done
}

fn reached(fence: &ID3D12Fence, value: u64, most: u32) -> bool {
    thread_local! {
        // SAFETY: an unnamed auto-reset event, kept for the thread's life.
        static EVENT: Option<HANDLE> = unsafe { CreateEventW(None, false, false, None) }.ok();
    }
    let Some(event) = EVENT.with(|e| *e) else { return false };
    // An event a wait given up left to be set wakes a later one early, so
    // the fence decides and the rest of the time is waited out.
    let until = Instant::now() + std::time::Duration::from_millis(most.into());
    // SAFETY: a live fence and this thread's event.
    if unsafe { fence.SetEventOnCompletion(value, event) }.is_err() {
        return false;
    }
    loop {
        // SAFETY: a plain query.
        let at = unsafe { fence.GetCompletedValue() };
        if at >= value {
            // A lost device reads as every value: its queue is told as before.
            return at != u64::MAX;
        }
        let left = until.saturating_duration_since(Instant::now()).as_millis() as u32;
        // SAFETY: this thread's event.
        if left == 0 || unsafe { WaitForSingleObject(event, left) } != WAIT_OBJECT_0 {
            // SAFETY: a plain query.
            let at = unsafe { fence.GetCompletedValue() };
            return at >= value && at != u64::MAX;
        }
    }
}

pub(super) fn line(frames: f64) {
    if most_ms() == 0 {
        return;
    }
    let c = COUNTS.each_ref().map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
    if c == [0.0; 4] {
        return;
    }
    tracing::debug!(
        "waits for the copy queue taken by the submitting thread per frame: {:.1} to the end, {:.1} given up, {:.1} \
         left to the queue for want of work ahead; {:.2} ms",
        c[0],
        c[1],
        c[2],
        c[3] / 1e3
    );
}

#[cfg(all(test, windows))]
mod tests {
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};

    #[test]
    fn the_fence_decides_and_not_the_event_of_a_wait_given_up() {
        let host = crate::host::host().expect("a D3D12 device");
        // SAFETY: plain calls on a live device and fence.
        let fence: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let signal = |value| unsafe { fence.Signal(value) }.unwrap();
        assert!(!super::reached(&fence, 1, 2), "nothing signalled it");
        // The first wait's event is set now, with the second value to come.
        signal(1);
        assert!(!super::reached(&fence, 2, 2), "an old event passed for the new value");
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(5));
                signal(2);
            });
            assert!(super::reached(&fence, 2, 1000));
        });
        assert!(super::reached(&fence, 1, 1), "reached before the call");
    }
}
