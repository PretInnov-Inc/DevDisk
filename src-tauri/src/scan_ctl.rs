/// Progress reporting and cancellation for long-running scans.
///
/// A scan runs on one blocking thread. `run` binds a job to that thread; the
/// scanners then call the free functions (`tick`, `phase`, `cancelled`,
/// `check`) without having a handle threaded through every signature. Outside
/// a job — unit tests, the CLI — those functions are no-ops, so scanner code
/// behaves identically with or without a listener.
///
/// Cancellation is cooperative: scanners stop early when `cancelled()` turns
/// true, and `run` then discards whatever partial result came back. A
/// cancelled scan can therefore never be mistaken for a complete one.

use anyhow::{anyhow, Result};
use serde::Serialize;
use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const CANCELLED_MSG: &str = "Scan cancelled";
const EMIT_EVERY: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ScanProgress {
    /// Which scan: "inventory" | "system" | "user" | "large" | "duplicates" | "tree"
    pub kind: String,
    /// Human-readable step, e.g. "Comparing file contents"
    pub phase: String,
    /// Files / folders looked at so far in this scan
    pub items: u64,
    /// The path most recently looked at
    pub current: String,
}

pub type Sink = Box<dyn Fn(ScanProgress) + Send + Sync>;

pub struct Job {
    kind: String,
    cancel: Arc<AtomicBool>,
    items: AtomicU64,
    phase: Mutex<String>,
    last_emit: Mutex<Instant>,
    sink: Option<Sink>,
}

impl Job {
    fn emit(&self, current: &str) {
        if let Some(sink) = &self.sink {
            sink(ScanProgress {
                kind: self.kind.clone(),
                phase: self.phase.lock().map(|p| p.clone()).unwrap_or_default(),
                items: self.items.load(Ordering::Relaxed),
                current: current.to_string(),
            });
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<Job>>> = const { RefCell::new(None) };
}

/// Cancel flags of the scans running right now, by kind.
static ACTIVE: Mutex<Vec<(String, Arc<AtomicBool>)>> = Mutex::new(Vec::new());

fn active() -> std::sync::MutexGuard<'static, Vec<(String, Arc<AtomicBool>)>> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Run `f` as the scan `kind` on the current thread. Starting a second scan of
/// the same kind cancels the first (its result would be thrown away anyway).
/// Returns `Err("Scan cancelled")` if it was cancelled, whatever `f` returned.
pub fn run<T>(kind: &str, sink: Option<Sink>, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut list = active();
        for (k, flag) in list.iter() {
            if k == kind {
                flag.store(true, Ordering::SeqCst);
            }
        }
        list.push((kind.to_string(), cancel.clone()));
    }
    let job = Arc::new(Job {
        kind: kind.to_string(),
        cancel: cancel.clone(),
        items: AtomicU64::new(0),
        phase: Mutex::new("Starting".to_string()),
        last_emit: Mutex::new(Instant::now()),
        sink,
    });
    job.emit("");

    // Unbind and unregister even if `f` panics.
    struct Unbind(Arc<AtomicBool>);
    impl Drop for Unbind {
        fn drop(&mut self) {
            CURRENT.with(|c| *c.borrow_mut() = None);
            active().retain(|(_, flag)| !Arc::ptr_eq(flag, &self.0));
        }
    }
    let previous = CURRENT.with(|c| c.borrow_mut().replace(job));
    debug_assert!(previous.is_none(), "scans do not nest");
    let _unbind = Unbind(cancel.clone());

    let result = f();
    if cancel.load(Ordering::SeqCst) {
        return Err(anyhow!(CANCELLED_MSG));
    }
    result
}

/// Ask the running scan(s) of `kind` to stop. True if one was running.
pub fn cancel(kind: &str) -> bool {
    let mut hit = false;
    for (k, flag) in active().iter() {
        if k == kind {
            flag.store(true, Ordering::SeqCst);
            hit = true;
        }
    }
    hit
}

/// True if the scan bound to this thread has been cancelled.
pub fn cancelled() -> bool {
    CURRENT.with(|c| c.borrow().as_ref().map(|j| j.cancel.load(Ordering::Relaxed)).unwrap_or(false))
}

/// `?`-friendly form of `cancelled()`.
pub fn check() -> Result<()> {
    if cancelled() {
        Err(anyhow!(CANCELLED_MSG))
    } else {
        Ok(())
    }
}

/// Announce a new step of the scan bound to this thread.
pub fn phase(name: &str) {
    CURRENT.with(|c| {
        if let Some(job) = c.borrow().as_ref() {
            if let Ok(mut p) = job.phase.lock() {
                *p = name.to_string();
            }
            if let Ok(mut last) = job.last_emit.lock() {
                *last = Instant::now();
            }
            job.emit("");
        }
    });
}

/// Count one item looked at; reports to the listener a few times a second.
pub fn tick(path: &Path) {
    CURRENT.with(|c| {
        if let Some(job) = c.borrow().as_ref() {
            let n = job.items.fetch_add(1, Ordering::Relaxed) + 1;
            // looking at the clock for every file would cost more than the scan
            if n % 32 != 0 {
                return;
            }
            let due = match job.last_emit.lock() {
                Ok(mut last) if last.elapsed() >= EMIT_EVERY => {
                    *last = Instant::now();
                    true
                }
                _ => false,
            };
            if due {
                job.emit(&path.to_string_lossy());
            }
        }
    });
}

/// The scan of this thread, to hand to a helper thread: what it does then
/// counts as part of the scan, and cancelling reaches it too.
#[derive(Clone)]
pub struct Shared(Option<Arc<Job>>);

pub fn share() -> Shared {
    Shared(CURRENT.with(|c| c.borrow().clone()))
}

impl Shared {
    /// Run `f` on this (helper) thread as part of the scan.
    pub fn enter<T>(&self, f: impl FnOnce() -> T) -> T {
        struct Restore(Option<Arc<Job>>);
        impl Drop for Restore {
            fn drop(&mut self) {
                let old = self.0.take();
                CURRENT.with(|c| *c.borrow_mut() = old);
            }
        }
        let _restore = Restore(CURRENT.with(|c| c.replace(self.0.clone())));
        f()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collecting_sink() -> (Sink, Arc<Mutex<Vec<ScanProgress>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        (Box::new(move |p| s.lock().unwrap().push(p)), seen)
    }

    #[test]
    fn outside_a_job_everything_is_a_no_op() {
        assert!(!cancelled());
        assert!(check().is_ok());
        phase("x");
        tick(Path::new("/a"));
        assert!(!cancel("kind-that-is-not-running"));
    }

    #[test]
    fn a_helper_thread_belongs_to_the_scan() {
        let out = run("t-shared", None, || {
            let scan = share();
            let seen = std::thread::spawn(move || {
                let before = cancelled();
                let within = scan.enter(|| {
                    tick(Path::new("/a"));
                    cancel("t-shared");
                    cancelled()
                });
                (before, within, cancelled())
            })
            .join()
            .unwrap();
            assert_eq!(seen, (false, true, false));
            Ok(())
        });
        assert!(out.is_err(), "the helper's cancel ends the whole scan");
    }

    #[test]
    fn a_finished_scan_returns_its_value_and_reports_progress() {
        let (sink, seen) = collecting_sink();
        let out = run("t-progress", Some(sink), || {
            phase("Walking");
            for i in 0..5_000 {
                tick(Path::new(&format!("/f/{i}")));
            }
            std::thread::sleep(EMIT_EVERY + Duration::from_millis(30));
            for i in 0..64 {
                tick(Path::new(&format!("/g/{i}")));
            }
            Ok(42)
        })
        .unwrap();
        assert_eq!(out, 42);
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].phase, "Starting");
        assert!(seen.iter().any(|p| p.phase == "Walking"));
        let last = seen.last().unwrap();
        assert!(last.items > 5_000 && last.current.starts_with("/g/"), "{last:?}");
        assert!(seen.len() < 200, "progress must be throttled, got {} events", seen.len());
        // the job is gone afterwards
        assert!(!cancel("t-progress"));
        assert!(!cancelled());
    }

