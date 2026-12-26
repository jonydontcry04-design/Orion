//! Startup timeline: one log line per phase with the milliseconds since the
//! process began, so two starts can be compared without subtracting log
//! timestamps by hand. Each phase is logged once per process; later calls
//! with the same name cost one short lock and are ignored.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static BEGAN: OnceLock<Instant> = OnceLock::new();
static SEEN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Marks the start of the timeline. Call first in `main`; a later call, or a
/// phase reached before it, keeps the earliest instant.
pub fn begin() {
    BEGAN.get_or_init(Instant::now);
}

/// Records `name` if it has not been reached yet, returning the time since
/// [`begin`] the first time and `None` afterwards.
fn reach(name: &'static str) -> Option<Duration> {
    let since = BEGAN.get_or_init(Instant::now).elapsed();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.contains(&name) {
        return None;
    }
    seen.push(name);
    Some(since)
}

/// [`phase`] for a per-frame call site: after the first time it costs one
/// relaxed load of `reached`, with no lock.
pub fn phase_at(reached: &std::sync::atomic::AtomicBool, name: &'static str) {
    use std::sync::atomic::Ordering::Relaxed;
    if !reached.load(Relaxed) && !reached.swap(true, Relaxed) {
        phase(name);
    }
}

/// Logs that the start reached `name`, once.
pub fn phase(name: &'static str) {
    if let Some(since) = reach(name) {
        tracing::info!(phase = name, ms = since.as_millis() as u64, "startup: phase reached");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_phase_is_reached_once_and_times_do_not_go_back() {
        begin();
        let first = reach("test: first").expect("first reach");
        assert!(reach("test: first").is_none());
        let second = reach("test: second").expect("another phase");
        assert!(second >= first);
        assert!(reach("test: second").is_none());
    }
}
