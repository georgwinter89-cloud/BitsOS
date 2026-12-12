//! Wave 45, item VM: the model's GFXHUB for client VMIDs 1 to 15. What a ring writes for a job (Linux's
//! `gmc_v12_0_emit_flush_gpu_tlb` and `emit_pasid_mapping`: the VMID's page-table base, the request on the ring's
//! invalidation engine and its acknowledge, MMHUB's semaphore, the IH's VMID-to-PASID table) is taken here
//! (`vm_ring_write`, `vm_ring_read`, which both engines' buses ask first), and an engine's access in a client VMID
//! goes through GFXHUB's walker over the tables in VRAM (`vm_hit`), the way the card would walk them:
//!
//! - a ring writes only its own hub's registers and asks only its own engine (`vmid12::cp_engine`, `sdma_engine`:
//!   Linux's `amdgpu_gmc_allocate_vm_inv_eng`), never context 0's base nor an engine's acknowledge, which only the
//!   hub sets; anything else is refused (named in `refused`, and the writing engine halts as for an unknown register);
//! - the VMID's context must be on with Linux's depth 3 and block size 9 (`hubseq::context_n_cntl`), the page inside
//!   its start and end; the base the hub walks from is the one written before the VMID's last invalidation request
//!   (taken then), so a ring's frame without its flush reaches nothing, and a new base without one walks the old tree;
//! - the tables are read as VRAM holds them: a CPU write that no HDP flush followed is not there yet;
//! - a translation the walker made stays in the hub's TLB, and every link it passed (a directory entry naming the next
//!   table) in the hub's directory cache, until an invalidation request of that VMID (any engine): a change without
//!   the VMID's flush is not seen, and a table given back and used again before that flush is still walked through
//!   the old link;
//! - an invalid leaf, an invalid link, a write to a page without WRITEABLE, a read without READABLE, the command
//!   processor's fetch from a page without EXECUTABLE, a page past the range: a fault latched in GFXHUB's status
//!   with the VMID and raised to the IH with the PASID the IH's table holds for it (`raise_fault`).
//!
//! MMHUB's walker (VCN and JPEG) is not built: its requests and semaphore are taken and acknowledged, nothing walks.
//! The order Linux's MMHUB flush keeps is held: a ring's request on an MMHUB engine is taken only while that ring
//! holds the engine's semaphore (read 1, `gmc_v12_0_use_invalidate_semaphore`, gmc_v12_0.c:189-194 and :400-431), and
//! the semaphore is released only by its holder (written 0); MMHUB's requests are kept in order (`mm_ring_flushes`)
//! as GFXHUB's are, for the job half's MMHUB rings to be held to `vmid12::ring_vm_flush` as FR's frames are.
//! Which status bits the real hub sets for each kind of miss is in no trace (plan/spec/gpu-rdna4.md section 7,
//! `vm-fault-status`): the model's choice is the one the VMID-0 faults use (`PERMISSION_FAULTS`), with the execute
//! bit for a fetch and MAPPING_ERROR for a page past the range.

use super::fakemodel::Model;
use super::fakesdmaeng::Behind;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::vec::Vec;
use amdgpu_fmt::pte12;
use amdgpu_fmt::store::TableRead;
use amdgpu_fmt::vm12::PTB;
use amdgpu_fmt::walk12::{self, Miss, Translation};
use rdna4_core::fault12::st;
use rdna4_core::hub41::{self, Hub, Kind};
use rdna4_core::{hubseq, vmid12};

/// Which ring writes: the command processor's queue at (me, pipe, queue), SDMA engine `i` (both on GFXHUB), or a
/// ring of MMHUB's (VCN, JPEG: no engine of theirs is modelled) on invalidation engine `e`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Cp { me: u32, pipe: u32, queue: u32 },
    Sdma(u32),
    Mm(u32),
}

impl Who {
    pub fn hub(self) -> Kind {
        match self {
            Who::Mm(_) => Kind::Mm,
            _ => Kind::Gc,
        }
    }

