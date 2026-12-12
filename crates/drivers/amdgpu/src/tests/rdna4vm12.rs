//! Wave 45, item VM: a client VM on the fake card after the whole chain. The tables are written by the CPU at MC
//! addresses (`rdna4::vm12`, one HDP flush per change), a ring gives VMID 7 its page-table base, flushes it and maps
//! its PASID as Linux's `gmc_v12_0_emit_flush_gpu_tlb` and `emit_pasid_mapping` do (`rdna4_core::vmid12`), and
//! GFXHUB's walker (`rdna4::fakevm12`) resolves the VMID's addresses through exactly those tables: an SDMA IB in
//! VMID 7 fills a VRAM page through them, and what the tables do not allow is a fault with the VMID and the PASID.

use super::rdna4fix::*;
use super::rdna4nbmodel::n;
use super::rdna4sdma::up;
use super::rdna4sdmafake::push;
use crate::gpucore::psp::Hw;
use crate::rdna4::fakeih::ModelIo;
use crate::rdna4::fakemodel::Model;
use crate::rdna4::fakesdmaeng::Behind;
use crate::rdna4::fakevm12::{Hit, Who, Why};
use crate::rdna4::gart12::{self, FlushRegs};
use crate::rdna4::guard::Mc;
use crate::rdna4::nbregs::NbRegs;
use crate::rdna4::stage::Session;
use crate::rdna4::vm12::{self, Bump, CardVm, HwTables, VmStop};
use amdgpu_fmt::pte12::{BoFlags, Place, uapi};
use amdgpu_fmt::vm12::Backing;
use amdgpu_fmt::walk12::Miss;
use amdgpu_fmt::{sdma as pkt, sdma7 as pkt7};
use core::ops::Range;
use rdna4_core::fault12;
use rdna4_core::hub41::{self, Kind, Layout12};
use rdna4_core::mes12api as api;
use rdna4_core::vmid12::{self, RingOp};
use std::format;
use std::vec::Vec;

const VA: u64 = 0x1_0000_0000;
const RWX: u32 = uapi::PAGE_READABLE | uapi::PAGE_WRITEABLE | uapi::PAGE_EXECUTABLE;
const VRAM: Place = Place::Vram { bus_cached: false };

struct Card {
    s: Session,
    m: Option<Model>,
    n: NbRegs,
    f: FlushRegs,
    l: Layout12,
    pool: Bump,
    data: Range<u64>,
}

impl Card {
    fn new() -> Card {
        let rig = Rig::new();
        let n = n(&rig);
        let (mut s, m, _) = up(&rig);
        let f = s.flush_regs(&n).unwrap();
        let l = s.nb.gart.as_ref().unwrap().l;
        let bump = s.bump.as_mut().unwrap();
        let tables = bump.take("vm tables", 1 << 20, 1 << 21).unwrap();
        let data = bump.take("vm data", 2 << 20, 2 << 20).unwrap();
        Card { s, m: Some(m), n, f, l, pool: Bump::new(tables), data }
    }

    /// The card at MC addresses, as a stage's guard hands it on.
    fn with<R>(&mut self, go: impl FnOnce(&mut Mc<Model>, &mut Bump, &FlushRegs, Layout12) -> R) -> R {
        let mut card = Mc { hw: self.m.take().unwrap(), base: self.l.vram_start, bytes: self.l.vram_bytes };
        let r = go(&mut card, &mut self.pool, &self.f, self.l);
        self.m = Some(card.hw);
        r
    }

    fn vm<R>(&mut self, go: impl FnOnce(&mut HwTables, &FlushRegs) -> R) -> R {
        self.with(|card, pool, f, l| {
            let mut t = HwTables { hw: card, l, pool, failed: None, writes: 0 };
            go(&mut t, f)
        })
    }

    fn m(&mut self) -> &mut Model {
        self.m.as_mut().unwrap()
    }

    fn dword(&self, r: rdna4_core::regmap::Reg) -> u32 {
        self.n.byte(r).unwrap() / 4
    }

    /// What a ring's packets do with these writes and waits (the frames are item FR's).
    fn ring(&mut self, ops: &[RingOp]) {
        for op in ops {
            let ok = self.ring_as(Who::GFX, op);
            assert!(ok, "{op:?}: {:?}", self.m.as_ref().unwrap().refused);
        }
    }

