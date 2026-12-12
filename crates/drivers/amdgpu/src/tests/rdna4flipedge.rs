//! Wave 46 (DF): the RX 9070 XT's flip sequence at its edges, on the fake engine (`fakeflip`): each REG_UPDATE writes
//! back what the card holds with its one field changed, whatever the card holds; landing needs the in-use address,
//! both halves, not only PENDING clear; an all-ones read, a refused lock, LOCK_SEL or unlock each stop the order with
//! the OTG unlocked where it was locked and no trigger; a lock status that never or only late sets is reported and
//! the flip goes on; an address of 0 writes no surface register; an immediate type is refused before any access.

use crate::attach::Pipe;
use crate::flip::{FlipError, Seq, Types};
use crate::rdna4::dcnflip::Dcn401;
use crate::rdna4::dcnflipbus::Listed;
use crate::rdna4::dcnflipmap::FlipMap;
use crate::rdna4::dcnscan::VramFb;
use crate::rdna4::fakeflip::{Access, FlipEngine, RamVram};
use crate::rdna4::fakeflippair::{self as fp, FROM, TIMING, TO, dcn_map, disc, fixture};
use crate::rdna4::vramio::Vram;
use alloc::sync::Arc;
use dcn401_regs::Field;
use dcn401_regs::dcn_4_1_0::f;
use gopfb::FbTarget;
use std::vec::Vec;

const ONE: [bool; 4] = [true, false, false, false];

fn fmap() -> FlipMap {
    FlipMap::new(&dcn_map(&disc().unwrap()).unwrap()).unwrap()
}

fn pipes(flip_type: u8) -> Vec<Pipe> {
    std::vec![Pipe { hubp: 0, otg: 0, flip_type, address: FROM }]
}

struct Rig {
    m: FlipMap,
    e: Arc<FlipEngine>,
    bus: Listed<Arc<FlipEngine>>,
    seq: Dcn401,
}

fn rig() -> Rig {
    let m = fmap();
    let e = fixture(m, ONE);
    Rig { m, bus: Listed::new(e.clone(), m.lists(0, ONE)), seq: Dcn401 { map: m }, e }
}

impl Rig {
    fn order(&self, addr: u64) -> Result<crate::flip::Ordered, FlipError> {
        self.seq.order(&self.bus, &pipes(0), addr, Types::Vsync)
    }
    fn landed(&self) -> Result<bool, FlipError> {
        self.seq.landed(&self.bus, &pipes(0), TO)
    }
    /// The accesses after the first one to `b`.
    fn after(&self, b: u32) -> Vec<Access> {
        let log = self.e.log();
        let at = log.iter().position(|a| matches!(a, Access::R(x, _) | Access::W(x, _) if *x == b)).expect("the register was accessed");
        log[at + 1..].to_vec()
    }
}

/// Every read-modify-write of the order on a card whose flip registers hold other values than kwin's (every field
/// the flip names set, the status bits too): each write is the value just read with only its named field changed.
#[test]
fn each_update_changes_only_its_field() {
    let r = rig();
    let (o, h) = (r.m.otg[0], r.m.hubp[0]);
    for b in [o.control2, h.flip2, h.flip, h.vmid, h.surface] {
        r.e.set(b, 0x7fff_ffff);
    }
    r.order(TO).unwrap();
    let log = r.e.log();
    let pairs: Vec<(u32, u32, u32)> = log
        .windows(2)
        .filter_map(|w| match (w[0], w[1]) {
            (Access::R(a, old), Access::W(b, new)) if a == b => Some((a, old, new)),
            _ => None,
        })
        .collect();
    let want: [(u32, Field); 7] = [
        (o.control2, f::OTG0_OTG_GLOBAL_CONTROL2__OTG_MASTER_UPDATE_LOCK_SEL),
        (h.flip2, f::HUBPREQ0_DCSURF_FLIP_CONTROL2__SURFACE_GSL_ENABLE),
        (h.flip, f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_TYPE),
        (h.vmid, f::HUBPREQ0_VMID_SETTINGS_0__VMID),
        (h.flip, f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_MODE_FOR_STEREOSYNC),
        (h.flip, f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_IN_STEREOSYNC),
        (h.surface, f::HUBPREQ0_DCSURF_SURFACE_CONTROL__PRIMARY_SURFACE_TMZ),
    ];
    assert_eq!(pairs.len(), want.len(), "{pairs:x?}");
    for ((b, old, new), (wb, field)) in pairs.iter().zip(want) {
        assert_eq!(*b, wb);
        assert_ne!(field.get(*old), 0, "{b:#x}: the seed sets the field");
        assert_eq!(*new, field.put(*old, 0), "{b:#x}: {old:#x} -> {new:#x}");
    }
    // FLIP_CONTROL's lock status was read set and went back as read.
    let lock_status = f::HUBPREQ0_DCSURF_FLIP_CONTROL__HUBPREQ_MASTER_UPDATE_LOCK_STATUS;
    assert!(pairs.iter().filter(|p| p.0 == h.flip).all(|p| lock_status.get(p.2) == 1), "{pairs:x?}");
}