    /// The invalidation engine Linux gave this ring.
    pub fn engine(self) -> Option<u32> {
        match self {
            Who::Cp { me, pipe, queue } => vmid12::cp_engine(me, pipe, queue),
            Who::Sdma(i) => vmid12::sdma_engine(i),
            Who::Mm(e) => Some(e),
        }
    }

    /// gfx_0.0.0's ring, the one VM's tests stand for.
    pub const GFX: Who = Who::Cp { me: 0, pipe: 0, queue: 0 };
}

/// What an access of a client VMID reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Mem(Behind),
    /// A PRT page: reads give zero, writes are dropped.
    Prt,
}

/// A hub register a ring may reach.
#[derive(Clone, Copy, Debug)]
enum RingReg {
    Base { vmid: u32, half: usize },
    Req(u32),
    Ack(u32),
    Sem(u32),
    Lut(u32),
}

/// Why a client access failed, as the status says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Off,
    Range,
    Miss(Miss),
    NotReadable,
    NotWriteable,
    NotExecutable,
}

/// The state of the client VMIDs (`FakeGc::vm`, boxed: the model moves by value through every call).
#[derive(Default)]
pub struct FakeVm {
    /// The page-table base each VMID was given, LO32 and HI32, per hub (GFXHUB, MMHUB).
    base: [[[u32; 2]; 16]; 2],
    /// The base each VMID's last invalidation request took, per hub: the one the walker starts from.
    taken: [[u64; 16]; 2],
    /// The hub's TLB: (VMID, page) to the translation the walker found. A miss is not kept: Linux maps a page
    /// without a flush (`amdgpu_vm_bo_update` flushes on a clear or a move only).
    tlb: BTreeMap<(u8, u64), Result<Translation, Miss>>,
    /// The hub's directory cache (Linux's request empties it with INVALIDATE_L2_PDE0/1/2): (VMID, level, the VA's
    /// bits above that level's span) to the link the walker read there.
    pde: BTreeMap<(u8, usize, u64), u64>,
    /// VRAM bytes the CPU wrote since the last HDP flush (offset, what lay there before).
    stale: Vec<(u64, Vec<u8>)>,
    /// The IH's PASID for each VMID: GFXHUB's table, MMHUB's.
    pub lut: [[u16; 16]; 2],
    /// Acknowledge bits of the last request per hub and engine, and the request taken (it reads back as written:
    /// SDMA 7's one-cycle wait on it, `sdma_v7_0_ring_emit_reg_write_reg_wait`).
    ack: [[u32; 18]; 2],
    req: [[u32; 18]; 2],
    /// Invalidation requests per hub and VMID.
    pub flushes: [[u32; 16]; 2],
    /// GFXHUB's requests a ring made, (engine, VMID), in order.
    pub ring_flushes: Vec<(u32, u8)>,
    /// MMHUB's, the same way.
    pub mm_ring_flushes: Vec<(u32, u8)>,
    /// MMHUB's engines whose semaphore a ring holds.
    sem: [bool; 18],
    /// Every client invalidation request that reached a hub, taken or refused (the stages make none).
    pub requests: u32,
    /// Walks the hub made (TLB misses).
    pub walks: u32,
    /// The last client access that failed: (VMID, address, why).
    pub last: Option<(u8, u64, Why)>,
}

fn hub(kind: Kind) -> &'static Hub {
    hub41::of(kind)
}

fn index(kind: Kind) -> usize {
    match kind {
        Kind::Gc => 0,
        Kind::Mm => 1,
    }
}

/// VRAM as the hub's walker reads it.
struct Seen<'a>(&'a Model);