    /// One of them from ring `who`: whether the card took it.
    fn ring_as(&mut self, who: Who, op: &RingOp) -> bool {
        match *op {
            RingOp::Write { reg, value } => {
                let d = self.dword(reg);
                self.m().vm_ring_write(who, d, value) == Some(true)
            }
            RingOp::Wait { reg, value, mask } => {
                let d = self.dword(reg);
                self.m().vm_ring_read(d).is_some_and(|v| v & mask == value)
            }
            RingOp::WriteWait { req, ack, value, mask } => {
                let (rq, ak) = (self.dword(req), self.dword(ack));
                let m = self.m.as_mut().unwrap();
                m.vm_ring_write(who, rq, value) == Some(true) && m.vm_ring_read(ak).is_some_and(|v| v & mask == mask)
            }
        }
    }

    /// A job's start on a GFXHUB ring with engine 0: VMID 7's flush and PASID 2.
    fn job(&mut self, vm: &CardVm) {
        self.ring(&vmid12::ring_vm_flush(&hub41::GC, 7, vm.pd_addr(), 0));
        self.ring(&[vmid12::pasid_mapping(Kind::Gc, 7, vm.pasid)]);
    }

    fn vram(&mut self, off: u64, len: usize) -> Vec<u8> {
        let mut b = std::vec![0u8; len];
        assert!(self.m().mem_read(off, &mut b));
        b
    }
}

fn mapped(c: &mut Card, pages: u64, vm_flags: u32) -> CardVm {
    let data = c.data.start;
    let mut vm = c.vm(|t, f| CardVm::new(t, f, 2)).unwrap();
    c.vm(|t, f| vm.map(t, f, VA, pages << 12, Backing::Vram(std::vec![(data, pages)]), VRAM, BoFlags::default(), vm_flags)).unwrap();
    vm
}

#[test]
fn a_client_vmid_reaches_what_its_tables_map() {
    let mut c = Card::new();
    let flushes = c.m().flushes;
    let vm = mapped(&mut c, 16, RWX);
    assert_eq!(c.m().flushes - flushes, 2, "one HDP flush for the root, one for the map");
    // Before the job's flush no invalidation took a base for the VMID: nothing.
    assert_eq!(c.m().vm_hit(7, VA, false, false), Err(Why::Off));
    c.job(&vm);
    assert_eq!(c.m().gc.vm.base(7), vm.pd_addr());
    assert_eq!(c.m().gc.vm.lut[0][7], 2);
    let data = c.data.start;
    assert_eq!(c.m().vm_hit(7, VA + 0x5123, true, true), Ok(Hit::Mem(Behind::Vram(data + 0x5123))));
    // An SDMA IB in VMID 7 (Linux's INDIRECT_BUFFER with the job's VMID) fills a page through the tables.
    let mut ib = Vec::new();
    pkt7::const_fill(&mut ib, VA + 0x2000, 0xA5A5_A5A5, 256).unwrap();
    let bytes: Vec<u8> = ib.iter().flat_map(|d| d.to_le_bytes()).collect();
    c.with(|card, _, f, l| {
        assert!(card.mem_write(l.mc(data + 0x8000), &bytes));
        gart12::flush_hdp(card, f).unwrap();
    });
    let mut ring = Vec::new();
    pkt::indirect(&mut ring, 7, VA + 0x8000, ib.len() as u32, 0).unwrap();
    assert!(push(c.m.as_mut().unwrap(), c.s.sdma.up.as_ref().unwrap(), 0, &ring));
    assert!(c.m().sdma.e[0].halted.is_none(), "{:?}", c.m().sdma.e[0].halted);
    assert_eq!(c.vram(data + 0x2000, 256), std::vec![0xA5u8; 256]);
    assert!(c.m().refused.is_empty(), "{:?}", c.m().refused);
}

