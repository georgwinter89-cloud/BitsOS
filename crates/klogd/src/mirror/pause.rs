//! RB-15's pause and checkpoints (`klog::shutdown`): the normal path off, the stack's queue on the card, then
//! what is logged out raw at each shutdown step and the card asked until it has sent it.

use super::*;

impl Mirror {
    /// The socket the thread sends the normal path through (set when it goes live): the pause waits until the
    /// stack has handed every datagram of it to the card. Kept after a stop: the thread keeps the same socket
    /// for its next start, and a stopped mirror never pauses.
    pub fn set_stack(&self, s: Arc<dyn UdpSocket>) {
        let old = self.stack.lock().replace(s);
        // Outside the lock: a different socket than the one before replaces it, and the old one's last
        // reference may go here.
        drop(old);
    }

    /// Bytes the thread's datagrams still wait in the stack (0 without a socket).
    pub fn stack_queued(&self) -> usize {
        let s = self.stack.lock().clone();
        s.map_or(0, |s| s.queued_bytes())
    }

    /// Until the stack's queue of the thread's datagrams is empty, so the raw frames after it reach the card
    /// behind them (the listener takes them in order; one that came first would show the stack's later ones as
    /// old and a gap as lost). Ends when the queue has not shrunk for `STACK_STUCK_NS` (a card that does not
    /// send, a next hop that never answers): returns the bytes still queued then, which the raw tail repeats
    /// as far as it reaches. No ceiling beside that: the pause is set before this and `flush` checks it before
    /// every datagram, so the thread adds at most the one it is in, the queue only shrinks, and the wait is at
    /// most the socket's datagrams (net's `UDP_PACKETS` per card) times `STACK_STUCK_NS`.
    fn wait_stack(&self, sleep: &dyn Fn(u64)) -> u64 {
        let Some(s) = self.stack.lock().clone() else { return 0 };
        let mut left = s.queued_bytes();
        let mut moved = (self.clock)();
        while left > 0 {
            sleep(1_000_000);
            let now = s.queued_bytes();
            if now < left {
                moved = (self.clock)();
            } else if (self.clock)().saturating_sub(moved) >= STACK_STUCK_NS {
                STACK_STUCK.inc();
                return now as u64;
            }
            left = now;
        }
        0
    }

    /// RB-15 step 1 (thread context, `sleep` may sleep): the normal path off, the thread out of its send, the
    /// stack's queue on the card (`wait_stack`), then what waits out raw (the stack's tail once more: what it
    /// still held when its card stops is not lost; the listener drops what it has), and the card's done.
    pub fn pause(&self, sleep: &dyn Fn(u64)) -> PauseReport {
        let mut out = PauseReport::default();
        // Set even before the mirror is live: a thread that goes live during the shutdown then idles too. A
        // shutdown that does not end in a reset (a failed power-off) takes it back with `unpause`.
        if self.paused.swap(true, Ordering::SeqCst) || !self.is_live() {
            return out;
        }
        out.was_live = true;
        PAUSES.inc();
        let t0 = (self.clock)();
        while self.busy.load(Ordering::SeqCst) > 0 {
            if (self.clock)().saturating_sub(t0) >= PAUSE_WAIT_NS {
                out.thread_busy = true;
                PAUSE_THREAD_BUSY.inc();
                break;
            }
            sleep(1_000_000);
        }
        out.stack_left = self.wait_stack(sleep);
        self.raw_round(true, sleep, &mut out);
        out
    }

    /// After a shutdown step (thread context): what was logged since the last round out raw, the card's done.
    /// Nothing when the mirror is not paused (or stopped).
    pub fn checkpoint(&self, sleep: &dyn Fn(u64)) -> PauseReport {
        let mut out = PauseReport::default();
        if !self.is_live() || !self.is_paused() {
            return out;
        }
        out.was_live = true;
        self.raw_round(false, sleep, &mut out);
        out
    }

    fn raw_round(&self, tail: bool, sleep: &dyn Fn(u64), out: &mut PauseReport) {
        let Some(r) = self.route() else {
            out.done_unknown = true;
            return;
        };
        let mut rep = EmergencyReport::default();
        let deadline = (self.clock)().saturating_add(STOP_NS);
        // A round the budget cut leaves text unsent: the listener shows it as lost (rb/60's loss marker).
        out.timed_out = self.raw_rest(&r, tail, deadline, sleep, &mut rep).is_none();
        out.frames = rep.frames;
        out.dropped = rep.dropped;
        // At the pause the card is asked even when nothing went out raw: the stack and the card's NAPI path
        // may have queued datagrams just before it (RB-15 fixer). A later checkpoint that sent nothing has
        // nothing new in the card (the pause or the round before asked already).
        if rep.frames > 0 || tail {
            (out.done, out.done_unknown) = self.wait_done(&r, sleep);
        } else {
            out.done = true;
        }
    }

    /// The normal path back (a power-off that did not reach the quiesce; tests): the thread sends again.
    pub fn unpause(&self) {
        if self.paused.swap(false, Ordering::SeqCst) {
            self.kick();
        }
    }
}
