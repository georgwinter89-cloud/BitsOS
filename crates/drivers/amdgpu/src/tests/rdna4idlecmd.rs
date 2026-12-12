//! Wave 58 (DI): the DMUB's command channel as `dmub_srv` runs it (`dmubinbox`): the entry copied at the write
//! pointer, every queued word read back before the pointer is written, one read and then Linux's wait, the wrap at
//! 0x2000 with one entry always free; the verdict in front of the ring; inbox1's place in the DMUB's memory.

use crate::rdna4::dmubfw::{self, RB_SIZE, W_MAILBOX};
use crate::rdna4::dmubinbox::{Fault, InboxIo, MAX_WAIT_US, Ring, stream_mask};
use crate::rdna4::dmubstage::State;
use crate::rdna4::fakeflippair as fp;
use crate::rdna4::idleio::Places;
use rdna4_core::dmubcmd::{Cab, RB_CMD_SIZE, cab};
use std::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Put(u32),
    Read64(u32),
    Wptr(u32),
    Rptr,
    Gpint(u32),
    GpintRead,
}

/// The card as the ring sees it: a read pointer that follows the write pointer after `lag` reads.
struct Rec {
    ops: Vec<Op>,
    mem: Vec<u8>,
    rptr: u32,
    wptr: u32,
    lag: u32,
    left: u32,
    gp: u32,
}

impl Rec {
    fn new(lag: u32) -> Rec {
        Rec { ops: Vec::new(), mem: std::vec![0; RB_SIZE as usize], rptr: 0, wptr: 0, lag, left: 0, gp: 0 }
    }
}

impl InboxIo for Rec {
    fn rptr(&mut self) -> Option<u32> {
        self.ops.push(Op::Rptr);
        if self.left > 0 {
            self.left -= 1;
        } else {
            self.rptr = self.wptr;
        }
        Some(self.rptr)
    }
    fn set_wptr(&mut self, v: u32) -> bool {
        self.ops.push(Op::Wptr(v));
        (self.wptr, self.left) = (v, self.lag);
        true
    }
    fn gpint(&mut self) -> Option<u32> {
        self.ops.push(Op::GpintRead);
        Some(self.gp & 0x0fff_ffff)
    }
    fn set_gpint(&mut self, v: u32) -> bool {
        self.ops.push(Op::Gpint(v));
        self.gp = v;
        true
    }
    fn put(&mut self, off: u32, e: &[u8; RB_CMD_SIZE]) -> bool {
        self.ops.push(Op::Put(off));
        self.mem[off as usize..off as usize + RB_CMD_SIZE].copy_from_slice(e);
        true
    }
    fn read64(&mut self, off: u32) -> Option<u64> {
        self.ops.push(Op::Read64(off));
        Some(u64::from_le_bytes(self.mem[off as usize..off as usize + 8].try_into().ok()?))
    }
    fn delay_us(&mut self, _: u64) {}
}

#[test]
fn a_command_is_copied_read_back_then_pointed_at_then_waited_for() {
    let mut io = Rec::new(3);
    let mut r = Ring::new();
    let reads = r.run(&mut io, &cab(Cab::FitInCab, 4)).expect("the command");
    assert_eq!(reads, 4, "the execute's read and two of the wait show the old pointer, the third the new one");
    let mut want = std::vec![Op::Put(0)];
    want.extend((0..8).map(|q| Op::Read64(8 * q)));
    want.push(Op::Wptr(0x40));
    want.extend([Op::Rptr; 4]);
    assert_eq!(io.ops, want);
    assert_eq!(&io.mem[..6], &[75, 2, 0, 2, 4, 0]);
    assert_eq!((r.rptr, r.wrpt, r.submitted), (0x40, 0x40, 1));
}

