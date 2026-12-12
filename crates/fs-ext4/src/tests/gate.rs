//! The harness of the tests that hold a device's requests shut while one thread is at them and judge by order
//! whether other calls finish meanwhile (FS-STALL's `stall`: flushes; FS-W's `flight` and W67's `jam`: writes).

use std::format;
use std::string::String;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

/// A test device with a gate: `shut` holds its gated requests, `inside` counts those held now.
pub(super) trait Gated {
    fn shut(&self) -> &AtomicBool;
    fn inside(&self) -> &AtomicU32;
}

/// The bound of `bounded` where a test has no other: generous for a loaded host, never reached by a call that
/// does not wait for the gate.
pub(super) const LIMIT: Duration = Duration::from_secs(10);

/// Opens the gate when the test ends, also on a failed assert (the held threads would hang the run).
pub(super) struct Opener(pub Arc<dyn Gated>);

impl Drop for Opener {
    fn drop(&mut self) {
        self.0.shut().store(false, Ordering::Release);
    }
}

/// Waits until `n` requests are held at the gate together.
pub(super) fn wait_inside<D: Gated>(d: &Arc<D>, n: u32) {
    for _ in 0..10_000 {
        if d.inside().load(Ordering::Acquire) >= n {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("{n} requests never reached the shut device together");
}

/// Runs `f` on a thread of its own; its answer within `limit`, or the name of what is stuck.
pub(super) fn bounded<T: Send + 'static>(what: &str, limit: Duration, f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(limit).map_err(|_| format!("{what} waited for the device's held requests"))
}
