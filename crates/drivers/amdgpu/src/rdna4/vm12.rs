//! Wave 45, item VM: a client VM of the RX 9070 XT on the card (spec piece 10 beyond VMID 0). The tables are
//! `amdgpu_fmt::vm12`'s, Linux's update line by line; here they are written by the CPU through BAR0 at MC addresses
//! (`Hw::mem_write64`, one 8-byte store each) and every change ends in one HDP flush, Linux's CPU commit
//! (`amdgpu_vm_cpu_commit`, amdgpu_vm_cpu.c:114-133). Also here: a VMID's TLB flush by the CPU, by registers before
//! MES runs (`gmc_v12_0_flush_vm_hub` with the VMID's bit, gmc_v12_0.c:213-303) and through MES after
//! (`amdgpu_gmc_fw_reg_write_reg_wait` with `1 << vmid`, :315-327), and MES's INV_TLBS frame by PASID
//! (`mes_v12_0_inv_tlbs_pasid`, mes_v12_0.c:1183-1208).
//!
//! Seams for the items that join this one: tables come from a `TablePool` (MM's VRAM heap); the writes go through
//! the `Hw` the caller hands in (RT's kept BAR0 mapping); the job half (wave 46) takes VMIDs from
//! `amdgpu_fmt::ids12` and the ring's writes from `rdna4_core::vmid12`. The real caller is the card's runtime:
//! `cardrt::make` (on the boot, from `livecardboot::LiveSteps::runtime`) builds `vmhub::CardVms`, whose VMs are
//! `CardVm`s over its table heap. Two guards still wait for callers beyond the backend's (`backing_of`,
//! `HwTables`; plan/CONTRACTS.md section 7a).

use super::gart12::{FlushRegs, flush_hdp};
use super::host::Card;
use super::mesflush::MesTlb;
use super::mesring::said;
use crate::gpucore::psp::{self, Cond, Hw, LINUX_POLLS, PspError};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use amdgpu_fmt::addr::Carveout;
use amdgpu_fmt::pte12::{BoFlags, Place};
use amdgpu_fmt::vm12::{Backing, Change, Tables12, Vm12, VmError12};
use rdna4_core::hub41::{self, Kind, Layout12};
use rdna4_core::mes12api::{self as api, Misc};
use rdna4_core::vmid12;

/// Where a VM's 4 KiB tables come from: VRAM offsets, page aligned (MM's heap through `vmpool::HeapPool`; `Bump`
/// below for the rungs and the tests).
pub trait TablePool {
    fn alloc_table(&mut self) -> Option<u64>;
    fn free_table(&mut self, offset: u64);
    /// Tables this VM may still take.
    fn room(&self) -> usize;
    /// Whether `bytes` at the VRAM offset `at` lie inside one table the pool handed out and has not had back:
    /// `HwTables` stores nothing anywhere else (MM's table pages lie in several slabs, so no one range says it).
    fn owns(&self, at: u64, bytes: u64) -> bool;
}

/// A pool over one VRAM range, freed tables first (tests and the fake card).
pub struct Bump {
    pub range: core::ops::Range<u64>,
    next: u64,
    free: Vec<u64>,
}

impl Bump {
    pub fn new(range: core::ops::Range<u64>) -> Bump {
        Bump { next: range.start.next_multiple_of(4096), range, free: Vec::new() }
    }
}

impl TablePool for Bump {
    fn alloc_table(&mut self) -> Option<u64> {
        if let Some(t) = self.free.pop() {
            return Some(t);
        }
        (self.next + 4096 <= self.range.end).then(|| {
            self.next += 4096;
            self.next - 4096
        })
    }
    fn free_table(&mut self, offset: u64) {
        self.free.push(offset);
    }
    fn room(&self) -> usize {
        self.free.len() + ((self.range.end.saturating_sub(self.next)) / 4096) as usize
    }
    fn owns(&self, at: u64, bytes: u64) -> bool {
        at >= self.range.start && at.checked_add(bytes).is_some_and(|e| e <= self.range.end)
    }
}

/// `Tables12` over the card: entries as 8-byte stores at the table's MC address.
pub struct HwTables<'a> {
    pub hw: &'a mut dyn Hw,
    pub l: Layout12,
    pub pool: &'a mut dyn TablePool,
    /// The first table entry a store refused (its MC address): the change is then not on the card.
    pub failed: Option<u64>,
    pub writes: u64,
}

impl Tables12 for HwTables<'_> {
    fn alloc(&mut self) -> Option<u64> {
        self.pool.alloc_table()
    }
    fn free(&mut self, table: u64) {
        self.pool.free_table(table);
    }
    fn write(&mut self, table: u64, index: usize, value: u64) {
        let at = table.saturating_add(index as u64 * 8);
        let mc = self.l.mc(at);
        self.writes += 1;
        // A store outside the pool's tables is not made: it would land in memory the VM does not own.
        let inside = self.pool.owns(at, 8);
        if (!inside || !self.hw.mem_write64(mc, value)) && self.failed.is_none() {
            self.failed = Some(mc);
        }
    }
}

