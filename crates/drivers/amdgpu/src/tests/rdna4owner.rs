//! Wave 45, item RT: the card's kept owner (`rdna4::owner`): made once per card whoever asks how often; Linux's
//! kernel doorbells; the stages' VRAM rules over the write-combined window (`vramio`); the hang flag (`hang`); the
//! IH hooks (`ihhooks`): an entry the reader takes reaches its source's hooks once, with its ring id for the hook
//! to decode, and one the reader does not take (unclaimed, refused, thermal) reaches none.

use super::rdna4fix::*;
use crate::devs::{Device, Family, Key};
use crate::rdna4::fakeih::ModelIo;
use crate::rdna4::fakemodel::Model;
use crate::rdna4::hang::Hang;
use crate::rdna4::ihhooks::{Cached, IvHook, Table};
use crate::rdna4::owner::{self, Slot};
use crate::rdna4::stage::{Session, Stage};
use crate::rdna4::vramio::{self, Vram};
use crate::rdna4::{ringih, sdmaih};
use rdna4_core::ih7::{Iv, Ring};
use rdna4_core::{gc12ring, mes12, sdma7, thm14};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::Arc;
use std::vec::Vec;

#[test]
fn the_owner_is_made_once_per_card_however_often_it_is_asked() {
    struct Mapped;
    static SLOT: Slot<Mapped> = Slot::new("test.owner");
    let maps = Cell::new(0);
    let make = || {
        maps.set(maps.get() + 3);
        Ok(Mapped)
    };
    let card = Key::new(0, 0xa0, 0, 0);
    // The 21 stages, the IH thread's start, the six Reload hooks and ten thermal looks all ask.
    for _ in 0..(21 + 1 + 6 + 10) {
        SLOT.get_or_make(card, make).unwrap();
    }
    assert_eq!(maps.get(), 3, "BAR5, BAR2 and BAR0, each once");
    assert!(core::ptr::eq(SLOT.get(card).unwrap(), SLOT.get_or_make(card, make).unwrap()));
    // Another card has its own. A failed make is kept: every later ask gets its refusal and nothing maps again.
    let other = Key::new(0, 0xa1, 0, 0);
    assert!(SLOT.get(other).is_none());
    assert!(SLOT.get_or_make(other, || Err(std::string::String::from("BAR0: no room"))).is_err() && SLOT.get(other).is_none());
    for _ in 0..10 {
        let again = SLOT.get_or_make(other, make).err().unwrap();
        assert!(again.starts_with("BAR0: no room") && again.contains("not tried again"), "{again}");
    }
    assert_eq!(maps.get(), 3, "a failed card was mapped again");
    assert!(SLOT.get(other).is_none());
    // The kernel's own slot knows no card on the host: nothing maps here.
    assert!(owner::get(card).is_none());
}

#[test]
fn the_second_card_gets_no_owner_before_any_look_at_its_bars() {
    // No PCI function behind either: the display card's owner fails at its BARs, the second card's before them.
    let second = Device::detached(Key::new(0, 0xa3, 0, 0), 1, Family::Rdna4, false);
    assert_eq!(owner::of(second).err().as_deref(), Some(owner::NOT_DISPLAY));
    let shows = Device::detached(Key::new(0, 0xa4, 0, 0), 0, Family::Rdna4, true);
    assert!(owner::of(shows).err().is_some_and(|e| e != owner::NOT_DISPLAY));
}