#[test]
fn a_miss_is_a_fault_with_the_vmid_and_the_pasid_of_the_ih_table() {
    let mut c = Card::new();
    let vm = mapped(&mut c, 4, uapi::PAGE_READABLE);
    c.job(&vm);
    // Unmapped, read-only written, no-exec fetched, past the range.
    assert_eq!(c.m().vm_hit(7, VA + (4 << 12), false, false), Err(Why::Miss(Miss::InvalidPte(3))));
    assert_eq!(c.m().vm_hit(7, VA, true, false), Err(Why::NotWriteable));
    assert_eq!(c.m().vm_hit(7, VA, false, true), Err(Why::NotExecutable));
    assert_eq!(c.m().vm_hit(7, 1 << 48, false, false), Err(Why::Range));
    assert!(matches!(c.m().vm_hit(7, VA, false, false), Ok(Hit::Mem(_))));
    // An SDMA IB in VMID 7 that writes to a read-only page: the engine stops, GFXHUB raises the fault with VMID 7
    // and the IH entry carries the PASID the ring mapped; the IH's reader says it.
    let mut ring = Vec::new();
    let mut ib = Vec::new();
    pkt::write_linear(&mut ib, VA + 0x10, &[0x1234_5678]).unwrap();
    let bytes: Vec<u8> = ib.iter().flat_map(|d| d.to_le_bytes()).collect();
    let data = c.data.start;
    c.with(|card, _, f, l| {
        assert!(card.mem_write(l.mc(data + 0x3000), &bytes));
        gart12::flush_hdp(card, f).unwrap();
    });
    pkt::indirect(&mut ring, 7, VA + 0x3000, ib.len() as u32, 0).unwrap();
    assert!(push(c.m.as_mut().unwrap(), c.s.sdma.up.as_ref().unwrap(), 0, &ring));
    assert!(c.m().sdma.e[0].halted.as_ref().is_some_and(|h| h.contains("vmid: 7")), "{:?}", c.m().sdma.e[0].halted);
    let ih = c.s.nb.ih.as_mut().unwrap();
    let sys = ih.place.sys;
    ih.reader.process(&mut ModelIo { m: c.m.as_mut().unwrap(), sys });
    let f = ih.reader.faults.last.unwrap();
    assert_eq!((f.vmid, f.pasid, f.addr), (7, 2, VA));
    assert!(format!("{f}").contains("(vmid 7, pasid 2): SDMA0 (client id 0xd) tried to write"), "{f}");
    // MMHUB's faults carry MMHUB's table's PASID (no walker of VCN's is modelled: the card's raise).
    let lut = c.dword(vmid12::lut_reg(Kind::Mm, 3));
    assert_eq!(c.m().vm_ring_write(Who::Mm(0), lut, 9), Some(true));
    let status = fault12::st::VMID.put(fault12::st::CID.put(0, 18), 3);
    c.m().raise_fault(Kind::Mm, 0x7000, status, false).unwrap();
    let ih = c.s.nb.ih.as_mut().unwrap();
    ih.reader.process(&mut ModelIo { m: c.m.as_mut().unwrap(), sys });
    let f = ih.reader.faults.last.unwrap();
    assert_eq!((f.vmid, f.pasid), (3, 9));
}

#[test]
fn a_change_is_seen_only_after_the_hdp_flush_and_the_vmids_flush() {
    let mut c = Card::new();
    let mut vm = mapped(&mut c, 1, RWX);
    c.job(&vm);
    let data = c.data.start;
    assert_eq!(c.m().vm_hit(7, VA, false, false), Ok(Hit::Mem(Behind::Vram(data))));
    // The page moved to another place: tables written and HDP-flushed, but no flush of VMID 7 yet.
    c.vm(|t, f| vm.unmap(t, f, VA)).unwrap();
    c.vm(|t, f| vm.map(t, f, VA, 4096, Backing::Vram(std::vec![(data + 0x10_0000, 1)]), VRAM, BoFlags::default(), RWX)).unwrap();
    assert_eq!(c.m().vm_hit(7, VA, false, false), Ok(Hit::Mem(Behind::Vram(data))), "the hub's TLB still holds the old page");
    c.job(&vm);
    assert_eq!(c.m().vm_hit(7, VA, false, false), Ok(Hit::Mem(Behind::Vram(data + 0x10_0000))));
    // A table write with no HDP flush: written through the core straight, the walker reads the old entry.
    let l = c.l;
    c.with(|card, pool, _, _| {
        let mut t = HwTables { hw: card, l, pool, failed: None, writes: 0 };
        vm.vm.unmap(&mut t, VA).unwrap();
        assert!(t.writes > 0);
    });
    c.job(&vm);
    assert!(matches!(c.m().vm_hit(7, VA, false, false), Ok(Hit::Mem(_))), "VRAM still holds the entry the CPU overwrote");
    c.with(|card, _, f, _| gart12::flush_hdp(card, f).unwrap());
    c.job(&vm);
    assert_eq!(c.m().vm_hit(7, VA, false, false), Err(Why::Miss(Miss::InvalidPte(3))));
}

