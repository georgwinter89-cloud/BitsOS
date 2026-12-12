//! Wave 46, item JB: every frame the kernel writes on a ring is held to exactly what Linux's frame writes, before
//! it goes out (plan/CONTRACTS.md 7a, rows `job-vm-regs` and `job-sdma-srbm`). On the card the CP and SDMA make a
//! frame's register writes themselves, outside every stage's guard, so this is their only list: the job VMID's
//! page-table base (LO32 and HI32, the job's page directory), the request on the ring's OWN invalidation engine
//! with the VMID's legacy request and the poll of its acknowledgement, IH_VMID_n_LUT of the job's VMID with its
//! PASID (`gmc_v12_0_emit_flush_gpu_tlb`, `_emit_pasid_mapping`, gmc_v12_0.c:388-448), and NBIF's HDP flush with
//! the ring's bit. Memory a frame names in VMID 0 is the ring's own fence and conditional-execution slots and the
//! job's user-fence slot; its IBs run in the job's VMID. Anything else refuses the frame.
//!
//! The registers come from `vmid12` and `hub41` through the discovery table, not from the frame builder's own
//! arithmetic (`jobframe::VmRegs` distances), so a wrong distance there is caught here. A client's IB is never
//! read: Linux parses none for GFX 12 or SDMA 7, the card's privilege check protects the registers from it.

use super::nbregs::NbRegs;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use amdgpu_fmt::{pm4, sdma, sdma7};
use rdna4_core::hub41::{self, Kind};
use rdna4_core::{gc12ring, sdma7 as s7, vmid12};

/// The ring a frame goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// A command processor queue at (me, pipe, queue).
    Cp { gfx: bool, me: u32, pipe: u32, queue: u32 },
    /// SDMA engine `me`'s queue 0.
    Sdma { me: u32 },
}

/// What one job's frame may touch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub vmid: u8,
    /// (register dword, value) the frame may write.
    pub writes: Vec<(u32, u32)>,
    /// Register dwords it may poll.
    pub polls: Vec<u32>,
    /// A write followed by a poll in one packet (WAIT_REG_MEM's write-wait, SDMA's HDP flush): (written, value,
    /// polled).
    pub pairs: Vec<(u32, u32, u32)>,
    /// GPU addresses of VMID 0 it may write or poll.
    pub mem: Vec<u64>,
    /// The ring has a PFP (gfx): compute's frames name none ("compute doesn't have PFP", gfx_v12_0.c:4626).
    pub pfp: bool,
}

fn dw(n: &NbRegs, r: rdna4_core::regmap::Reg) -> Option<u32> {
    n.byte(r).map(|b| b / 4)
}

/// The list for a job in `vmid` on `e` with page directory `pd` and, when the frame maps it, `pasid`. `hdp`:
/// NBIF's (done, request) dwords. `mem`: the ring's fence and conditional-execution slots, the job's user-fence
/// slot. None: the table does not place a register, or the ring has no engine.
pub fn allowed(n: &NbRegs, hdp: (u32, u32), e: Engine, vmid: u8, pd: Option<u64>, pasid: Option<u32>, mem: &[u64]) -> Option<Allowed> {
    let h = &hub41::GC;
    let v = u32::from(vmid);
    let (eng, bit) = match e {
        Engine::Cp { gfx, me, pipe, queue } => (vmid12::cp_engine(me, pipe, queue)?, gc12ring::hdp_flush_mask(gfx, pipe).0),
        Engine::Sdma { me } => (vmid12::sdma_engine(me)?, s7::hdp_flush_bit(me)),
    };
    let (_, req, ack) = vmid12::engine_regs(h, eng);
    let (req, ack) = (dw(n, req)?, dw(n, ack)?);
    let value = vmid12::inv_req(Kind::Gc, v, 0);
    let pfp = matches!(e, Engine::Cp { gfx: true, .. });
    let mut a = Allowed { vmid, writes: Vec::new(), polls: Vec::new(), pairs: alloc::vec![(hdp.1, bit, hdp.0)], mem: mem.to_vec(), pfp };
    if let Some(pd) = pd {
        let (lo, hi) = vmid12::base_regs(h, v);
        a.writes.extend([(dw(n, lo)?, pd as u32), (dw(n, hi)?, (pd >> 32) as u32)]);
        match e {
            Engine::Cp { .. } => a.pairs.push((req, value, ack)),
            // sdma_v7_0_ring_emit_reg_write_reg_wait: the write, a one-cycle wait on the request, the wait on the
            // acknowledgement (sdma_v7_0.c:1228-1236).
            Engine::Sdma { .. } => {
                a.writes.push((req, value));
                a.polls.extend([req, ack]);
            }
        }
    }
    if let Some(p) = pasid {
        a.writes.push((dw(n, vmid12::lut_reg(Kind::Gc, v))?, p));
    }
    if let Engine::Sdma { .. } = e {
        // SDMA's 64-bit fence is two FENCE packets, the high half 4 bytes behind (sdma_v7_0.c:358-382).
        let highs: Vec<u64> = a.mem.iter().map(|m| m + 4).collect();
        a.mem.extend(highs);
    }
    Some(a)
}

