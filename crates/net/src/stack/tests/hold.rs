//! The seed's hardware part, and `hold` against a poll round already on the cards.

use super::*;

#[test]
fn the_cpus_random_value_reaches_the_seed() {
    let weak = seed_from(5, 7, None);
    assert_ne!(seed_from(5, 7, Some(1)), weak, "a hardware value changes the seed");
    assert_ne!(seed_from(5, 7, Some(1)), seed_from(5, 7, Some(2)));
    assert_eq!(seed_from(5, 7, Some(3)), seed_from(5, 7, Some(3)));
    assert_ne!(seed_from(5, 7, Some(0)), seed_from(6, 7, Some(0)), "the TSC still counts");
}

/// A card whose read waits at a gate the test opens: a poll round stays on it meanwhile.
struct Gated {
    open: AtomicBool,
    waiting: AtomicBool,
    reads: AtomicU64,
}

impl NetDevice for Gated {
    fn name(&self) -> &str {
        "gated-test"
    }
    fn mac(&self) -> MacAddr {
        MacAddr([2, 0, 0, 0, 0, 0x7D])
    }
    fn link(&self) -> LinkState {
        LinkState { up: true, speed_mbps: 1000, full_duplex: true }
    }
    fn transmit(&self, _frame: &[u8]) -> Result<(), devmodel::DevError> {
        Ok(())
    }
    fn receive(&self, _buf: &mut [u8]) -> Option<usize> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        while !self.open.load(Ordering::SeqCst) {
            self.waiting.store(true, Ordering::SeqCst);
            thread::yield_now();
        }
        None
    }
    fn poll_tx(&self, _frame: &[u8]) -> bool {
        true
    }
}

/// Opens the gate when the test ends, red or green, so the poll thread can stop.
struct OpenAtEnd(Arc<Gated>);

impl Drop for OpenAtEnd {
    fn drop(&mut self) {
        self.0.open.store(true, Ordering::SeqCst);
    }
}

/// `hold` returns only after the round that was on the card when it was called ended, and no round reads the
/// card after it returned. Without the wait the hold came back at once, with the round still reading.
#[test]
fn hold_waits_for_the_round_on_the_cards() {
    let n = net();
    let dev = Arc::new(Gated { open: AtomicBool::new(false), waiting: AtomicBool::new(false), reads: AtomicU64::new(0) });
    n.a.add_device(dev.clone(), false);
    let _open = OpenAtEnd(dev.clone());
    eventually("a round waits at the card's gate", || dev.waiting.load(Ordering::SeqCst));
    let (tx, rx) = mpsc::channel();
    let (a, d) = (n.a, dev.clone());
    let holder = thread::spawn(move || {
        let h = a.hold();
        tx.send(d.open.load(Ordering::SeqCst)).unwrap();
        h
    });
    // The hold must still be waiting: the round is on the card. (A hold that returns at once does so in
    // microseconds; 200 ms only bound how long a correct one is watched.)
    assert!(rx.recv_timeout(std::time::Duration::from_millis(200)).is_err(), "the hold returned while a round was on the card");
    dev.open.store(true, Ordering::SeqCst);
    let opened_first = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("the hold returns once the round ended");
    assert!(opened_first, "the hold returned before the gate opened");
    let h = holder.join().unwrap();
    let reads = dev.reads.load(Ordering::SeqCst);
    n.poll().settle();
    assert_eq!(dev.reads.load(Ordering::SeqCst), reads, "a round read the card while it was held");
    drop(h);
    eventually("the poll reads the card again after the hold", || dev.reads.load(Ordering::SeqCst) > reads);
}