#[test]
fn the_cpu_flushes_a_client_vmid_on_both_hubs_by_registers_and_through_mes() {
    let mut c = Card::new();
    let mut out = Vec::new();
    for kind in [Kind::Gc, Kind::Mm] {
        c.with(|card, _, f, _| vm12::flush_vmid_regs(card, f, kind, 7, 0, &mut out)).unwrap();
    }
    assert!(out.is_empty(), "{out:?}");
    assert_eq!((c.m().gc.vm.flushes[0][7], c.m().gc.vm.flushes[1][7]), (1, 1));
    // Through MES (Linux's form once MES runs): the firmware writes the request of VMID 7 and waits for its bit.
    let f = c.f;
    let frames = c.m().mes.frames.len();
    let mut tlb = crate::rdna4::mesflush::tlb(f, &mut c.s.mes);
    let crate::rdna4::mesflush::Tlb::Mes(mes) = &mut tlb else { panic!("MES runs after the chain") };
    let mut card = Mc { hw: c.m.take().unwrap(), base: c.l.vram_start, bytes: c.l.vram_bytes };
    for kind in [Kind::Gc, Kind::Mm] {
        vm12::flush_vmid_mes(&mut card, mes, kind, 7, 0, &mut out).unwrap();
    }
    assert_eq!((mes.sent, mes.unanswered), (2, 0), "{out:?}");
    c.m = Some(card.hw);
    assert!(c.m().mes.frames.len() > frames);
    assert_eq!((c.m().gc.vm.flushes[0][7], c.m().gc.vm.flushes[1][7]), (2, 2));
    // The command is Linux's: VMID 7's request into engine 17, its bit as the mask.
    let (req, ack) = (f.req, f.ack);
    assert_eq!(vm12::mes_command(req, ack, Kind::Mm, 7, 2), api::Misc::WriteWait { reg0: req / 4, reg1: ack / 4, reference: 0x00F8_0080, mask: 0x80 });
    // A request for two VMIDs is none of Linux's.
    let refused = c.with(|card, _, f, _| card.reg_write(f.gc.unwrap().0, 0x00F8_0180));
    assert!(!refused);
}

#[test]
fn the_inv_tlbs_frame_is_the_headers_and_the_backing_follows_bar0() {
    // union MESAPI__INV_TLBS: header, api_status (4 dwords), then inv_sel 0, flush_type, inv_sel_id, hub_id.
    let d = vm12::inv_tlbs_frame(0x1234, 2, Kind::Mm);
    assert_eq!(api::header_fields(d[0]), (api::TYPE_SCHEDULER, api::op::INV_TLBS, api::FRAME_DW as u32));
    assert_eq!((d[5], d[6], d[7], d[9]), (0x1234_0200, 1, 0, 0));
    assert_eq!(vm12::inv_tlbs_frame(5, 0, Kind::Gc)[6], 0);
    // Linux's three conditions (gmc_v12_0.c:352-355): the unified MES, its scheduler pipe ready, version 0x84 on.
    assert!(vm12::pasid_flush_by_mes(true, true, 0x0102_9097) && !vm12::pasid_flush_by_mes(true, true, 0x83));
    assert!(!vm12::pasid_flush_by_mes(false, true, 0x97) && !vm12::pasid_flush_by_mes(true, false, 0x97));
    // A buffer's pages in BAR0 are VRAM at their offset; outside it system pages; both at once is refused.
    let bar0 = amdgpu_fmt::addr::Carveout::new(0x80_0000_0000, 0x40_0000_0000, 16 << 30).unwrap();
    let ram = |p: u64| p < 0x8000_0000 || (0x1_0000_0000..0x8_0000_0000).contains(&p);
    let inside = [0x40_0010_0000, 0x40_0010_1000, 0x40_0020_0000];
    assert_eq!(vm12::backing_of(&bar0, &inside, &ram), Ok(Backing::Vram(std::vec![(0x10_0000, 2), (0x20_0000, 1)])));
    assert_eq!(vm12::backing_of(&bar0, &[0x1000, 0x5000], &ram), Ok(Backing::System(std::vec![0x1000, 0x5000])));
    assert_eq!(vm12::backing_of(&bar0, &[0x1000, 0x40_0000_0000], &ram), Err(VmStop::Mixed));
    // Outside BAR0 only the kernel's own RAM: not an MMIO page under 4 GiB, not BAR1 or another card's window above
    // RAM, not past the card's 44 bits even if the kernel claimed it.
    assert_eq!(vm12::backing_of(&bar0, &[0x1000, 0xFED0_0000], &ram), Err(VmStop::NotOwned(0xFED0_0000)));
    assert_eq!(vm12::backing_of(&bar0, &[0x60_0000_0000], &ram), Err(VmStop::NotOwned(0x60_0000_0000)));
    assert_eq!(vm12::backing_of(&bar0, &[1 << 44], &|_| true), Err(VmStop::NotOwned(1 << 44)));
}