impl TableRead for Seen<'_> {
    fn read(&self, table: u64, i: usize) -> Option<u64> {
        let at = table.checked_add(i as u64 * 8)?;
        if at + 8 > self.0.vram_bytes() {
            return None;
        }
        let mut b = [0u8; 8];
        self.0.vram_peek(at, &mut b);
        for (s, old) in self.0.gc.vm.stale.iter().rev() {
            let (lo, hi) = (at.max(*s), (at + 8).min(s + old.len() as u64));
            if lo < hi {
                b[(lo - at) as usize..(hi - at) as usize].copy_from_slice(&old[(lo - s) as usize..(hi - s) as usize]);
            }
        }
        Some(u64::from_le_bytes(b))
    }
}

impl Model {
    fn dword(&self, r: rdna4_core::regmap::Reg) -> Option<u32> {
        self.nb.n.byte(r).map(|b| b / 4)
    }

    /// A client VMID's context control as written (GFXHUB's are the graphics block's registers).
    fn vm_cntl(&self, kind: Kind, vmid: u8) -> u32 {
        self.hub_val(kind, vmid12::cntl_reg(hub(kind), u32::from(vmid))).unwrap_or(0)
    }

    /// A register of a hub as written: GFXHUB's are the graphics block's, MMHUB's the NBIO side's.
    fn hub_val(&self, kind: Kind, r: rdna4_core::regmap::Reg) -> Option<u32> {
        let b = self.nb.n.byte(r)?;
        match kind {
            Kind::Gc => self.gc.vals.get(&b).copied(),
            Kind::Mm => self.nb.vals.get(&b).copied(),
        }
    }

    fn vm_range_of(&self, kind: Kind, vmid: u8) -> (u64, u64) {
        let (s, e) = vmid12::range_regs(hub(kind), u32::from(vmid));
        let v = |r| self.hub_val(kind, r).unwrap_or(0);
        let w = |lo: rdna4_core::regmap::Reg| u64::from(v(rdna4_core::nbreg::member(lo, 1, 1))) << 32 | u64::from(v(lo));
        (w(s), w(e))
    }

    fn vm_range(&self, vmid: u8) -> (u64, u64) {
        self.vm_range_of(Kind::Gc, vmid)
    }

    /// A client VMID's context as the stages left its registers: control, start and end page, and the page-table
    /// base the CPU wrote (None: never written, as Linux leaves it to the rings).
    pub fn vm_context(&self, kind: Kind, vmid: u8) -> (u32, u64, u64, Option<u64>) {
        let (lo, hi) = vmid12::base_regs(hub(kind), u32::from(vmid));
        let base = match (self.hub_val(kind, lo), self.hub_val(kind, hi)) {
            (None, None) => None,
            (l, h) => Some(u64::from(h.unwrap_or(0)) << 32 | u64::from(l.unwrap_or(0))),
        };
        let (s, e) = self.vm_range_of(kind, vmid);
        (self.vm_cntl(kind, vmid), s, e, base)
    }

    /// A request on an invalidation engine: Linux's request for exactly one VMID whose context is on.
    fn vm_request(&mut self, kind: Kind, eng: u32, v: u32) -> bool {
        self.gc.vm.requests += 1;
        let bits = hub41::f::PER_VMID_INVALIDATE_REQ.get(v);
        let vmid = bits.trailing_zeros();
        let t = hub41::f::FLUSH_TYPE.get(v);
        if bits.count_ones() != 1 || vmid == 0 || v != vmid12::inv_req(kind, vmid, t) {
            return self.refuse(format!("{} invalidation request {v:#x} on engine {eng}: not Linux's request for one client VMID", hub(kind).name));
        }
        if hub41::f::ENABLE_CONTEXT.get(self.vm_cntl(kind, vmid as u8)) == 0 {
            return self.refuse(format!("{} invalidation of VMID {vmid} whose context is off", hub(kind).name));
        }
        let vm = &mut self.gc.vm;
        let [lo, hi] = vm.base[index(kind)][vmid as usize];
        vm.taken[index(kind)][vmid as usize] = u64::from(hi) << 32 | u64::from(lo);
        vm.ack[index(kind)][eng as usize] = 1 << vmid;
        vm.flushes[index(kind)][vmid as usize] += 1;
        if kind == Kind::Gc {
            vm.tlb.retain(|(v, _), _| u32::from(*v) != vmid);
            vm.pde.retain(|(v, _, _), _| u32::from(*v) != vmid);
        }
        true
    }