fn refuse(what: core::fmt::Arguments) -> Result<(), String> {
    Err(format!("{what}"))
}

/// INDIRECT_BUFFER's VMID field (bits 24-27 of the control dword).
const VMID_FIELD: u32 = 0xF << 24;

/// The control bits besides size and VMID that Linux's IB carries: none on gfx, VALID on compute
/// (`gfx_v12_0_ring_emit_ib_gfx` and `_compute`, gfx_v12_0.c:4525-4565). Anything else (preemption, a chained or
/// privileged IB) refuses the frame.
fn ib_valid(a: &Allowed) -> u32 {
    if a.pfp { 0 } else { pm4::IB_VALID }
}

/// A command processor's frame against `a`.
pub fn check_cp(words: &[u32], a: &Allowed) -> Result<(), String> {
    use pm4::Packet as P;
    let mut at = 0;
    while at < words.len() {
        let (p, n) = pm4::decode(&words[at..]).map_err(|e| format!("dword {at}: {e:?}"))?;
        let ok = match p {
            P::Type2 | P::Pad | P::Nop { .. } => true,
            P::WriteData { control, .. } if control >> 30 != 0 && !a.pfp => false,
            P::WaitRegMem(w) if w.engine != 0 && !a.pfp => false,
            P::WriteData { control, dst_sel: pm4::dst_sel::REG, addr, data } => {
                let one = control & pm4::WR_ONE_ADDR != 0;
                data.iter().enumerate().all(|(i, v)| {
                    let r = if one { addr as u32 } else { (addr as u32).wrapping_add(i as u32) };
                    a.writes.contains(&(r, *v))
                })
            }
            P::ReleaseMem(r) => a.mem.contains(&r.addr),
            P::IndirectBuffer(ib) => !ib.cnst && ib.swap == 0 && ib.vmid == a.vmid && ib.control & !(pm4::IB_SIZE_MASK | VMID_FIELD) == ib_valid(a),
            P::CondExec { addr, .. } => a.mem.contains(&addr),
            P::WaitRegMem(w) if w.operation == 1 => !w.mem && a.pairs.contains(&(w.addr0, w.reference, w.addr1)),
            P::WaitRegMem(w) if w.mem => a.mem.contains(&w.mem_addr()),
            P::WaitRegMem(w) => a.polls.contains(&w.addr0),
            P::Other { opcode, .. } => [pm4::op::PFP_SYNC_ME, pm4::op::CONTEXT_CONTROL, pm4::op::ACQUIRE_MEM].contains(&opcode),
            P::WriteData { .. } | P::SetReg { .. } | P::Type0 { .. } => false,
        };
        if !ok {
            return refuse(format_args!("dword {at}: {p}: not a write this job's frame makes (VMID {})", a.vmid));
        }
        at += n;
    }
    Ok(())
}

/// An SDMA 7 frame against `a`.
pub fn check_sdma(words: &[u32], a: &Allowed) -> Result<(), String> {
    use sdma::Packet as P;
    let mut at = 0;
    while at < words.len() {
        let raw = &words[at..];
        let (p, n, _) = sdma7::decode(raw).map_err(|e| format!("dword {at}: {e:?}"))?;
        let ok = match p {
            P::Nop { .. } | P::Trap { .. } | P::GcrReq { .. } => true,
            // 7.0's register write: the opcode alone and a byte address (sdma_v7_0.c:1203-1212).
            P::SrbmWrite { .. } => raw[0] == sdma7::frame::WREG && raw[1] & 3 == 0 && a.writes.contains(&(raw[1] >> 2, raw[2])),
            P::PollRegMem(q) if q.hdp_flush => a.pairs.contains(&(q.addr_hi >> 2, q.reference, q.addr_lo >> 2)),
            P::PollRegMem(q) if q.mem => a.mem.contains(&q.mem_addr()),
            P::PollRegMem(q) => q.addr_hi == 0 && a.polls.contains(&(q.addr_lo >> 2)),
            P::Fence { addr, .. } => a.mem.contains(&addr),
            P::Indirect { vmid, .. } => vmid == a.vmid,
            P::CondExe { addr, .. } => a.mem.contains(&addr),
            _ => false,
        };
        if !ok {
            return refuse(format_args!("dword {at}: {p}: not a write this job's frame makes (VMID {})", a.vmid));
        }
        at += n;
    }
    Ok(())
}

/// `check_cp` or `check_sdma` by the ring's kind.
pub fn check(e: Engine, words: &[u32], a: &Allowed) -> Result<(), String> {
    match e {
        Engine::Cp { .. } => check_cp(words, a),
        Engine::Sdma { .. } => check_sdma(words, a),
    }
}