/// PENDING clear is not landed while the in-use address is another, by its low half or by its high half alone.
#[test]
fn landing_needs_the_in_use_address() {
    let r = rig();
    let h = r.m.hubp[0];
    r.order(TO).unwrap();
    r.e.drop_pending(0);
    assert_eq!(r.landed(), Ok(false), "PENDING clear, the in-use address still FROM");
    r.e.set(h.inuse, TO as u32);
    r.e.set(h.inuse_high, (TO >> 32) as u32 + 1);
    assert_eq!(r.landed(), Ok(false), "the high half differs");
    r.e.set(h.inuse_high, (TO >> 32) as u32);
    r.e.set(h.inuse, FROM as u32);
    assert_ne!(FROM as u32, TO as u32);
    assert_eq!(r.landed(), Ok(false), "the low half differs");
    r.e.set(h.inuse, TO as u32);
    assert_eq!(r.landed(), Ok(true));
}

/// A flip register that answers all ones: the order stops at it, the unlock alone follows, no trigger.
#[test]
fn an_all_ones_read_stops_the_order() {
    let r = rig();
    let (o, h) = (r.m.otg[0], r.m.hubp[0]);
    r.e.set(h.vmid, u32::MAX);
    assert_eq!(r.order(TO), Err(FlipError::Read(h.vmid)));
    assert_eq!(r.after(h.vmid), [Access::W(o.lock, 0)]);
    assert_eq!((r.e.triggers(), r.e.locked()), (0, false));
}

/// An unlock that does not go out: an error, and no trigger after it.
#[test]
fn a_failed_unlock_sends_no_trigger() {
    let r = rig();
    let (o, h) = (r.m.otg[0], r.m.hubp[0]);
    r.e.set_refuse_value(Some((o.lock, 0)));
    assert_eq!(r.order(TO), Err(FlipError::Write(o.lock)));
    assert_eq!(r.e.triggers(), 0);
    assert_eq!(r.e.log().last(), Some(&Access::W(h.addr, TO as u32)), "the order ends at the address");
}

/// A lock write, or the LOCK_SEL write before it, that does not go out: the unlock is still sent, no trigger.
#[test]
fn a_failed_lock_is_still_unlocked() {
    let r = rig();
    let o = r.m.otg[0];
    r.e.set_refuse_value(Some((o.lock, 1)));
    assert_eq!(r.order(TO), Err(FlipError::Write(o.lock)));
    assert_eq!(r.e.log().last(), Some(&Access::W(o.lock, 0)), "the unlock follows the failed lock");
    assert_eq!((r.e.triggers(), r.e.locked()), (0, false));
    let r = rig();
    r.e.set_refuse(Some(o.control2));
    assert_eq!(r.order(TO), Err(FlipError::Write(o.control2)));
    assert_eq!(r.after(o.control2), [Access::W(o.lock, 0)]);
    assert_eq!((r.e.triggers(), r.e.locked()), (0, false));
}