    /// A client request on engine 17 written by the CPU (`gmc_v12_0_flush_vm_hub` with a VMID): None when `v` is
    /// VMID 0's, which the hub's own model takes.
    pub(super) fn vm_cpu_request(&mut self, kind: Kind, v: u32) -> Option<bool> {
        (v != hubseq::invalidate_req(0)).then(|| self.vm_request(kind, hub41::GART_ENGINE, v))
    }

    /// A register write from ring `who` (WRITE_DATA, SRBM_WRITE, the write half of a write-wait), dword offset: the
    /// page-table bases of client VMIDs, the rings' invalidation engines 0 to 16 and their semaphores, the IH's
    /// tables. `None`: not one of these.
    pub fn vm_ring_write(&mut self, who: Who, reg: u32, v: u32) -> Option<bool> {
        let (kind, what) = self.vm_ring_reg(reg)?;
        let h = hub(kind);
        if kind != who.hub() {
            return Some(self.refuse(format!("{who:?} wrote {}'s {what:?}: its ring sits on {}", h.name, hub(who.hub()).name)));
        }
        Some(match what {
            RingReg::Base { vmid: 0, .. } => self.refuse(format!("{who:?} wrote context 0's page table base from a ring: Linux writes it only by MMIO when the GART starts")),
            RingReg::Base { vmid, half } => {
                self.gc.vm.base[index(kind)][vmid as usize][half] = v;
                true
            }
            RingReg::Ack(e) => self.refuse(format!("{who:?} wrote {}'s acknowledgement of engine {e}, which only the hub sets", h.name)),
            RingReg::Req(e) if who.engine() != Some(e) => self.refuse(format!("{who:?} asked engine {e} for an invalidation: the ring's engine is {:?} (Linux hands each ring its own, 5 and 6 are MES's, 17 the GART's)", who.engine())),
            RingReg::Req(e) if h.semaphore && !self.gc.vm.sem[e as usize] => {
                self.refuse(format!("{who:?} asked {}'s engine {e} without its semaphore: Linux takes it first (gmc_v12_0_emit_flush_gpu_tlb)", h.name))
            }
            RingReg::Req(e) => {
                let taken = self.vm_request(kind, e, v);
                if taken {
                    self.gc.vm.req[index(kind)][e as usize] = v;
                }
                if taken {
                    let vmid = hub41::f::PER_VMID_INVALIDATE_REQ.get(v).trailing_zeros() as u8;
                    match kind {
                        Kind::Gc => self.gc.vm.ring_flushes.push((e, vmid)),
                        Kind::Mm => self.gc.vm.mm_ring_flushes.push((e, vmid)),
                    }
                }
                taken
            }
            RingReg::Sem(e) if who.engine() != Some(e) => self.refuse(format!("{who:?} took the semaphore of engine {e}: the ring's engine is {:?}", who.engine())),
            RingReg::Sem(e) if h.semaphore && v == 0 && self.gc.vm.sem[e as usize] => {
                self.gc.vm.sem[e as usize] = false;
                true
            }
            RingReg::Sem(e) => self.refuse(format!("{} semaphore of engine {e} written {v:#x} (held: {})", h.name, self.gc.vm.sem[e as usize])),
            RingReg::Lut(vmid) => {
                self.gc.vm.lut[index(kind)][vmid as usize] = vmid12::LUT_PASID.get(v) as u16;
                true
            }
        })
    }

