//! A pool of worker threads for work that must not block the guest: file
//! reads, decompression, anything the runtime can finish in the background.
//!
//! Jobs go into one shared queue. A worker takes the oldest job, runs it and
//! goes back for the next. The pool records how long jobs waited and ran, so
//! the report can say whether the workers kept up.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use serde::Serialize;

type Job = Box<dyn FnOnce() + Send + 'static>;

struct Queue {
    jobs: VecDeque<(Instant, Job)>,
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    idle: Condvar,
    running: AtomicU64,
    submitted: AtomicU64,
    completed: AtomicU64,
    panicked: AtomicU64,
    peak_queue: AtomicU64,
    waited_ns: AtomicU64,
    ran_ns: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq)]
pub struct JobStats {
    pub workers: u32,
    pub submitted: u64,
    pub completed: u64,
    /// Jobs that panicked. The worker survives and takes the next job.
    pub panicked: u64,
    pub peak_queue: u64,
    /// Average time a job sat in the queue before a worker took it.
    pub mean_wait_us: f64,
    pub mean_run_us: f64,
}

pub struct JobPool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl JobPool {
    /// A pool of `workers` threads, at least one.
    pub fn new(workers: u32) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue { jobs: VecDeque::new(), closed: false }),
            wake: Condvar::new(),
            idle: Condvar::new(),
            running: AtomicU64::new(0),
            submitted: AtomicU64::new(0),
            completed: AtomicU64::new(0),
            panicked: AtomicU64::new(0),
            peak_queue: AtomicU64::new(0),
            waited_ns: AtomicU64::new(0),
            ran_ns: AtomicU64::new(0),
        });
        let workers = (0..workers.max(1))
            .filter_map(|index| {
                let shared = shared.clone();
                std::thread::Builder::new().name(format!("orion-worker-{index}")).spawn(move || work(&shared)).ok()
            })
            .collect();
        Self { shared, workers }
    }

    /// Queues a job. Returns false once the pool is shutting down.
    pub fn submit(&self, job: impl FnOnce() + Send + 'static) -> bool {
        let mut queue = lock(&self.shared.queue);
        if queue.closed || self.workers.is_empty() {
            return false;
        }
        queue.jobs.push_back((Instant::now(), Box::new(job)));
        self.shared.peak_queue.fetch_max(queue.jobs.len() as u64, Ordering::Relaxed);
        self.shared.submitted.fetch_add(1, Ordering::Relaxed);
        drop(queue);
        self.shared.wake.notify_one();
        true
    }

    /// Blocks until every queued job has finished.
    pub fn wait_idle(&self) {
        let mut queue = lock(&self.shared.queue);
        while !queue.jobs.is_empty() || self.shared.running.load(Ordering::Acquire) > 0 {
            queue = self.shared.idle.wait(queue).unwrap_or_else(|e| e.into_inner());
        }
    }

    pub fn stats(&self) -> JobStats {
        let completed = self.shared.completed.load(Ordering::Relaxed);
        let mean = |total: &AtomicU64| if completed == 0 { 0.0 } else { total.load(Ordering::Relaxed) as f64 / completed as f64 / 1e3 };
        JobStats {
            workers: self.workers.len() as u32,
            submitted: self.shared.submitted.load(Ordering::Relaxed),
            completed,
            panicked: self.shared.panicked.load(Ordering::Relaxed),
            peak_queue: self.shared.peak_queue.load(Ordering::Relaxed),
            mean_wait_us: mean(&self.shared.waited_ns),
            mean_run_us: mean(&self.shared.ran_ns),
        }
    }
}

fn work(shared: &Shared) {
    loop {
        let (queued, job) = {
            let mut queue = lock(&shared.queue);
            loop {
                if let Some(next) = queue.jobs.pop_front() {
                    shared.running.fetch_add(1, Ordering::AcqRel);
                    break next;
                }
                if queue.closed {
                    return;
                }
                queue = shared.wake.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        let started = Instant::now();
        shared.waited_ns.fetch_add(started.duration_since(queued).as_nanos() as u64, Ordering::Relaxed);
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
            shared.panicked.fetch_add(1, Ordering::Relaxed);
        }
        shared.ran_ns.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        shared.completed.fetch_add(1, Ordering::Relaxed);
        // Under the lock, so a waiter cannot miss the wake-up.
        let queue = lock(&shared.queue);
        shared.running.fetch_sub(1, Ordering::AcqRel);
        drop(queue);
        shared.idle.notify_all();
    }
}

impl Drop for JobPool {
    /// Finishes what is queued, then stops the workers.
    fn drop(&mut self) {
        lock(&self.shared.queue).closed = true;
        self.shared.wake.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    #[test]
    fn every_job_runs_once_across_the_workers() {
        let pool = JobPool::new(4);
        let sum = Arc::new(AtomicU64::new(0));
        for value in 1..=1000u64 {
            let sum = sum.clone();
            assert!(pool.submit(move || {
                sum.fetch_add(value, Ordering::Relaxed);
            }));
        }
        pool.wait_idle();
        assert_eq!(sum.load(Ordering::Relaxed), 500_500);
        let stats = pool.stats();
        assert_eq!((stats.workers, stats.submitted, stats.completed, stats.panicked), (4, 1000, 1000, 0));
    }

    #[test]
    fn jobs_really_run_side_by_side() {
        let pool = JobPool::new(3);
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let met = Arc::new(AtomicU32::new(0));
        for _ in 0..3 {
            let (barrier, met) = (barrier.clone(), met.clone());
            // Each job waits for the other two: only parallel workers pass.
            pool.submit(move || {
                barrier.wait();
                met.fetch_add(1, Ordering::Relaxed);
            });
        }
        pool.wait_idle();
        assert_eq!(met.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn a_panicking_job_does_not_take_its_worker_down() {
        let pool = JobPool::new(1);
        let ran = Arc::new(AtomicU32::new(0));
        pool.submit(|| panic!("job failure under test"));
        let after = ran.clone();
        pool.submit(move || {
            after.fetch_add(1, Ordering::Relaxed);
        });
        pool.wait_idle();
        assert_eq!(ran.load(Ordering::Relaxed), 1);
        assert_eq!(pool.stats().panicked, 1);
    }

    #[test]
    fn dropping_the_pool_finishes_queued_work() {
        let done = Arc::new(AtomicU32::new(0));
        let pool = JobPool::new(2);
        for _ in 0..50 {
            let done = done.clone();
            pool.submit(move || {
                done.fetch_add(1, Ordering::Relaxed);
            });
        }
        drop(pool);
        assert_eq!(done.load(Ordering::Relaxed), 50);
    }
}
