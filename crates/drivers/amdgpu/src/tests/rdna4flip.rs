//! Wave 46 (DF): the RX 9070 XT's flip sequence against kwin's (`linuxseq/dcn/flip.txt`, 100.0088 s) on the fake
//! engine (`fakeflip`): every access of one flip, reads and writes, register, value and order, equals the fixture's
//! for its two HUBPs, and for the firmware's one HUBP equals it without HUBP1's lines; the flip's write list is
//! exactly flip.txt's writes; a register outside the lists is refused before it reaches the card; and DF's own
//! files hold no write but the guard's.

use crate::attach::Pipe;
use crate::flip::{FlipError, Rw, Seq, Types};
use crate::rdna4::dcnflip::Dcn401;
use crate::rdna4::dcnflipbus::Listed;
use crate::rdna4::dcnflipmap::FlipMap;
use crate::rdna4::dcnmap::{DcnMap, inst as i};
use crate::rdna4::fakeflip::{Access, FlipEngine, flip_lines, flip_writes, hubp_of};
use crate::rdna4::fakeflippair::{FROM, TIMING, TO, dcn_map, disc, fixture, fixture_log};
use crate::rdna4::policy;
use alloc::collections::BTreeSet;
use alloc::sync::Arc;
use dcn401_regs::dcn_4_1_0 as d;
use std::format;
use std::string::String;
use std::vec::Vec;

fn map() -> DcnMap {
    dcn_map(&disc().unwrap()).unwrap()
}

fn fmap() -> FlipMap {
    FlipMap::new(&map()).expect("the flip's registers have their places")
}

const TWO: [bool; 4] = [true, true, false, false];
const ONE: [bool; 4] = [true, false, false, false];

fn pipes(hubps: [bool; 4]) -> Vec<Pipe> {
    (0..4).filter(|p| hubps[*p]).map(|p| Pipe { hubp: p as u8, otg: 0, flip_type: 0, address: FROM }).collect()
}

/// One order to `TO` and the first landing check after it, as kwin's commit does it.
fn flip_once(hubps: [bool; 4]) -> (Arc<FlipEngine>, Listed<Arc<FlipEngine>>) {
    let m = fmap();
    let e = fixture(m, hubps);
    let bus = Listed::new(e.clone(), m.lists(0, hubps));
    let seq = Dcn401 { map: m };
    let o = seq.order(&bus, &pipes(hubps), TO, Types::Vsync).expect("the flip is ordered");
    assert!(o.lock_seen);
    assert_eq!(seq.landed(&bus, &pipes(hubps), TO), Ok(false), "pending until the vblank");
    (e, bus)
}

fn diff(got: &[Access], want: &[Access]) -> String {
    let at = got.iter().zip(want).position(|(a, b)| a != b).unwrap_or(got.len().min(want.len()));
    format!("first difference at access {at}: got {:x?}, flip.txt {:x?} ({} accesses against {})", got.get(at), want.get(at), got.len(), want.len())
}

/// kwin's flip of two HUBPs (ODM 2:1), every access as flip.txt holds it: the lock, GSL off on both, each HUBP's
/// flip registers and address, the unlock, the trigger, then HUBP0's pending check (pending: no more is read).
#[test]
fn the_flip_writes_equal_flip_txt() {
    let (e, bus) = flip_once(TWO);
    let (got, want) = (e.log(), fixture_log(TWO));
    assert_eq!(want.len(), 37, "flip.txt's accesses");
    assert!(got == want, "{}", diff(&got, &want));
    assert_eq!((bus.refused(), e.refused().len(), e.triggers()), (0, 0, 1));
}

/// The firmware's mode lights one HUBP (one OPP): flip.txt without HUBP1's lines.
#[test]
fn the_firmwares_flip_is_flip_txt_without_hubp1() {
    let (e, _) = flip_once(ONE);
    let (got, want) = (e.log(), fixture_log(ONE));
    assert_eq!(want.len(), 37 - 14, "flip.txt's accesses less HUBP1's");
    assert!(got == want, "{}", diff(&got, &want));
}

/// The flip lands at the next vblank on every HUBP: PENDING clear, the in-use address the new one.
#[test]
fn the_flip_lands_at_the_vblank() {
    let (e, bus) = flip_once(TWO);
    let seq = Dcn401 { map: fmap() };
    e.advance(TIMING.period_ns());
    assert_eq!(seq.landed(&bus, &pipes(TWO), TO), Ok(true));
    let m = fmap();
    for p in 0..2 {
        let (lo, hi) = (e.read(m.hubp[p].inuse), e.read(m.hubp[p].inuse_high));
        assert_eq!((u64::from(hi) << 32 | u64::from(lo), e.read(m.hubp[p].flip) & 0x100), (TO, 0), "HUBP{p}");
    }
}

