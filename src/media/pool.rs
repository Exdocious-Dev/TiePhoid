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
    if count == 0 {
        return;
    }
    if count == 1 || threads() <= 1 {
        for i in 0..count {
            f(i);
        }
        return;
    }
    let done = Arc::new((Mutex::new((0usize, false)), Condvar::new()));
    // SAFETY: every job finishes before this function returns (the wait
    // below), so the borrowed `f` outlives all uses of it.
    let f_static: &'static (dyn Fn(usize) + Sync) = unsafe { std::mem::transmute::<&(dyn Fn(usize) + Sync), &'static (dyn Fn(usize) + Sync)>(f) };
    let mut sent = 0;
    if let Ok(tx) = pool().tx.lock() {
        for i in 0..count {
            let d = done.clone();
            let job: Job = Box::new(move || {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f_static(i)));
                let (m, cv) = &*d;
                if let Ok(mut g) = m.lock() {
                    g.0 += 1;
                    g.1 |= r.is_err();
                }
                cv.notify_all();
            });
            if tx.send(job).is_err() {
                break;
            }
            sent += 1;
        }
    }
    // Whatever could not be handed out runs here.
    for i in sent..count {
        f(i);
    }
    let (m, cv) = &*done;
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    while g.0 < sent {
        g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
    }
    if g.1 {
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
}
