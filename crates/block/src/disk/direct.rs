//! BL-2: a byte read straight into its caller's buffer, when the elevator would send it at once anyway (split
//! out of dispatch.rs by concern, EL wave 69).

use super::*;

/// A byte read straight into its caller's buffer (`Disk::read`): counted at the device until dropped.
pub(super) struct Direct<'a> {
    disk: &'a Disk,
    id: u64,
    slot: bool,
}

impl Drop for Direct<'_> {
    fn drop(&mut self) {
        {
            let mut q = self.disk.q.lock();
            q.direct = q.direct.saturating_sub(1);
            if self.slot {
                q.inflight.remove(self.id);
            }
        }
        if self.slot {
            self.disk.progress.fetch_add(1, Ordering::SeqCst);
            self.disk.active.fetch_sub(1, Ordering::SeqCst);
            self.disk.hand_off();
        }
    }
}

impl Disk {
    /// A byte read the caller may run at once, straight into its buffer: on a stacked disk while it is open, at the
    /// bottom only when nothing is queued, a slot is free and nothing the device has orders before it (so the
    /// elevator's priorities and order are what they would be). None: through a request of its own.
    pub(super) fn direct(&self, lba: u64, blocks: u64, prio: IoPriority) -> Option<Direct<'_>> {
        // `inflight` grows with the lock dropped, as in `submit_via` (no memory: through a request of its own).
        let mut busy = Spare::new();
        let id = if self.passthrough { 0 } else { self.next_id.fetch_add(1, Ordering::Relaxed) };
        loop {
            let mut q = self.q.lock();
            if q.stopped || q.closed {
                return None;
            }
            if self.passthrough {
                q.direct += 1;
                return Some(Direct { disk: self, id, slot: false });
            }
            let e = Entry { id, kind: Kind::Read, lba, blocks, prio, at_ns: now() };
            if !q.elev.is_empty() || crate::queue::held_by(&q.inflight, &e) {
                return None;
            }
            if !busy.fits(&mut q.inflight, 1) {
                drop(q);
                busy.grow().ok()?;
                continue;
            }
            if !self.take_slot() {
                return None;
            }
            q.inflight.push(e);
            q.direct += 1;
            return Some(Direct { disk: self, id, slot: true });
        }
    }
}