#[test]
fn every_client_context_is_programmed_with_linuxs_values_on_both_hubs() {
    // The trace's sections gc-hub and mmhub (init.txt 9226-9315 and 54-143): each context 1 to 15 read 0x03fffc00 and
    // written 0x03fffc07 (on, depth 3, block size 9), its range 0 to MAX_PFN - 1; `vmid12` names the registers, and
    // the fake's registers after the chain hold exactly these values.
    let mut card = Card::new();
    // The chain flushes VMID 0 only: no stage made a request for a client VMID (stage tests then still stand for
    // the stages, now that the fake takes Linux's client requests).
    assert_eq!(card.m().gc.vm.requests, 0);
    let rig = Rig::new();
    let n = n(&rig);
    for (name, h) in [("gc-hub", &hub41::GC), ("mmhub", &hub41::MM)] {
        let sec = crate::rdna4::linuxseq::section(name).unwrap();
        let written = |dword: u32| {
            sec.lines.iter().rev().find_map(|l| match l.what {
                crate::rdna4::linuxseq::What::Write { dword: d, value, .. } if d == dword => Some(value),
                _ => None,
            })
        };
        let dw = |r| n.byte(r).unwrap() / 4;
        let card = card.m.as_ref().unwrap();
        let kind = if name == "gc-hub" { Kind::Gc } else { Kind::Mm };
        for vmid in 1..16u32 {
            // What the chain left in the fake's registers is what Linux wrote there.
            let (s, e) = vmid12::range_regs(h, vmid);
            let hi = |r| rdna4_core::nbreg::member(r, 1, 1);
            let pair = |lo, h| Some(u64::from(written(dw(h))?) << 32 | u64::from(written(dw(lo))?));
            let (cntl, start, end, base) = card.vm_context(kind, vmid as u8);
            assert_eq!((Some(cntl), Some(start), Some(end), base), (written(dw(vmid12::cntl_reg(h, vmid))), pair(s, hi(s)), pair(e, hi(e)), None), "{name} VMID {vmid}");
        }
        for vmid in 1..16u32 {
            let (s, e) = vmid12::range_regs(h, vmid);
            let hi = |r| rdna4_core::nbreg::member(r, 1, 1);
            assert_eq!(written(dw(vmid12::cntl_reg(h, vmid))), Some(rdna4_core::hubseq::context_n_cntl(0x03FF_FC00)), "{name} VMID {vmid}");
            assert_eq!(rdna4_core::hubseq::context_n_cntl(0x03FF_FC00), 0x03FF_FC07);
            assert_eq!([written(dw(s)), written(dw(hi(s))), written(dw(e)), written(dw(hi(e)))], [Some(0), Some(0), Some(0xFFFF_FFFF), Some(0xF)], "{name} VMID {vmid}");
            // The base of a client VMID is never written by the CPU: rings write it per job.
            let (lo, bhi) = vmid12::base_regs(h, vmid);
            assert_eq!((written(dw(lo)), written(dw(bhi))), (None, None), "{name} VMID {vmid}");
        }
    }
}

/// A pool that hands out the tables it is given, in order, and claims `region` (tests of refused stores).
struct Given {
    tables: Vec<u64>,
    region: Range<u64>,
}

impl vm12::TablePool for Given {
    fn alloc_table(&mut self) -> Option<u64> {
        (!self.tables.is_empty()).then(|| self.tables.remove(0))
    }
    fn free_table(&mut self, _: u64) {}
    fn room(&self) -> usize {
        self.tables.len()
    }
    fn owns(&self, at: u64, bytes: u64) -> bool {
        at >= self.region.start && at + bytes <= self.region.end
    }
}