/// The guard's refusal and a write the bus failed are told apart.
#[test]
fn a_refusal_is_not_a_failed_write() {
    let r = rig();
    let h = r.m.hubp[0];
    r.e.set_refuse(Some(h.addr));
    assert_eq!(r.order(TO), Err(FlipError::Write(h.addr)), "the card did not take it");
    assert_eq!(r.bus.refused(), 0);
    let lists = crate::rdna4::dcnflipmap::Lists { writes: r.bus.lists().writes.iter().copied().filter(|b| *b != h.addr).collect(), reads: r.bus.lists().reads.clone() };
    let e = fixture(r.m, ONE);
    let bus = Listed::new(e.clone(), lists);
    assert_eq!(r.seq.order(&bus, &pipes(0), TO, Types::Vsync), Err(FlipError::Refused(h.addr)), "not on the list");
    assert_eq!(bus.refused(), 1);
}

/// UPDATE_LOCK_STATUS that never sets, or sets only after the reads: the order goes on and says so; one that sets
/// within them is seen.
#[test]
fn a_late_lock_status_is_reported_and_the_flip_goes_on() {
    let lock_reads = |r: &Rig| r.e.log().iter().filter(|a| matches!(a, Access::R(b, _) if *b == r.m.otg[0].lock)).count();
    for (grant, seen, reads) in [(None, false, 16), (Some(20), false, 16), (Some(3), true, 4)] {
        let r = rig();
        r.e.set_grant_after(grant);
        let o = r.order(TO).unwrap();
        assert_eq!((o.lock_seen, lock_reads(&r)), (seen, reads), "{grant:?}");
        assert_eq!(r.e.triggers(), 1);
        r.e.advance(TIMING.period_ns());
        assert_eq!(r.landed(), Ok(true), "{grant:?}");
    }
    let p = fp::pair(|_, _| {}).unwrap();
    p.e.set_grant_after(None);
    p.flip_to(7).unwrap();
    assert!(p.shows(p.a1), "the pair flips without the lock status: {:x?}", p.shown());
}

/// `hubp401_program_surface_flip_and_addr` with an address of 0: the flip registers, no surface register.
#[test]
fn an_address_of_zero_writes_no_surface_register() {
    let r = rig();
    let h = r.m.hubp[0];
    r.order(0).unwrap();
    let log = r.e.log();
    assert!(log.iter().all(|a| !matches!(a, Access::R(b, _) | Access::W(b, _) if [h.surface, h.addr_high, h.addr].contains(b))), "{log:x?}");
    assert!(log.contains(&Access::W(r.m.otg[0].trigger, 1)));
}

/// A found immediate type is not put back: refused before any access. A found type of 0 is the vsync order.
#[test]
fn an_immediate_type_is_refused_before_any_access() {
    let r = rig();
    assert_eq!(r.seq.order(&r.bus, &pipes(1), FROM, Types::Found), Err(FlipError::Refused(r.m.hubp[0].flip)));
    assert!(r.e.log().is_empty());
    r.seq.order(&r.bus, &pipes(0), TO, Types::Found).unwrap();
    let found = r.e.log();
    let v = rig();
    v.order(TO).unwrap();
    assert_eq!(found, v.e.log());
}

/// A1's window stops at its end: a copy that would run past it writes nothing, reads nothing, and the VRAM beside
/// it stays as it was.
#[test]
fn a1s_window_stops_at_its_end() {
    let vram = Arc::new(RamVram::new(256, 0x1000));
    let fb = VramFb { vram: vram.clone(), start: 64, len: 128 };
    assert!(fb.write_pixels(120, &[1, 2]), "to the exact end");
    assert!(!fb.write_pixels(124, &[3, 4]), "past the end");
    assert!(!fb.write_bytes(128, &[5]));
    assert!(fb.write_bytes(127, &[6]));
    assert!(!fb.write_bytes(usize::MAX, &[7]));
    let mut px = [0u32; 2];
    assert!(!fb.read_pixels(124, &mut px));
    assert!(fb.read_pixels(120, &mut px) && px == [1, 6 << 24 | 2]);
    let mut all = [0u8; 256];
    assert!(vram.read(0, &mut all));
    assert!(all[..64].iter().chain(&all[192..]).all(|b| *b == 0), "the neighbours were written");
    assert_eq!(fb.window(), Some((0, 0x1000 + 64)));
}
