//! Wave 46 (IN fix): where the stage `dmub` puts each window, against Linux's formula computed here on its own
//! (`dmub_srv_calc_region_info` and `dmub_srv_calc_regions_for_memory_type`, dmub_srv.c:660-735: every window in the
//! framebuffer in window order, each base on 256 bytes after the last top, each size on 64, the memory on a page)
//! and Linux's constants, not through `dmubfw::layout`. The trace's address rules let each window lie anywhere in
//! the DMUB's memory; this pins every one to Linux's place, so two windows of one size cannot swap unseen.

use super::rdna4dmub::{dmub, ready};
use super::rdna4fix::*;
use crate::gpucore::psp::Hw;
use crate::rdna4::dmubstage::BO;
use crate::rdna4::{dmubfw, dmubregs};
use std::vec::Vec;

/// Linux's sizes (dmub_srv.c:57-75, :707-718): stack and context, two ring buffers of 64 * 128 bytes, scratch,
/// `sizeof(struct dmub_fams2_config_v2)` (3148, which the trace's REGION6 at +0x137700 confirms for the real
/// file), the shared state's six blocks of 256 at least, the LSDMA ring, `sizeof(struct dmub_cursor_offload_v1)`.
const STACK: u64 = (128 + 512) << 10;
const MAILBOX: u64 = 2 * 64 * 128;
const SCRATCH: u64 = 1024;
const IB_MEM: u64 = 3148;
const SHARED_MIN: u64 = 6 * 256;
const LSDMA: u64 = 64 << 10;
const CURSOR: u64 = 14232;

fn word(b: &[u8], at: usize) -> u64 {
    u64::from(u32::from_le_bytes(b[at..at + 4].try_into().unwrap()))
}

/// The fake file's twelve window sizes, its meta read by the magic alone; window 0 (the instruction part after
/// Linux's cut) and the BSS part are the parse's, which `rdna4dmubfw` holds against the real file.
fn linux_sizes() -> [u64; 12] {
    let file = dmcub();
    let fw = dmubfw::parse(&file).unwrap();
    let meta = file.windows(4).position(|w| w == 0x444D_5542u32.to_le_bytes()).unwrap();
    let (fw_region, trace, shared) = (word(&file, meta + 4), word(&file, meta + 8), word(&file, meta + 20));
    let a64 = |v: u64| v.next_multiple_of(64);
    [u64::from(fw.inst_size), STACK, fw.bss.len() as u64, VBIOS_BYTES as u64, MAILBOX, trace, fw_region, a64(SCRATCH), a64(IB_MEM), SHARED_MIN.max(shared), LSDMA, a64(CURSOR)]
}

/// (base, top) of each window and the memory's size, as `dmub_srv_calc_regions_for_memory_type` lays them.
fn linux_regions(sizes: [u64; 12]) -> (Vec<(u64, u64)>, u64) {
    let mut top = 0u64;
    let mut out = Vec::new();
    for s in sizes {
        let base = top.next_multiple_of(256);
        top = base + s.next_multiple_of(64);
        out.push((base, top));
    }
    (out, top.next_multiple_of(4096))
}