#[test]
fn a_refused_table_store_stops_the_change() {
    let mut c = Card::new();
    let (data, l, f) = (c.data.start, c.l, c.f);
    for (second, region, why) in [(l.vram_bytes, 0..u64::MAX, "the card refuses a store past its VRAM"), (data + 0x2000, data..data + 0x2000, "a table outside the pool's region")] {
        let mut pool = Given { tables: std::vec![data, data + 0x1000, second, data + 0x3000], region };
        let mut card = Mc { hw: c.m.take().unwrap(), base: l.vram_start, bytes: l.vram_bytes };
        let mut t = HwTables { hw: &mut card, l, pool: &mut pool, failed: None, writes: 0 };
        let mut vm = CardVm::new(&mut t, &f, 2).unwrap();
        let r = vm.map(&mut t, &f, VA, 4096, Backing::Vram(std::vec![(data + 0x10_0000, 1)]), VRAM, BoFlags::default(), RWX);
        assert_eq!(r, Err(VmStop::Store(l.mc(second))), "{why}");
        c.m = Some(card.hw);
    }
}

#[test]
fn a_one_vmid_request_that_is_not_linuxs_is_refused() {
    let mut c = Card::new();
    let (_, req, _) = vmid12::engine_regs(&hub41::GC, 0);
    let (mm_sem, mm_req, _) = vmid12::engine_regs(&hub41::MM, 0);
    let (gc, mm) = (c.dword(req), c.dword(mm_req));
    // MMHUB's request is made under its engine's semaphore (Linux's order), so only its value is refused.
    let sem = c.dword(mm_sem);
    assert_eq!(c.m().vm_ring_read(sem), Some(1));
    let linux = vmid12::inv_req(Kind::Gc, 7, 0);
    // Without one of the L2 invalidations, with a bit Linux never sets, and MMHUB with a flush type of its own
    // (Linux writes MMHUB's legacy type 0 only): one VMID each, none of them Linux's request.
    let pde0 = hub41::f::INVALIDATE_L2_PDE0.put(linux, 0);
    for (reg, v) in [(gc, pde0), (gc, linux | 1 << 31), (mm, hub41::f::FLUSH_TYPE.put(vmid12::inv_req(Kind::Mm, 7, 0), 2))] {
        let before = c.m().refused.len();
        assert_eq!(c.m().vm_ring_write(if reg == mm { Who::Mm(0) } else { Who::GFX }, reg, v), Some(false), "{v:#x}");
        assert_eq!(c.m().refused.len(), before + 1);
    }
    assert_eq!(c.m().gc.vm.flushes[0][7] + c.m().gc.vm.flushes[1][7], 0);
    assert_eq!(c.m().vm_ring_write(Who::GFX, gc, linux), Some(true));
}

#[test]
fn an_mmhub_rings_flush_is_taken_in_linuxs_order_only() {
    // `ring_vm_flush` on MMHUB (gmc_v12_0.c:400-431): the semaphore, the base, the request and its wait, the release.
    let mut c = Card::new();
    let ops = vmid12::ring_vm_flush(&hub41::MM, 3, 0x1234_5000, 0);
    assert!(matches!(ops.first(), Some(RingOp::Wait { .. })) && matches!(ops.last(), Some(RingOp::Write { value: 0, .. })), "{ops:?}");
    // Without the semaphore the request is refused and nothing is flushed; nor can a ring release one it never took.
    let before = c.m().refused.len();
    assert!(!c.ring_as(Who::Mm(0), &ops[3]) && !c.ring_as(Who::Mm(0), &ops[4]));
    assert_eq!((c.m().refused.len(), c.m().gc.vm.flushes[1][3]), (before + 2, 0));
    for op in &ops {
        assert!(c.ring_as(Who::Mm(0), op), "{op:?}: {:?}", c.m().refused);
    }
    // MMHUB's requests are kept in order as GFXHUB's are, and none of them is GFXHUB's.
    let vm = &c.m().gc.vm;
    assert_eq!((&vm.mm_ring_flushes[..], vm.flushes[1][3]), (&[(0u32, 3u8)][..], 1));
    assert!(vm.ring_flushes.is_empty());
    // Released: the next request needs the semaphore again.
    assert!(!c.ring_as(Who::Mm(0), &ops[3]));
}

