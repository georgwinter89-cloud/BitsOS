//! W53 FS: `expedite` keeps its promise while another thread drains: what that drain popped and is still
//! dropping is freed when `expedite` returns (vfs `fs5_tests::truncate_keeps_pinned_pages_alive` was red under
//! the gate's parallel tests because it was not).
use crate::grace;
use super::std;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Duration;

/// Counts its drop, which takes a while (the window in which another thread holds it popped).
struct SlowProbe(Arc<AtomicU64>);
impl Drop for SlowProbe {
    fn drop(&mut self) {
        std::thread::sleep(Duration::from_micros(20));
        self.0.fetch_add(1, SeqCst);
    }
}

#[test]
fn expedite_waits_for_what_another_drain_is_dropping() {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let drainer = std::thread::spawn(move || {
        while !s.load(SeqCst) {
            grace::drain();
        }
    });
    let (mut judged, mut late) = (0u32, 0u32);
    for _ in 0..1000 {
        let dropped = Arc::new(AtomicU64::new(0));
        grace::defer_arc(Arc::new(SlowProbe(dropped.clone())), 0);
        let before = grace::stats().timeouts;
        grace::expedite();
        // A wait that ran out (a section another test held past the bound) spends the promise: not judged.
        if grace::stats().timeouts != before {
            continue;
        }
        judged += 1;
        if dropped.load(SeqCst) != 1 {
            late += 1;
        }
    }
    stop.store(true, SeqCst);
    drainer.join().unwrap();
    assert!(judged > 0, "every expedite ran out of its wait: nothing was tested");
    assert_eq!(late, 0, "{late} of {judged} probes were still being dropped by the other drain when expedite returned");
}