#[test]
fn the_kernel_doorbells_are_linuxs_three_pages() {
    // 0x321 dwords (max_assignment 0x320, soc24.c:298) plus the paging queue's 0x400, page-aligned, plus MES's page.
    assert_eq!(owner::MAX_ASSIGNMENT, 0x320);
    let size = owner::kernel_doorbell_bytes(owner::MAX_ASSIGNMENT, 256 << 20);
    assert_eq!(size, 3 * 4096);
    // A BAR2 smaller than Linux's assignment caps the assignment's dwords (amdgpu_doorbell_mgr.c:213-215), not the
    // paging queue's page.
    assert_eq!(owner::kernel_doorbell_bytes(owner::MAX_ASSIGNMENT, 0), 2 * 4096);
    // Every doorbell a stage rings so far lies in them (SDMA 0x200, 0x214; the IH 0x2f0, 0x2f2; MES 0x16, 0x18).
    for dw in [0x200u32, 0x214, 0x2f0, 0x2f2, 0x16, 0x18] {
        assert!(owner::rings_within(size as usize, dw, 8), "{dw:#x}");
    }
    // The stages' bound (`StageHw::doorbells`): the last dword fits a 32-bit store, not a 64-bit one; nothing past.
    let last = (size / 4 - 1) as u32;
    assert!(owner::rings_within(size as usize, last, 4) && !owner::rings_within(size as usize, last, 8));
    assert!(!owner::rings_within(size as usize, last + 1, 4) && !owner::rings_within(size as usize, u32::MAX, 8));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ev {
    Store,
    Drain,
    Load,
}

/// VRAM as the card sees it through a write-combined window: a store waits in the CPU's buffer until a drain, and
/// a load (and the card) sees only what was drained. Every store, drain and load in order.
#[derive(Default)]
struct Mem {
    bytes: Mutex<Vec<u8>>,
    pending: Mutex<Vec<(u64, Vec<u8>)>>,
    events: Mutex<Vec<Ev>>,
    stores: Mutex<Vec<(u64, usize)>>,
}

impl Mem {
    fn new(len: usize) -> Mem {
        Mem { bytes: Mutex::new((0..len).map(|i| i as u8).collect()), ..Mem::default() }
    }
    fn ev(&self, e: Ev) {
        self.events.lock().unwrap().push(e);
    }
    fn count(&self, e: Ev) -> usize {
        self.events.lock().unwrap().iter().filter(|x| **x == e).count()
    }
    /// What the card sees once the call returned: nothing may wait in the buffer.
    fn nothing_pending(&self) -> bool {
        self.pending.lock().unwrap().is_empty()
    }
}

impl Vram for Mem {
    fn len(&self) -> u64 {
        self.bytes.lock().unwrap().len() as u64
    }
    fn phys(&self) -> u64 {
        0xa8_0000_0000
    }
    fn read64(&self, off: u64) -> Option<u64> {
        self.ev(Ev::Load);
        let b = self.bytes.lock().unwrap();
        (off % 8 == 0 && off + 8 <= b.len() as u64).then(|| u64::from_le_bytes(b[off as usize..off as usize + 8].try_into().unwrap()))
    }
    fn write64(&self, off: u64, v: u64) -> bool {
        self.write(off, &v.to_le_bytes())
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        self.ev(Ev::Load);
        let b = self.bytes.lock().unwrap();
        out.copy_from_slice(&b[off as usize..off as usize + out.len()]);
        true
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        if off as usize + data.len() > self.bytes.lock().unwrap().len() {
            return false;
        }
        self.ev(Ev::Store);
        self.pending.lock().unwrap().push((off, data.to_vec()));
        self.stores.lock().unwrap().push((off, data.len()));
        true
    }
    fn fill(&self, _off: u64, _len: u64, _value: u64) -> bool {
        false
    }
    fn drain(&self) {
        self.ev(Ev::Drain);
        let mut b = self.bytes.lock().unwrap();
        for (off, data) in self.pending.lock().unwrap().drain(..) {
            b[off as usize..off as usize + data.len()].copy_from_slice(&data);
        }
    }
}

#[test]
fn a_stages_read_is_aligned_loads_between_two_fences() {
    let m = Mem::new(64);
    let mut buf = [0u8; 13];
    assert!(vramio::read(&m, 5, &mut buf));
    assert_eq!(buf.to_vec(), (5u8..18).collect::<Vec<_>>());
    assert_eq!(*m.events.lock().unwrap(), [Ev::Drain, Ev::Load, Ev::Load, Ev::Load, Ev::Drain], "qwords 0, 8, 16; a fence before and after");
    assert!(!vramio::read(&m, 60, &mut [0u8; 5]), "past the window");
    assert!(vramio::read(&m, 64, &mut []), "an empty read at the end");
    // A read sees what an earlier write left in the buffer: its first fence drains it.
    let m = Mem::new(64);
    assert!(m.write(16, &[9; 8]));
    let mut q = [0u8; 8];
    assert!(vramio::read(&m, 16, &mut q) && q == [9; 8], "{q:?}");
}

/// After `vramio::write`: nothing waits in the buffer, and the last store, a drain and the read-back load came in
/// that order (the card sees the bytes before the register write that tells it to look).
fn drained_then_read_back(m: &Mem, what: &str) {
    assert!(m.nothing_pending(), "{what}: a store still waits in the write-combining buffer");
    let ev = m.events.lock().unwrap().clone();
    let last_store = ev.iter().rposition(|e| *e == Ev::Store).unwrap();
    let drain = ev[last_store..].iter().position(|e| *e == Ev::Drain).map(|i| i + last_store);
    let load = drain.and_then(|d| ev[d..].iter().position(|e| *e == Ev::Load).map(|i| i + d));
    assert!(drain.is_some() && load.is_some(), "{what}: not store, drain, load: {ev:?}");
    assert_eq!(*ev.last().unwrap(), Ev::Load, "{what}: {ev:?}");
}

#[test]
fn a_stages_write_keeps_the_dword_rule_and_is_drained_and_read_back() {
    // Whole dwords: no tail, no read before the stores.
    let m = Mem::new(64);
    assert!(vramio::write(&m, 16, &[1, 2, 3, 4, 5, 6, 7, 8]));
    assert_eq!(*m.events.lock().unwrap(), [Ev::Store, Ev::Drain, Ev::Load]);
    drained_then_read_back(&m, "whole dwords");
    assert_eq!(&m.bytes.lock().unwrap()[16..24], &[1, 2, 3, 4, 5, 6, 7, 8]);
    // A tail: the full dword, then the tail padded with what lay there (bytes 14 and 15 stay).
    let m = Mem::new(64);
    assert!(vramio::write(&m, 8, &[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]));
    drained_then_read_back(&m, "a tail");
    assert_eq!(&m.bytes.lock().unwrap()[8..16], &[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 14, 15]);
    assert_eq!(*m.stores.lock().unwrap(), [(8, 4), (12, 4)]);
    assert!(m.count(Ev::Drain) >= 3, "the tail's read drains around it, the write once more");
    assert!(!vramio::write(&m, 6, &[1, 2, 3, 4]), "an unaligned start, as the dword stores refused it");
    assert!(!vramio::write(&m, 62, &[1]), "a tail dword past the window");
    assert_eq!(m.stores.lock().unwrap().len(), 2, "a refused write stores nothing");
}

#[test]
fn a_hang_is_logged_once_and_stays() {
    let h = Hang::new();
    assert!(!h.is_lost());
    assert!(h.lost(0, "a job of the gfx ring did not end in 10 s"));
    assert!(!h.lost(0, "again"), "logged once");
    assert!(h.is_lost());
    assert!(crate::rdna4::hang::ANSWER_LINE.contains("needs a restart"));
    assert!(crate::rdna4::hang::CONSOLE_LINE.contains("neu starten"));
}

/// A hook that records what it got and decodes the ring id as its Linux handler would.
struct Seen {
    name: &'static str,
    got: Mutex<Vec<(u8, u8, u8)>>,
}

impl IvHook for Seen {
    fn name(&self) -> &'static str {
        self.name
    }
    fn take(&self, iv: &Iv, _: Option<&rdna4_core::fault12::Fault>) {
        self.got.lock().unwrap().push((iv.client_id, iv.src_id, iv.ring_id));
    }
}