    /// Which of the registers a ring reaches a dword is, and on which hub.
    fn vm_ring_reg(&self, reg: u32) -> Option<(Kind, RingReg)> {
        for kind in [Kind::Gc, Kind::Mm] {
            let h = hub(kind);
            for vmid in 0..16u32 {
                let (lo, hi) = vmid12::base_regs(h, vmid);
                for (half, r) in [lo, hi].into_iter().enumerate() {
                    if self.dword(r) == Some(reg) {
                        return Some((kind, RingReg::Base { vmid, half }));
                    }
                }
                if self.dword(vmid12::lut_reg(kind, vmid)) == Some(reg) {
                    return Some((kind, RingReg::Lut(vmid)));
                }
            }
            for eng in 0..hub41::ENGINES {
                let (sem, req, ack) = vmid12::engine_regs(h, eng);
                if self.dword(req) == Some(reg) {
                    return Some((kind, RingReg::Req(eng)));
                }
                if self.dword(ack) == Some(reg) {
                    return Some((kind, RingReg::Ack(eng)));
                }
                if self.dword(sem) == Some(reg) {
                    return Some((kind, RingReg::Sem(eng)));
                }
            }
        }
        None
    }

    /// A register read from a ring (the wait half): the engines' acknowledges and requests, MMHUB's semaphores
    /// (acquired at once, and held until the ring writes 0), the IH's tables.
    pub fn vm_ring_read(&mut self, reg: u32) -> Option<u32> {
        for kind in [Kind::Gc, Kind::Mm] {
            let h = hub(kind);
            for eng in 0..hub41::GART_ENGINE {
                let (sem, req, ack) = vmid12::engine_regs(h, eng);
                if self.dword(ack) == Some(reg) {
                    return Some(self.gc.vm.ack[index(kind)][eng as usize]);
                }
                if self.dword(req) == Some(reg) && eng < hub41::GART_ENGINE {
                    return Some(self.gc.vm.req[index(kind)][eng as usize]);
                }
                if h.semaphore && self.dword(sem) == Some(reg) {
                    self.gc.vm.sem[eng as usize] = true;
                    return Some(1);
                }
            }
            for vmid in 0..16u32 {
                if self.dword(vmid12::lut_reg(kind, vmid)) == Some(reg) {
                    return Some(u32::from(self.gc.vm.lut[index(kind)][vmid as usize]));
                }
            }
        }
        None
    }

    /// A CPU write into VRAM is about to land: the hub's walker keeps reading what lay there until an HDP flush.
    /// Kept only while client contexts are on (from `gchub` on), so the firmware's megabytes before cost nothing.
    pub(super) fn vm_mem_note(&mut self, at: u64, data: &[u8]) {
        if !self.gc_awake() || hub41::f::ENABLE_CONTEXT.get(self.vm_cntl(Kind::Gc, 1)) == 0 {
            return;
        }
        let mut old = alloc::vec![0u8; data.len()];
        self.vram_peek(at, &mut old);
        self.gc.vm.stale.push((at, old));
    }

    pub(super) fn vm_hdp_flushed(&mut self) {
        self.gc.vm.stale.clear();
    }

    /// GFXHUB's translation of `va` in client VMID `vmid` for a read, a write or a fetch (`exec`).
    pub fn vm_hit(&mut self, vmid: u8, va: u64, write: bool, exec: bool) -> Result<Hit, Why> {
        let r = self.vm_translate(vmid, va, write, exec);
        if let Err(why) = r {
            self.gc.vm.last = Some((vmid, va, why));
        }
        r
    }

