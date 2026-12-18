// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Worker threads kept for the whole run, for decoders that split a picture
//! into many small jobs (starting threads for each picture costs more than
//! some of the jobs themselves). `run(n, f)` calls `f(0)` .. `f(n - 1)` on
//! the workers and returns when all are done.
//!
//! Never call `run` from inside a job (a worker waiting on the pool it is
//! part of can wait forever).

use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};

type Job = Box<dyn FnOnce() + Send + 'static>;

struct Pool {
    tx: Mutex<mpsc::Sender<Job>>,
    n: usize,
}

fn pool() -> &'static Pool {
    static P: OnceLock<Pool> = OnceLock::new();
    P.get_or_init(|| {
        let n = std::env::var("TIEPHOID_HEVC_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
            .clamp(1, 16);
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..n {
            let rx = rx.clone();
            // A worker that cannot start leaves the others to do its share.
            let _ = std::thread::Builder::new().name(format!("tiephoid-worker-{i}")).spawn(move || loop {
                let job = match rx.lock() {
                    Ok(r) => r.recv(),
                    Err(_) => return,
                };
                match job {
                    Ok(j) => j(),
                    Err(_) => return,
                }
            });
        }
        Pool { tx: Mutex::new(tx), n }
    })
}

/// How many workers there are (TIEPHOID_HEVC_THREADS, else one per core).
pub fn threads() -> usize {
    pool().n
}

/// Runs `f(i)` for every i in 0..count on the workers and waits for all of
/// them (a panic in one is passed on here once all are done).
pub fn run(count: usize, f: &(dyn Fn(usize) + Sync)) {
    run_limited(count, usize::MAX, f)
}

/// Counts the jobs handed to the workers that have finished, and whether one
/// panicked.
type Done = Arc<(Mutex<(usize, bool)>, Condvar)>;

/// Waits, when dropped, until every job handed to the workers has finished.
/// This is what makes lending `f` to them sound: `run` cannot return, or
/// unwind out of a panic on this thread, while a worker may still call `f`.
struct WaitAll {
    done: Done,
    sent: usize,
}

impl WaitAll {
    /// Waits for the sent jobs; true if one of them panicked.
    fn wait(&self) -> bool {
        let (m, cv) = &*self.done;
        let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
        while g.0 < self.sent {
            g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        g.1
    }
}

impl Drop for WaitAll {
    fn drop(&mut self) {
        self.wait();
    }
}

/// `run`, handing at most `hand_out` jobs to the workers (the rest run on
/// this thread: what happens anyway when the workers can't take them).
fn run_limited(count: usize, hand_out: usize, f: &(dyn Fn(usize) + Sync)) {
    if count == 0 {
        return;
    }
    if count == 1 || threads() <= 1 {
        for i in 0..count {
            f(i);
        }
        return;
    }
    let mut wait = WaitAll { done: Arc::new((Mutex::new((0usize, false)), Condvar::new())), sent: 0 };
    // SAFETY: the jobs holding this reference are counted in `wait.sent`
    // before they can run, and `wait` (declared before any job is sent, so
    // dropped after any panic below) blocks until all of them have finished:
    // no job outlives `f`. Jobs never unwind into the worker (catch_unwind)
    // and always report, so the count is always reached.
    let f_static: &'static (dyn Fn(usize) + Sync) = unsafe { std::mem::transmute::<&(dyn Fn(usize) + Sync), &'static (dyn Fn(usize) + Sync)>(f) };
    if let Ok(tx) = pool().tx.lock() {
        for i in 0..count.min(hand_out) {
            let d = wait.done.clone();
            let job: Job = Box::new(move || {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f_static(i)));
                let (m, cv) = &*d;
                let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
                g.0 += 1;
                g.1 |= r.is_err();
                drop(g);
                cv.notify_all();
            });
            // (A job that can't be sent comes back unrun and is dropped here.)
            if tx.send(job).is_err() {
                break;
            }
            wait.sent += 1;
        }
    }
    // Whatever was not handed out runs here (a panic is kept until the
    // workers are done, as theirs are).
    let mut failed = false;
    for i in wait.sent..count {
        failed |= std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(i))).is_err();
    }
    failed |= wait.wait();
    if failed {
        panic!("a decoder worker failed");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_job_runs_once_before_run_returns() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let hits: Vec<AtomicUsize> = (0..100).map(|_| AtomicUsize::new(0)).collect();
        for _ in 0..20 {
            super::run(100, &|i| {
                hits[i].fetch_add(1, Ordering::Relaxed);
            });
        }
        assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 20));
    }

    /// A panic in any job, on a worker or on the calling thread, is passed on
    /// only after every job handed to the workers has finished (none may still
    /// be using the borrowed closure), and the pool keeps working afterwards.
    #[test]
    fn a_panic_waits_for_the_other_jobs() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        if super::threads() <= 1 {
            return;
        }
        for (hand_out, bad) in [(usize::MAX, 0), (usize::MAX, 31), (8, 20), (8, 3), (0, 5)] {
            let finished = AtomicUsize::new(0);
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                super::run_limited(32, hand_out, &|i| {
                    if i == bad {
                        panic!("job {i} fails");
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    finished.fetch_add(1, Ordering::SeqCst);
                });
            }));
            assert!(r.is_err(), "the panic is passed on");
            // Every other job has run to the end by the time run gave up.
            assert_eq!(finished.load(Ordering::SeqCst), 31, "hand_out {hand_out}, bad {bad}");
        }
        let n = AtomicUsize::new(0);
        super::run(64, &|_| {
            n.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(n.load(Ordering::Relaxed), 64);
    }

    /// Many callers at once, and every count from 0 to large.
    #[test]
    fn concurrent_callers_and_any_count() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        std::thread::scope(|sc| {
            for t in 0..4 {
                sc.spawn(move || {
                    for count in (0..40).chain([257, 1000]) {
                        let n = AtomicUsize::new(0);
                        super::run(count, &|i| {
                            assert!(i < count);
                            n.fetch_add(1, Ordering::Relaxed);
                        });
                        assert_eq!(n.load(Ordering::Relaxed), count, "caller {t}");
                    }
                });
            }
        });
    }
}