#[test]
fn the_ring_wraps_at_its_end_and_keeps_one_entry_free() {
    let mut io = Rec::new(0);
    let mut r = Ring::new();
    for _ in 0..128 {
        r.run(&mut io, &cab(Cab::NoIdleOptimization, 0)).expect("a command");
    }
    assert_eq!((r.rptr, r.wrpt), (0, 0), "128 entries of 64 bytes wrap the 0x2000 bytes");
    assert!(io.ops.contains(&Op::Put(RB_SIZE - 0x40)), "the last entry");
    assert!(!io.ops.iter().any(|o| matches!(o, Op::Wptr(v) | Op::Put(v) if *v >= RB_SIZE)));
    // A DMUB that takes nothing: the ring fills to one entry short of its size, then refuses before any access.
    let mut stuck = Rec::new(u32::MAX);
    let mut r = Ring::new();
    let first = r.run(&mut stuck, &cab(Cab::NoIdleOptimization, 0));
    assert!(matches!(first, Err(Fault::Timeout { wptr: 0x40, rptr: 0, reads }) if reads == MAX_WAIT_US + 1), "{first:?}");
    r.wrpt = RB_SIZE - 0x40;
    let ops = stuck.ops.len();
    assert_eq!(r.run(&mut stuck, &cab(Cab::NoIdleOptimization, 0)), Err(Fault::Full { rptr: 0, wptr: RB_SIZE - 0x40 }));
    assert_eq!(stuck.ops.len(), ops, "a full ring is refused before any access");
}

#[test]
fn the_verdict_stands_before_the_ring() {
    let mut io = Rec::new(0);
    let mut r = Ring::new();
    for e in [cab(Cab::NoDcnReq, 0), cab(Cab::FitInCab, 17), [0u8; RB_CMD_SIZE]] {
        assert!(matches!(r.run(&mut io, &e), Err(Fault::Refused(_))));
    }
    let mut fams = [0u8; RB_CMD_SIZE];
    (fams[0], fams[3]) = (76, 8);
    assert!(matches!(r.run(&mut io, &fams), Err(Fault::Refused(_))), "FW_ASSISTED_MCLK_SWITCH");
    assert_eq!(io.ops, [], "nothing went out");
    assert_eq!(r, Ring::new());
}

#[test]
fn a_read_pointer_past_the_ring_is_a_hardware_failure() {
    struct Bad(Rec);
    impl InboxIo for Bad {
        fn rptr(&mut self) -> Option<u32> {
            Some(RB_SIZE + 0x40)
        }
        fn set_wptr(&mut self, v: u32) -> bool {
            self.0.set_wptr(v)
        }
        fn gpint(&mut self) -> Option<u32> {
            self.0.gpint()
        }
        fn set_gpint(&mut self, v: u32) -> bool {
            self.0.set_gpint(v)
        }
        fn put(&mut self, off: u32, e: &[u8; RB_CMD_SIZE]) -> bool {
            self.0.put(off, e)
        }
        fn read64(&mut self, off: u32) -> Option<u64> {
            self.0.read64(off)
        }
        fn delay_us(&mut self, _: u64) {}
    }
    let mut io = Bad(Rec::new(0));
    assert_eq!(Ring::new().run(&mut io, &cab(Cab::NoIdleOptimization, 0)), Err(Fault::Rptr(RB_SIZE + 0x40)));
}

#[test]
fn the_stream_mask_waits_at_most_thirty_microseconds() {
    let mut io = Rec::new(0);
    assert_eq!(stream_mask(&mut io, 1), Ok(1));
    assert_eq!(io.ops, [Op::Gpint(0x1008_0001), Op::GpintRead]);
    struct Never(Rec);
    impl InboxIo for Never {
        fn rptr(&mut self) -> Option<u32> {
            None
        }
        fn set_wptr(&mut self, _: u32) -> bool {
            false
        }
        fn gpint(&mut self) -> Option<u32> {
            self.0.ops.push(Op::GpintRead);
            Some(self.0.gp)
        }
        fn set_gpint(&mut self, v: u32) -> bool {
            self.0.set_gpint(v)
        }
        fn put(&mut self, _: u32, _: &[u8; RB_CMD_SIZE]) -> bool {
            false
        }
        fn read64(&mut self, _: u32) -> Option<u64> {
            None
        }
        fn delay_us(&mut self, _: u64) {}
    }
    let mut n = Never(Rec::new(0));
    assert_eq!(stream_mask(&mut n, 1), Err(Fault::Gpint { word: 0x1008_0001, last: 0x1008_0001 }));
    assert_eq!(n.0.ops.iter().filter(|o| **o == Op::GpintRead).count(), 30);
}