/// Why a VM change did not reach the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VmStop {
    Vm(VmError12),
    /// A table entry could not be stored at this MC address: the card's tables and the VM's view differ from
    /// here, so the VM is destroyed, not changed again.
    Store(u64),
    /// The HDP flush after the change.
    Reg(PspError),
    /// A page lies neither wholly in BAR0 (VRAM) nor wholly outside it (system).
    Mixed,
    /// A system page that is not RAM the kernel handed out for this buffer (MMIO, another device's BAR, a bridge
    /// window, a hole), or past the card's 44 bits: the card would reach it by DMA.
    NotOwned(u64),
}

/// The memory behind a buffer's pages as the card's PTEs name it: pages inside BAR0 are VRAM, named by their
/// VRAM offset (the BAR's `contains_phys`; Linux's `vram_base_offset` + offset, which is the offset on this card),
/// any other page a system page by its DMA address (no IOMMU: the physical address, `policy`'s survey). A system
/// page must be one of the kernel's own frames (`owned`: the page allocator's, for the buffer's GEM object; wave 46's
/// backend hands it in) and within the card's reach; anything else is refused before a PTE could name it.
pub fn backing_of(bar0: &Carveout, pages: &[u64], owned: &dyn Fn(u64) -> bool) -> Result<Backing, VmStop> {
    let inside = |p: u64| bar0.contains_phys(p, 4096);
    if pages.iter().all(|&p| !inside(p)) {
        if let Some(&p) = pages.iter().find(|&&p| !owned(p) || !super::policy::dma_reachable(p, 4096)) {
            return Err(VmStop::NotOwned(p));
        }
        return Ok(Backing::System(pages.to_vec()));
    }
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for &p in pages {
        if !inside(p) {
            return Err(VmStop::Mixed);
        }
        let off = p - bar0.phys_base();
        match runs.last_mut() {
            Some((o, n)) if *o + (*n << 12) == off => *n += 1,
            _ => runs.push((off, 1)),
        }
    }
    Ok(Backing::Vram(runs))
}

/// One client VM on the card with its PASID.
pub struct CardVm {
    pub vm: Vm12,
    pub pasid: u32,
}

impl CardVm {
    /// The root, written and flushed.
    pub fn new(t: &mut HwTables, f: &FlushRegs, pasid: u32) -> Result<CardVm, VmStop> {
        let base = t.l.base_offset;
        let vm = Vm12::new(t, base).map_err(VmStop::Vm)?;
        commit(t, f)?;
        Ok(CardVm { vm, pasid })
    }