/// The flip's write list is flip.txt's writes, register for register (a new write fails here); its reads hold every
/// register flip.txt reads; each name of the fixture is the register the map places at its dword.
#[test]
fn the_lists_are_flip_txts_writes() {
    let (m, dm) = (fmap(), map());
    for hubps in [ONE, TWO] {
        let l = m.lists(0, hubps);
        assert_eq!(l.writes.iter().copied().collect::<BTreeSet<_>>(), flip_writes(hubps), "{hubps:?}");
        for line in flip_lines().filter(|l| !l.write && hubp_of(l.name).is_none_or(|p| hubps[p])) {
            assert!(l.reads.binary_search(&line.byte).is_ok(), "{} is not on the read list", line.name);
        }
    }
    for line in flip_lines() {
        let r = dcn401_regs::by_name("dcn_4_1_0", line.name).unwrap_or_else(|| panic!("{}", line.name));
        assert_eq!(dm.byte(r), Some(line.byte), "{}", line.name);
    }
    // Another OTG and HUBP are placed by their own instances, never by a stride.
    let l = m.lists(1, [false, false, true, false]);
    for r in [d::OTG1_OTG_MASTER_UPDATE_LOCK, d::OTG1_OTG_TRIGA_MANUAL_TRIG, d::HUBPREQ2_DCSURF_PRIMARY_SURFACE_ADDRESS] {
        assert!(l.writes.contains(&dm.byte(r).unwrap()), "{}", r.name);
    }
    assert_eq!(l.writes.len(), 3 + 6);
}

/// Every register outside the lists is refused and counted before anything reaches the card: the OTG's control,
/// the HUBP's control and viewport, the CRC's control, the HDP flush, the DMUB's mailbox, an OTG and a HUBP that
/// are not lit; a read outside the read list is refused the same way.
#[test]
fn a_register_outside_the_list_is_refused() {
    let e = fixture(fmap(), ONE);
    let dm = map();
    let bus = Listed::new(e.clone(), fmap().lists(0, ONE));
    let dmub = dm.dword(d::DMCUB_INBOX0_WPTR).unwrap() * 4;
    let mut outside: Vec<u32> = [i::OTG_CONTROL[0], i::HUBP_CNTL[0], i::VIEWPORT[0], d::OTG0_OTG_CRC_CNTL, i::OTG_LOCK[1], i::FLIP_CONTROL[1], i::ADDRESS[1], i::FLIP_CONTROL2[1]]
        .iter()
        .map(|r| dm.byte(*r).unwrap())
        .collect();
    outside.extend([0x7f000, dmub]);
    for (n, b) in outside.iter().enumerate() {
        assert!(bus.write(*b, 1, 0).is_err(), "{b:#x} was written");
        assert_eq!(bus.refused(), n as u32 + 1);
    }
    let reads_before = bus.refused();
    assert_eq!(crate::attach::Regs::read(&bus, dm.byte(i::OTG_CONTROL[0]).unwrap()), None);
    assert_eq!(bus.refused(), reads_before + 1);
    assert!(e.log().is_empty() && e.refused().is_empty(), "the card saw {:x?}", e.log());
    // A write the card does not take inside an order: nothing after it goes out, the lock is released, no trigger.
    let e = fixture(fmap(), ONE);
    e.set_refuse(Some(fmap().hubp[0].addr));
    let bus = Listed::new(e.clone(), fmap().lists(0, ONE));
    let r = Dcn401 { map: fmap() }.order(&bus, &pipes(ONE), TO, Types::Vsync);
    assert_eq!(r, Err(FlipError::Write(fmap().hubp[0].addr)));
    assert_eq!(e.log().last(), Some(&Access::W(fmap().otg[0].lock, 0)), "the unlock is the last access");
    assert_eq!(e.triggers(), 0);
}

/// DF's own files write registers only through the guard (`Listed`, the one `write32` call), and hold no `unsafe`;
/// the take-over's files are held to their own proof (`rdna4dcn::nothing_in_the_item_writes`).
#[test]
fn only_the_guard_writes() {
    for (file, text, writes) in [
        ("rdna4/dcnflip.rs", include_str!("../rdna4/dcnflip.rs"), 0),
        ("rdna4/dcnflipmap.rs", include_str!("../rdna4/dcnflipmap.rs"), 0),
        ("rdna4/dcnflipbus.rs", include_str!("../rdna4/dcnflipbus.rs"), 1),
        ("rdna4/dcnscan.rs", include_str!("../rdna4/dcnscan.rs"), 0),
        ("rdna4/cardflip.rs", include_str!("../rdna4/cardflip.rs"), 0),
        ("rdna4/fakeflip.rs", include_str!("../rdna4/fakeflip.rs"), 0),
        ("scanflip.rs", include_str!("../scanflip.rs"), 0),
    ] {
        let code: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        let mut calls = 0;
        for call in policy::FORBIDDEN_CALLS {
            for lead in [".", "::"] {
                calls += code.matches(&format!("{lead}{call}(")).count();
            }
        }
        assert_eq!(calls, writes, "{file}");
        assert!(!code.contains("unsafe"), "{file}");
    }
}
