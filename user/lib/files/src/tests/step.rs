//! A notify that holds the job's own thread at each of its updates until the test lets it go: the test sees each
//! step and acts between two (pause or cancel in the middle of a file, deterministically). One file for the host
//! tests and the engine's test program (bin/check.rs takes it in by its path), so neither keeps a copy.

use super::{Job, Notify, Progress};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Only against a hang (QEMU's slowest step included), never the expectation.
const HANG: Duration = Duration::from_secs(300);

pub(crate) struct Stepper {
    ticks: Receiver<()>,
    go: Sender<()>,
    free: Arc<AtomicBool>,
}

pub(crate) fn stepped() -> (Notify, Stepper) {
    let (tick_tx, ticks) = channel();
    let (go, go_rx) = channel::<()>();
    let free = Arc::new(AtomicBool::new(false));
    let (tick_tx, go_rx, f) = (Mutex::new(tick_tx), Mutex::new(go_rx), free.clone());
    let notify: Notify = Arc::new(move || {
        if f.load(Ordering::SeqCst) || std::thread::current().name() != Some("bitsfiles-job") {
            return;
        }
        // A test that ended (its receiver gone) holds nothing any more.
        let sent = tick_tx.lock().is_ok_and(|t| t.send(()).is_ok());
        if sent && let Ok(rx) = go_rx.lock() {
            let _ = rx.recv();
        }
    });
    (notify, Stepper { ticks, go, free })
}

impl Stepper {
    /// Lets the job go step by step until `f` holds for its progress; the job's thread is held there.
    pub(crate) fn until(&self, job: &Job, f: impl Fn(&Progress) -> bool) -> Result<Progress, String> {
        loop {
            self.ticks.recv_timeout(HANG).map_err(|_| format!("the job made no step ({:?})", job.progress()))?;
            let p = job.progress();
            if f(&p) {
                return Ok(p);
            }
            // The job thread waits for this; it ended if it cannot hear it.
            let _ = self.go.send(());
        }
    }

    /// Lets the job run on freely.
    pub(crate) fn free(&self) {
        self.free.store(true, Ordering::SeqCst);
        let _ = self.go.send(());
    }
}
