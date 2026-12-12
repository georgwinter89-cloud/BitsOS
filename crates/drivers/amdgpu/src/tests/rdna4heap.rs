//! Wave 45 (MM): the card's VRAM heap on the host (the ktests' checks, `ktests_rdna4heap`), and the chain on the
//! fake card with the scanout's second buffer: every stage's accesses identical to a chain without it, still equal
//! to Linux in every section, and no stage can write it.

use super::rdna4fix::*;
use super::rdna4nb::regs;
use crate::ktests_rdna4heap as k;
use crate::ktests_rdna4heapedge as edge;
use crate::gpucore::psp::Hw;
use crate::rdna4::chainseq;
use crate::rdna4::guard::{Guard, Refusal};
use crate::rdna4::stage::{self, Done, Session, Stage};
use crate::rdna4::vramheap::SCANOUT_B;
use std::vec::Vec;

#[test]
fn the_heap_stays_whole_under_random_use() {
    k::check_model().unwrap();
}

#[test]
fn the_reservations_are_never_handed_out() {
    k::check_reservations().unwrap();
}

#[test]
fn objects_go_where_linux_puts_them() {
    k::check_direction().unwrap();
}

#[test]
fn info_reports_what_was_handed_out() {
    k::check_info().unwrap();
}

#[test]
fn radeonsis_day_one_flags() {
    k::check_flags().unwrap();
}

#[test]
fn a_cleared_object_reads_zero_after_one_flush() {
    k::check_clear().unwrap();
}

#[test]
fn windows_and_slabs_keep_off_the_chains_ranges() {
    k::check_slabs().unwrap();
}

#[test]
fn refused_requests_change_nothing() {
    edge::check_refusals().unwrap();
}

#[test]
fn the_ceiling_opens_only_with_a_region_at_the_top() {
    edge::check_firmware_top().unwrap();
}

#[test]
fn the_vm_reserve_alone_refuses() {
    edge::check_vm_reserve().unwrap();
}

#[test]
fn bar0_must_show_all_of_vram() {
    edge::check_bar0().unwrap();
}

const CHAIN: [Stage; 20] = Stage::CHAIN;

/// The chain on a cold model; `without`: the scanout's second buffer freed right after `gmc` made it.
fn chain(without: bool) -> (Rig, Session, Vec<Done>, crate::rdna4::fakemodel::Model) {
    let rig = Rig::new();
    let mut s = Session::default();
    let (mut done, m) = rig.pass(&mut s, model(), &mut Stick::full(), &CHAIN[..2]);
    if without {
        let b = s.bump.as_mut().unwrap();
        let (h, _) = b.named(SCANOUT_B).unwrap();
        assert!(b.release(h));
    }
    let (rest, m) = rig.pass(&mut s, m, &mut Stick::full(), &CHAIN[2..]);
    done.extend(rest);
    (rig, s, done, m)
}

#[test]
fn the_chain_gets_what_it_got_before_the_second_buffer() {
    let (rig, s, done, m) = chain(false);
    let (_, s0, done0, _) = chain(true);
    let (b, b0) = (s.bump.as_ref().unwrap(), s0.bump.as_ref().unwrap());
    assert_eq!(b.taken, b0.taken);
    assert_eq!(b.given, b0.given);
    assert_eq!(b.kept(), b0.kept());
    for (d, d0) in done.iter().zip(&done0) {
        assert!(d.trail == d0.trail && d.lines == d0.lines, "{:?} differs with the second buffer", d.stage);
    }
    let l = s.layout.clone().unwrap();
    chainseq::equal(&done, &regs(&rig), &l, s.bump.as_ref(), s.mes.kiq, s.sdma.bound).unwrap_or_else(|e| panic!("{e}"));
    // Made by gmc, it stays through the chain and lies outside everything the chain holds; the card never got a
    // byte in it.
    let a1 = b.named(SCANOUT_B).unwrap().1.range.clone();
    assert!(b.objects().len() == 1 && a1.end <= l.vram_bytes / 2);
    let meets = |r: &core::ops::Range<u64>| r.start < a1.end && a1.start < r.end;
    assert!(!b.kept().iter().any(|(_, r)| meets(r)) && !b.taken.iter().any(|(_, r)| meets(r)));
    let mut page = [0u8; 4096];
    for at in (a1.start..a1.end).step_by(4096) {
        m.vram_peek(at, &mut page);
        assert!(page.iter().all(|x| *x == 0), "the card wrote into the second buffer at {at:#x}");
    }
    k::whole(b, "after the chain").unwrap();
}

#[test]
fn no_stage_may_write_the_second_buffer() {
    let (rig, s, _, m) = chain(false);
    let l = s.layout.clone().unwrap();
    let a1 = s.bump.as_ref().unwrap().named(SCANOUT_B).unwrap().1.range.clone();
    let r = regs(&rig);
    for st in Stage::ALL {
        let list = stage::allow(st, &r, Some(&l));
        assert!(!list.mem.iter().any(|x| x.start < l.mc(a1.end) && l.mc(a1.start) < x.end), "{st:?} may write the second buffer");
    }
    let mut guard = Guard::new(m, stage::allow(Stage::Fw, &r, Some(&l)), r.clone());
    assert!(!guard.mem_write(l.mc(a1.start), &[0xff; 8]));
    assert_eq!(guard.refused, [Refusal::Mem { mc: l.mc(a1.start), bytes: 8 }]);
}
