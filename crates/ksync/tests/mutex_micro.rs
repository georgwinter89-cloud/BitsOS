//! W67's cost note (`Mutex::guard_from`: the holder's site stored on every acquisition): one thread takes and
//! releases a free `Mutex` again and again, with no scheduler hooks, and prints ns per lock/unlock
//! (`cargo test -p ksync --release --test mutex_micro -- --nocapture`, on the base and on the change).

use std::time::Instant;

/// Prints the cost of a free lock and unlock; only the exact count is asserted (a cost bound belongs to real
/// hardware, CONTRACTS section 4).
#[test]
fn mutex_micro() {
    const ROUNDS: u64 = 5_000_000;
    let m = ksync::Mutex::named("t.mutex.micro", 0u64);
    let mut best = f64::MAX;
    for _ in 0..5 {
        let t0 = Instant::now();
        for _ in 0..ROUNDS {
            *m.lock() += 1;
        }
        best = best.min(t0.elapsed().as_nanos() as f64 / ROUNDS as f64);
    }
    assert_eq!(*m.lock(), 5 * ROUNDS);
    eprintln!("mutex_micro ns_per_lock={best:.1}");
}