    fn vm_translate(&mut self, vmid: u8, va: u64, write: bool, exec: bool) -> Result<Hit, Why> {
        let cntl = self.vm_cntl(Kind::Gc, vmid);
        let f = &hub41::f::ENABLE_CONTEXT;
        if !self.gc_awake() || f.get(cntl) == 0 || hub41::f::PAGE_TABLE_DEPTH.get(cntl) != 3 || hub41::f::PAGE_TABLE_BLOCK_SIZE.get(cntl) != 0 {
            return Err(Why::Off);
        }
        let page = va >> 12;
        let (start, end) = self.vm_range(vmid);
        if page < start || page > end {
            return Err(Why::Range);
        }
        let t = match self.gc.vm.tlb.get(&(vmid, page)).copied() {
            Some(t) => t,
            None => {
                let pd = self.gc.vm.taken[0][usize::from(vmid)];
                if pd == 0 {
                    return Err(Why::Off);
                }
                let mut pde = core::mem::take(&mut self.gc.vm.pde);
                let seen = Seen(self);
                let mut read = |level: usize, table: u64, i: usize| {
                    let key = (vmid, level, page >> (walk12::span(level) >> 12).trailing_zeros());
                    if let Some(&e) = pde.get(&key) {
                        return Some(e);
                    }
                    let e = seen.read(table, i)?;
                    if level < PTB && e & pte12::VALID != 0 && e & pte12::IS_PTE == 0 {
                        pde.insert(key, e);
                    }
                    Some(e)
                };
                let t = walk12::walk_with(&mut read, pd, 0, page << 12);
                self.gc.vm.pde = pde;
                self.gc.vm.walks += 1;
                if matches!(t, Ok(_) | Err(Miss::Prt)) {
                    self.gc.vm.tlb.insert((vmid, page), t);
                }
                t
            }
        };
        let t = match t {
            Ok(t) => t,
            Err(Miss::Prt) => return Ok(Hit::Prt),
            Err(m) => return Err(Why::Miss(m)),
        };
        if write && !t.writeable {
            return Err(Why::NotWriteable);
        }
        if !write && !t.readable {
            return Err(Why::NotReadable);
        }
        if exec && !t.executable {
            return Err(Why::NotExecutable);
        }
        let at = t.addr + (va & 0xFFF);
        Ok(Hit::Mem(if t.system { Behind::Sys(at) } else { Behind::Vram(at) }))
    }

    /// The status kind of a client VMID's failed access (see the module comment).
    pub(super) fn vm_fault_kind(&self, vmid: u8, va: u64, write: bool) -> u32 {
        let rw = if write { 4 } else { 2 };
        match self.gc.vm.last {
            Some((v, a, Why::Range | Why::Off)) if v == vmid && a >> 12 == va >> 12 => st::MAPPING_ERROR.put(0, 1),
            Some((v, a, Why::NotExecutable)) if v == vmid && a >> 12 == va >> 12 => st::PERMISSION_FAULTS.put(0, 8),
            Some((v, a, Why::NotWriteable | Why::NotReadable)) if v == vmid && a >> 12 == va >> 12 => st::PERMISSION_FAULTS.put(0, rw),
            _ => st::PERMISSION_FAULTS.put(0, 1 | rw),
        }
    }

    /// The PASID the IH puts into a fault entry of `vmid` on `kind`'s hub.
    pub(super) fn vm_pasid(&self, kind: Kind, vmid: u8) -> u16 {
        self.gc.vm.lut[index(kind)].get(usize::from(vmid)).copied().unwrap_or(0)
    }

}

impl FakeVm {
    /// The acknowledge of a client request on engine 17 of a hub, once (its bit or 0), for the CPU's flush.
    pub(super) fn take_ack17(&mut self, kind: Kind) -> u32 {
        core::mem::take(&mut self.ack[index(kind)][hub41::GART_ENGINE as usize])
    }

    /// The page-table base a ring gave a VMID of GFXHUB (tests).
    pub fn base(&self, vmid: u8) -> u64 {
        let [lo, hi] = self.base[0][usize::from(vmid)];
        u64::from(hi) << 32 | u64::from(lo)
    }

    /// The base GFXHUB's last invalidation of a VMID took (tests).
    pub fn taken(&self, vmid: u8) -> u64 {
        self.taken[0][usize::from(vmid)]
    }

    /// The acknowledge an engine of GFXHUB shows (tests).
    pub fn ack(&self, eng: u32) -> u32 {
        self.ack[0][eng as usize]
    }

    /// Translations the hub holds (tests).
    pub fn cached(&self) -> usize {
        self.tlb.len()
    }

    /// Links the hub's directory cache holds (tests).
    pub fn cached_links(&self) -> usize {
        self.pde.len()
    }
}