#[test]
fn a_read_of_a_page_without_readable_faults_as_a_read() {
    let mut c = Card::new();
    let data = c.data.start;
    let mut vm = mapped(&mut c, 4, RWX);
    let wo = VA + (16 << 12);
    c.vm(|t, f| vm.map(t, f, wo, 4096, Backing::Vram(std::vec![(data + (16 << 12), 1)]), VRAM, BoFlags::default(), uapi::PAGE_WRITEABLE)).unwrap();
    c.job(&vm);
    assert_eq!(c.m().vm_hit(7, wo, false, false), Err(Why::NotReadable));
    assert!(matches!(c.m().vm_hit(7, wo, true, false), Ok(Hit::Mem(_))));
    // An SDMA copy out of it in VMID 7: the engine stops and the IH's line says VMID 7 read there.
    let mut ib = Vec::new();
    pkt7::copy_linear(&mut ib, wo, VA + 0x1000, 64).unwrap();
    let bytes: Vec<u8> = ib.iter().flat_map(|d| d.to_le_bytes()).collect();
    c.with(|card, _, f, l| {
        assert!(card.mem_write(l.mc(data + 0x3000), &bytes));
        gart12::flush_hdp(card, f).unwrap();
    });
    let mut ring = Vec::new();
    pkt::indirect(&mut ring, 7, VA + 0x3000, ib.len() as u32, 0).unwrap();
    assert!(push(c.m.as_mut().unwrap(), c.s.sdma.up.as_ref().unwrap(), 0, &ring));
    assert!(c.m().sdma.e[0].halted.as_ref().is_some_and(|h| h.contains("vmid: 7")), "{:?}", c.m().sdma.e[0].halted);
    let ih = c.s.nb.ih.as_mut().unwrap();
    let sys = ih.place.sys;
    ih.reader.process(&mut ModelIo { m: c.m.as_mut().unwrap(), sys });
    let f = ih.reader.faults.last.unwrap();
    assert_eq!((f.vmid, f.pasid, f.addr), (7, 2, wo));
    assert!(format!("{f}").contains("tried to read"), "{f}");
}

#[test]
fn a_link_the_hub_walked_holds_until_the_vmids_flush() {
    let mut c = Card::new();
    let data = c.data.start;
    let mut vm = mapped(&mut c, 1, RWX);
    c.job(&vm);
    // A walk caches the three links down to the page table.
    assert_eq!(c.m().vm_hit(7, VA + 0x5000, false, false), Err(Why::Miss(Miss::InvalidPte(3))));
    assert_eq!(c.m().gc.vm.cached_links(), 3);
    // The page goes and a 2 MiB block takes its place: a PDB0 leaf where the link to the page table was. Without
    // the VMID's flush the hub still goes through the old link into the old table.
    c.vm(|t, f| vm.unmap(t, f, VA)).unwrap();
    let ch = c.vm(|t, f| vm.map(t, f, VA, 2 << 20, Backing::Vram(std::vec![(data, 512)]), VRAM, BoFlags::default(), RWX)).unwrap();
    assert!(ch.needs_flush);
    assert_eq!(c.m().vm_hit(7, VA + 0x5000, false, false), Err(Why::Miss(Miss::InvalidPte(3))));
    // The bug `reclaim` exists against: the old table given back before the flush and used again elsewhere. The
    // hub then reads the other mapping's entry through the stale link, and the fake shows it.
    let seq = vm.vm.tlb_seq();
    assert_eq!(c.vm(|t, _| vm.vm.reclaim(t, seq)), 1);
    let other = VA + (2 << 20) + 0x5000;
    c.vm(|t, f| vm.map(t, f, other, 4096, Backing::Vram(std::vec![(data + 0x7000, 1)]), VRAM, BoFlags::default(), RWX)).unwrap();
    assert_eq!(c.m().vm_hit(7, VA + 0x5000, false, false), Ok(Hit::Mem(Behind::Vram(data + 0x7000))), "the reused table, walked through the old link");
    // The VMID's flush empties both caches: the block's own page.
    c.job(&vm);
    assert_eq!(c.m().gc.vm.cached_links(), 0);
    assert_eq!(c.m().vm_hit(7, VA + 0x5000, false, false), Ok(Hit::Mem(Behind::Vram(data + 0x5000))));
}