/// inbox1 is the first 0x2000 bytes of the mailbox window of the DMUB's memory as the stage laid it out.
#[test]
fn inbox1_lies_at_the_mailbox_window() {
    let fw = dmubfw::parse(&crate::rdna4::fakefiles::dmcub()).expect("the fake file");
    let layout = dmubfw::layout(dmubfw::sizes(&fw, 0x1_0000)).expect("the layout");
    let mut s = State::new();
    s.bo = Some(0x4000_0000..0x4000_0000 + u64::from(layout.fb_size));
    s.layout = Some(layout);
    let disc = fp::disc().expect("the measured table");
    let at = Places::of(&disc, &s, 1).expect("the places");
    assert_eq!(at.inbox, 0x4000_0000 + u64::from(layout.base[W_MAILBOX]));
    assert!(layout.size(W_MAILBOX) >= 2 * RB_SIZE, "inbox1 and outbox1 halve the window");
    assert_eq!((at.rptr % 4, at.wptr, at.gpint), (0, at.rptr - 4, at.gpint), "INBOX1_WPTR right before INBOX1_RPTR (0x3696, 0x3697)");
    assert_eq!(at.mall[0], 0x3ab7 * 4, "HUBP0_DCHUBP_MALL_CONFIG as the trace names it");
    assert_eq!(at.gpint, 0x36b8 * 4);
    s.layout = None;
    assert_eq!(Places::of(&disc, &s, 1), None, "no layout, no inbox");
}

/// The idle path's files hold one writer, the bus's (`idleio`, four register writes: two of the MALL configuration's
/// read-modify-writes, the write pointer, the GPINT word), and no `unsafe`; the 780M's flip, its scanout and gopfb's
/// provider name none of them (the 780M is unchanged).
#[test]
fn only_the_idle_bus_writes_and_the_780m_knows_nothing_of_it() {
    for (file, text, writes) in [
        ("rdna4/idleio.rs", include_str!("../rdna4/idleio.rs"), 4),
        ("rdna4/dmubinbox.rs", include_str!("../rdna4/dmubinbox.rs"), 0),
        ("rdna4/dcnidle.rs", include_str!("../rdna4/dcnidle.rs"), 0),
        ("rdna4/dcnism.rs", include_str!("../rdna4/dcnism.rs"), 0),
        ("rdna4/idleshared.rs", include_str!("../rdna4/idleshared.rs"), 0),
        ("rdna4/idleflip.rs", include_str!("../rdna4/idleflip.rs"), 0),
        ("rdna4/cardidle.rs", include_str!("../rdna4/cardidle.rs"), 0),
        ("rdna4/idleseam.rs", include_str!("../rdna4/idleseam.rs"), 0),
        ("rdna4/fakedmubring.rs", include_str!("../rdna4/fakedmubring.rs"), 0),
    ] {
        let code: std::string::String = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        let mut calls = 0;
        for call in crate::rdna4::policy::FORBIDDEN_CALLS {
            for lead in [".", "::"] {
                calls += code.matches(&std::format!("{lead}{call}(")).count();
            }
        }
        assert_eq!(calls, writes, "{file}");
        assert!(!code.contains("unsafe"), "{file}");
    }
    for (file, text) in [
        ("flip.rs", include_str!("../flip.rs")),
        ("scanflip.rs", include_str!("../scanflip.rs")),
        ("scanout/mod.rs", include_str!("../scanout/mod.rs")),
        ("scanout/frames.rs", include_str!("../scanout/frames.rs")),
        ("live.rs", include_str!("../live.rs")),
    ] {
        for m in ["cardidle", "dcnidle", "dcnism", "dmubinbox", "idleflip", "idleio", "idleshared"] {
            assert!(!text.contains(m), "{file} names {m}");
        }
    }
}