fn seen(name: &'static str) -> Arc<Seen> {
    Arc::new(Seen { name, got: Mutex::new(Vec::new()) })
}

/// The chain to `pmfw` (the thermal taker armed), the CP's and SDMA's sources registered at the reader.
fn up() -> (Session, Model, u64) {
    let rig = Rig::new();
    let mut s = Session::default();
    let upto = Stage::CHAIN.iter().position(|x| *x == Stage::Pmfw).unwrap() + 1;
    let (_, m) = rig.pass(&mut s, model(), &mut Stick::full(), &Stage::CHAIN[..upto]);
    let ih = s.nb.ih.as_mut().unwrap();
    sdmaih::register(ih);
    ringih::register(ih);
    let sys = ih.place.sys;
    (s, m, sys)
}

#[test]
fn an_entry_the_reader_takes_reaches_its_hooks_once_and_no_other_does() {
    let (mut s, mut m, sys) = up();
    static TABLE: Table = Table::new("test.hooks");
    let card = Key::new(0, 0xa2, 0, 0);
    let (eop, trap, fault, unused) = (seen("fences"), seen("sdma traps"), seen("faults"), seen("display"));
    TABLE.register(card, gc12ring::CLIENT_GRBM_CP, gc12ring::SRC_EOP, eop.clone());
    TABLE.register(card, sdma7::CLIENT_GFX, sdma7::SRC_TRAP, trap.clone());
    TABLE.register(card, 0x12, 0, fault.clone());
    TABLE.register(card, 4, 30, unused.clone());
    let mut cache = Cached::new(card);
    assert!(cache.refresh(&TABLE) && !cache.refresh(&TABLE), "a new copy only after a change");
    assert_eq!(cache.hooks.names().len(), 4);
    let kq = &mes12::KERNEL_QUEUES[1];
    let entries = [
        Iv { client_id: gc12ring::CLIENT_GRBM_CP, src_id: gc12ring::SRC_EOP, ring_id: ringih::ring_id(kq), ..Iv::default() },
        Iv { client_id: sdma7::CLIENT_GFX, src_id: sdma7::SRC_TRAP, ring_id: sdma7::trap_ring_id(1), ..Iv::default() },
        Iv { client_id: 0x12, src_id: 0, ..Iv::default() },
        // A trap of an engine the card does not have: refused by the reader, as Linux's handler refuses it.
        Iv { client_id: sdma7::CLIENT_GFX, src_id: sdma7::SRC_TRAP, ring_id: 0x20, ..Iv::default() },
        // The display's source: no block registered it at the reader, so it stays unclaimed.
        Iv { client_id: 4, src_id: 30, ..Iv::default() },
        // The thermal taker's own.
        Iv { client_id: thm14::CLIENT_THM, src_id: thm14::SRC_L2H, ..Iv::default() },
    ];
    for iv in &entries {
        m.raise(Ring::Ring0, iv).unwrap();
    }
    s.nb.ih.as_mut().unwrap().reader.process_with(&mut ModelIo { m: &mut m, sys }, &mut |iv, f| {
        cache.hooks.take(iv, f);
    });
    assert_eq!(*eop.got.lock().unwrap(), [(gc12ring::CLIENT_GRBM_CP, gc12ring::SRC_EOP, ringih::ring_id(kq))]);
    // The hook decodes the ring id itself: Linux's me, pipe and queue of the kernel queue.
    let r = eop.got.lock().unwrap()[0].2;
    assert_eq!(((r & 0x0c) >> 2, r & 0x03, (r & 0x70) >> 4), (kq.me as u8, kq.pipe as u8, kq.queue as u8));
    assert_eq!(*trap.got.lock().unwrap(), [(sdma7::CLIENT_GFX, sdma7::SRC_TRAP, sdma7::trap_ring_id(1))]);
    assert_eq!(sdma7::trap_of(trap.got.lock().unwrap()[0].2).map(|t| t.0), Some(1));
    assert_eq!(*fault.got.lock().unwrap(), [(0x12, 0, 0)]);
    assert!(unused.got.lock().unwrap().is_empty(), "an unclaimed source reached a hook");
    let reader = &s.nb.ih.as_ref().unwrap().reader;
    assert_eq!(reader.unclaimed.get(&(4, 30)), Some(&1), "unregistered stays unclaimed");
    assert_eq!(reader.thermal.count[0], 1, "the taker got its own");
    // The plain `process` hands nothing on.
    m.raise(Ring::Ring0, &entries[0]).unwrap();
    s.nb.ih.as_mut().unwrap().reader.process(&mut ModelIo { m: &mut m, sys });
    assert_eq!(eop.got.lock().unwrap().len(), 1);
}