#[test]
fn every_window_lies_where_linuxs_formula_puts_it_and_the_mailboxes_follow_it() {
    let (rig, mut s, m) = ready();
    let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    assert!(d.pass && m.refused.is_empty(), "{:?} {:?}", d.lines, m.refused);
    let (win, fb) = linux_regions(linux_sizes());
    let l = s.layout.clone().unwrap();
    let taken = s.bump.as_ref().unwrap().taken.iter().find(|(w, _)| *w == BO).unwrap().1.clone();
    assert_eq!(taken.end - taken.start, fb, "the memory's size");
    let mem = l.mc(taken.start);
    let last = |name: &str| {
        let r = dmubregs::written().into_iter().find(|r| r.name == name).unwrap();
        let byte = m.dmub.regs.byte(r).unwrap();
        m.writes.iter().rev().find(|(b, _)| *b == byte).map(|(_, v)| u64::from(*v)).unwrap()
    };
    let pair = |lo: &str| last(&std::format!("{lo}_OFFSET")) | last(&std::format!("{lo}_OFFSET_HIGH")) << 32;
    // CW3..CW6 over the VBIOS, the mailbox, the trace buffer and the firmware state; REGION5 over the trace buffer,
    // REGION6 over the shared state (dmub_srv.c:877-905).
    for (reg, w) in [("DMCUB_REGION3_CW3", 3), ("DMCUB_REGION3_CW4", 4), ("DMCUB_REGION3_CW5", 5), ("DMCUB_REGION5", 5), ("DMCUB_REGION3_CW6", 6), ("DMCUB_REGION6", 9)] {
        assert_eq!(pair(reg), mem + win[w].0, "{reg}: window {w}");
    }
    let mask = u64::from(dmubregs::TOP_MASK);
    for (i, w) in [3usize, 4, 5, 6].into_iter().enumerate() {
        let base = 0x6300_0000 + 0x0100_0000 * i as u64;
        assert_eq!(last(&std::format!("DMCUB_REGION3_CW{}_BASE_ADDRESS", i + 3)), base);
        assert_eq!(last(&std::format!("DMCUB_REGION3_CW{}_TOP_ADDRESS", i + 3)), ((base + win[w].1 - win[w].0) & mask) | 1 << 31);
    }
    let trace = win[5].1 - win[5].0;
    assert_eq!(last("DMCUB_REGION5_TOP_ADDRESS"), ((trace - 1) & mask) | 1 << 31);
    assert_eq!(last("DMCUB_REGION6_TOP_ADDRESS"), ((win[9].1 - win[9].0 - 1) & mask) | 1 << 31);
    // Inbox1 and outbox1 halve CW4's mailbox; outbox0 is the trace buffer past its 16-byte head.
    assert_eq!((last("DMCUB_INBOX1_BASE_ADDRESS"), last("DMCUB_INBOX1_SIZE")), (0x6400_0000, MAILBOX / 2));
    assert_eq!((last("DMCUB_OUTBOX1_BASE_ADDRESS"), last("DMCUB_OUTBOX1_SIZE")), (0x6400_0000 + MAILBOX / 2, MAILBOX / 2));
    assert_eq!((last("DMCUB_OUTBOX0_BASE_ADDRESS"), last("DMCUB_OUTBOX0_SIZE")), (0xA000_0010, trace - 16));
}

#[test]
fn the_fake_refuses_a_release_with_a_window_or_mailbox_that_is_not_linuxs() {
    for (name, value) in [("DMCUB_REGION3_CW5_TOP_ADDRESS", 0x8500_f000u32), ("DMCUB_OUTBOX1_BASE_ADDRESS", 0x6400_1000), ("DMCUB_REGION3_CW4_BASE_ADDRESS", 0x6500_0000), ("DMCUB_SCRATCH14", 1 << 5)] {
        let (rig, mut s, m) = ready();
        let (d, mut m) = dmub(&rig, &mut s, m, &mut Stick::full());
        assert!(d.pass, "{:?}", d.lines);
        // The same start again with one value of the DMUB's side changed just before the release.
        let r = dmubregs::written().into_iter().find(|r| r.name == name).unwrap();
        let byte = m.dmub.regs.byte(r).unwrap();
        let cntl = m.dmub.regs.byte(dcn401_regs::dcn_4_1_0::DMCUB_CNTL).unwrap();
        let cntl2 = m.dmub.regs.byte(dcn401_regs::dcn_4_1_0::DMCUB_CNTL2).unwrap();
        m.dmub.vals.insert(cntl, 0x0008_00c6);
        m.dmub.vals.insert(cntl2, 1);
        m.dmub.vals.insert(byte, value);
        let before = m.refused.len();
        assert!(!m.reg_write(cntl, 0x0009_00c6), "{name} {value:#x}: the release was taken");
        assert!(m.refused.len() == before + 1 && m.refused[before].contains(name), "{name}: {:?}", &m.refused[before..]);
    }
}

#[test]
fn a_mailbox_pointer_other_than_zero_is_a_dmub_command_the_fake_refuses() {
    for name in ["DMCUB_INBOX1_RPTR", "DMCUB_OUTBOX1_WPTR", "DMCUB_OUTBOX0_RPTR", "DMCUB_OUTBOX0_WPTR"] {
        let (_rig, _s, mut m) = ready();
        let r = dmubregs::written().into_iter().find(|r| r.name == name).unwrap();
        let byte = m.dmub.regs.byte(r).unwrap();
        assert!(m.reg_write(byte, 0), "{name} 0");
        assert!(!m.reg_write(byte, 4), "{name} 4 was taken");
        assert!(m.refused.last().is_some_and(|x| x.contains("a DMUB command")), "{name}: {:?}", m.refused);
    }
}