    #[test]
    fn a_cancelled_scan_never_returns_its_partial_result() {
        let started = Arc::new(AtomicBool::new(false));
        let s = started.clone();
        let worker = std::thread::spawn(move || {
            run("t-cancel", None, || {
                s.store(true, Ordering::SeqCst);
                let mut loops = 0u64;
                while !cancelled() {
                    std::thread::sleep(Duration::from_millis(5));
                    loops += 1;
                    assert!(loops < 2_000, "cancel never arrived");
                }
                // a scanner that ignores the flag and returns what it has
                Ok(vec!["partial"])
            })
        });
        while !started.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(cancel("t-cancel"));
        let res = worker.join().unwrap();
        assert_eq!(res.unwrap_err().to_string(), CANCELLED_MSG);
    }

    #[test]
    fn cancel_only_reaches_its_own_kind_and_a_restart_replaces_the_old_scan() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
        let first = std::thread::spawn(move || {
            run("t-kind-a", None, || {
                ready_tx.send(()).unwrap();
                rx.recv().unwrap();
                Ok(cancelled())
            })
        });
        ready_rx.recv().unwrap();
        assert!(!cancel("t-kind-b"), "nothing of kind b is running");

        // a second scan of the same kind supersedes the first
        let second = run("t-kind-a", None, || Ok("second")).unwrap();
        assert_eq!(second, "second");
        tx.send(()).unwrap();
        assert!(first.join().unwrap().is_err(), "the superseded scan must report cancelled");
    }

    #[test]
    fn a_panicking_scan_does_not_leave_a_stale_job_behind() {
        let r = std::thread::spawn(|| {
            let _ = run::<()>("t-panic", None, || panic!("boom"));
        })
        .join();
        assert!(r.is_err());
        assert!(!cancel("t-panic"));
    }
}