    /// `pd_addr` for the VMID's page-table base.
    pub fn pd_addr(&self) -> u64 {
        self.vm.pd_addr()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn map(&mut self, t: &mut HwTables, f: &FlushRegs, va: u64, size: u64, backing: Backing, place: Place, bo: BoFlags, vm_flags: u32) -> Result<Change, VmStop> {
        let r = self.vm.map(t, va, size, backing, place, bo, vm_flags);
        commit(t, f)?;
        r.map_err(VmStop::Vm)
    }

    pub fn unmap(&mut self, t: &mut HwTables, f: &FlushRegs, va: u64) -> Result<Change, VmStop> {
        let r = self.vm.unmap(t, va);
        commit(t, f)?;
        r.map_err(VmStop::Vm)
    }

    pub fn clear(&mut self, t: &mut HwTables, f: &FlushRegs, va: u64, size: u64) -> Result<Change, VmStop> {
        let r = self.vm.clear(t, va, size);
        commit(t, f)?;
        r.map_err(VmStop::Vm)
    }
}

/// `amdgpu_vm_cpu_commit`: the stores reach the card before what follows, then one HDP flush, so a walker that
/// reads after the VMID's TLB flush sees every entry. A store that was refused stops here.
pub fn commit(t: &mut HwTables, f: &FlushRegs) -> Result<(), VmStop> {
    if let Some(mc) = t.failed {
        return Err(VmStop::Store(mc));
    }
    t.hw.store_barrier();
    flush_hdp(t.hw, f).map_err(VmStop::Reg)
}

/// Engine 17's request and acknowledge of a hub, and (MMHUB) its semaphore and private invalidation.
fn engine17(f: &FlushRegs, kind: Kind) -> Option<(Option<u32>, u32, u32, Option<u32>)> {
    match kind {
        Kind::Mm => Some((Some(f.sem), f.req, f.ack, Some(f.cid2))),
        Kind::Gc => f.gc.map(|(req, ack)| (None, req, ack, None)),
    }
}

fn wait(hw: &mut dyn Hw, byte: u32, mask: u32, what: &'static str, out: &mut Vec<String>) -> Result<(), PspError> {
    match psp::wait_reads(hw, byte, Cond::Masked { mask, value: mask }, LINUX_POLLS, what) {
        Ok(_) => Ok(()),
        Err(PspError::Timeout { last, .. }) => {
            klog::event!(Error, "gx", "rdna4.vm_flush.timeout", what = what, last = klog::Hex(u64::from(last)); "a wait of a VMID's TLB flush ran out; going on as Linux does");
            out.push(format!("vm flush: the wait for the {what} ran out after {LINUX_POLLS} reads (last {last:#x}); Linux logs it and goes on, so does this"));
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// `gmc_v12_0_flush_gpu_tlb` by registers (before MES runs) for `vmid` on one hub: the HDP flush, the semaphore
/// (MMHUB), the request of `vmid` with `flush_type` on engine 17, the wait for the VMID's bit, the release, MMHUB's
/// private invalidation. GFXHUB before its stage is on returns at once, as Linux's does.
pub fn flush_vmid_regs(hw: &mut dyn Hw, f: &FlushRegs, kind: Kind, vmid: u32, flush_type: u32, out: &mut Vec<String>) -> Result<(), PspError> {
    let Some((sem, req, ack, cid2)) = engine17(f, kind) else { return Ok(()) };
    flush_hdp(hw, f)?;
    if let Some(sem) = sem {
        wait(hw, sem, 1, "semaphore", out)?;
    }
    psp::write(hw, req, vmid12::inv_req(kind, vmid, flush_type))?;
    wait(hw, ack, 1 << vmid, "acknowledge of the VMID", out)?;
    if let Some(sem) = sem {
        psp::write(hw, sem, 0)?;
    }
    if let Some(cid2) = cid2 {
        let v = psp::read(hw, cid2)?;
        psp::write(hw, cid2, v | hub41::RESERVED_CACHE_PRIVATE_INVALIDATION)?;
        psp::read(hw, cid2)?;
    }
    Ok(())
}

/// The one MES command of a VMID's flush on a hub: the request of `vmid` into engine 17, the wait for its bit.
pub fn mes_command(req: u32, ack: u32, kind: Kind, vmid: u32, flush_type: u32) -> Misc {
    Misc::WriteWait { reg0: req / 4, reg1: ack / 4, reference: vmid12::inv_req(kind, vmid, flush_type), mask: 1 << vmid }
}

/// `gmc_v12_0_flush_gpu_tlb` once MES runs, for `vmid` on one hub: the HDP flush and the command. A command MES
/// does not answer is logged and the flush goes on (the function returns nothing in Linux).
pub fn flush_vmid_mes(card: &mut dyn Card, m: &mut MesTlb, kind: Kind, vmid: u32, flush_type: u32, out: &mut Vec<String>) -> Result<(), PspError> {
    let Some((_, req, ack, _)) = engine17(&m.f, kind) else { return Ok(()) };
    flush_hdp(card.hw(), &m.f)?;
    let mut frame = api::misc_frame(mes_command(req, ack, kind, vmid, flush_type));
    m.sent += 1;
    match m.kiq.submit(card, &m.place, m.pool, &mut frame) {
        Ok(s) if s.ok() => {}
        Ok(s) => {
            m.unanswered += 1;
            let line = said(m.kiq.pipe, &frame, s);
            klog::event!(Error, "gx", "rdna4.vm_flush.mes", what = line.as_str(); "MES did not answer a VMID's TLB flush; going on as Linux does");
            out.push(format!("vm flush: {line}; Linux logs it and goes on, so does this"));
        }
        Err(e) => {
            m.unanswered += 1;
            out.push(format!("vm flush: the command to MES could not be written ({e:?}); going on as Linux does"));
        }
    }
    Ok(())
}

/// `union MESAPI__INV_TLBS` (mes_v12_api_def.h:936-957) as `mes_v12_0_inv_tlbs_pasid` fills it: invalidate by PASID
/// (`inv_sel` 0) with `flush_type`, on GFXHUB (hub_id 0) or MMHUB (1), the whole VM (range 0). The status sits
/// right behind the header (`api::at::INV_TLBS_STATUS`).
pub fn inv_tlbs_frame(pasid: u16, flush_type: u8, kind: Kind) -> Vec<u32> {
    let mut d = api::frame(api::op::INV_TLBS);
    d[api::at::INV_TLBS_STATUS + 4] = u32::from(flush_type) << 8 | u32::from(pasid) << 16;
    d[api::at::INV_TLBS_STATUS + 5] = match kind {
        Kind::Gc => 0,
        Kind::Mm => 1,
    };
    d
}

/// Whether Linux flushes a PASID through MES (`gmc_v12_0_flush_gpu_tlb_pasid`, gmc_v12_0.c:352-355): the unified
/// MES (`enable_uni_mes`), its scheduler pipe's ring ready, and a scheduler version of 0x84 or later in its low
/// 12 bits.
pub const fn pasid_flush_by_mes(uni_mes: bool, sched_ready: bool, sched_version: u32) -> bool {
    uni_mes && sched_ready && sched_version & 0xFFF >= 0x84
}
