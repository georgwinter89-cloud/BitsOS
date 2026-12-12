//! The end of every crash-page record, shared by the panic report and R-5's halt (`halt::Record`): the stop's
//! counts as `stop_others` left them, the header as of now, and the commit with its log tail.

use super::record::Header;
use super::{Page, boot, my_boot_id, STOP_ROUND};
use core::sync::atomic::Ordering;

/// The other CPUs' stop as `stop_others` left it: its counts, and its error (0 none, 1 not prepared, 2 busy).
pub(super) fn stop_round() -> (hal::nmi::Round, u64) {
    let rd = |i: usize| STOP_ROUND[i].load(Ordering::Acquire);
    (hal::nmi::Round { asked: rd(0) as usize, answered: rd(1) as usize, send_failed: rd(2) as usize, not_online: rd(5) as usize, ns: rd(3) }, rd(4))
}

/// A record's header as of now (the body length and its checksum come with `Page::commit`).
fn header(flags: u32, time_ns: u64, cpu: usize, round: &hal::nmi::Round) -> Header {
    let (bi, _) = boot::boot_info().unzip();
    Header {
        body_len: 0,
        flags,
        boot_id: my_boot_id(),
        time_ns,
        reload: bi.and_then(|b| b.reload()).map_or(0, |r| r.counter),
        generation: bi.and_then(|b| b.generation()).map_or(0, |g| g.number),
        cpu: cpu as u32,
        cpus_asked: round.asked.min(u16::MAX as usize) as u16,
        cpus_answered: round.answered.min(u16::MAX as usize) as u16,
    }
}

/// The log lines from `seq` on, the header, the commit: the record is complete. Returns the header (the panic's
/// disk copy takes its fields) and the body's bytes, `None` without a crash page. No lock, no heap.
pub(super) fn keep(page: &mut Page, seq: u64, flags: u32, time_ns: u64, cpu: usize, round: &hal::nmi::Round) -> (Header, Option<u32>) {
    page.log_tail(seq);
    let h = header(flags, time_ns, cpu, round);
    match hal::panic::crash_page() {
        Some((phys, _)) if page.on => {
            let bytes = page.commit(h);
            klog::try_event!(Error, "crash", "record.written", phys = klog::Hex(phys), bytes = bytes, cut = page.cut;
                "kept for the next boot if RAM survives the reset");
            (h, Some(bytes))
        }
        _ => {
            klog::try_event!(Warn, "crash", "record.none"; "no crash page: nothing kept for the next boot");
            (h, None)
        }
    }
}
