//! Wave 45, item FR: the card's kernel rings as the job frames' ring functions (`amdgpu_fmt::gfx12::frame`,
//! `amdgpu_fmt::sdma7::frame`): every register a frame names as its dword on this card, through the discovery
//! table (`NbRegs`), with the ring's invalidation engine and HDP flush bit (`rdna4_core::vmid12`, `gc12ring`).
//! `None`: the table does not place a register inside BAR5.

use super::nbregs::NbRegs;
use amdgpu_fmt::gfx12::Gfx12Ring;
use amdgpu_fmt::gfx12::frame::Gfx12Funcs;
use amdgpu_fmt::jobframe::VmRegs;
use amdgpu_fmt::sdma7::frame::Sdma7Funcs;
use rdna4_core::mes12::Kq;
use rdna4_core::regmap::Reg;
use rdna4_core::{gc12ring, hub41, hubseq, sdma7, vmid12};

fn dw(n: &NbRegs, r: Reg) -> Option<u32> {
    n.byte(r).map(|b| b / 4)
}

/// GFXHUB's flush registers and the PASID table for a ring on engine `inv_eng`.
pub fn vm_regs(n: &NbRegs, inv_eng: u32) -> Option<VmRegs> {
    let h = &hub41::GC;
    Some(VmRegs {
        ctx0_base_lo: dw(n, h.ctx0_base_lo)?,
        ctx0_base_hi: dw(n, h.ctx0_base_hi)?,
        eng0_req: dw(n, h.eng0_req)?,
        eng0_ack: dw(n, h.eng0_ack)?,
        inv_eng,
        ih_vmid0_lut: dw(n, vmid12::IH_VMID_0_LUT)?,
        req: hubseq::invalidate_req,
    })
}

/// A kernel queue of the command processor. `hdp`: NBIF's (done, request) dwords (`SdmaRegs::hdp_flush_dwords`).
pub fn cp(n: &NbRegs, hdp: (u32, u32), k: &Kq) -> Option<Gfx12Funcs> {
    let (bit, _) = gc12ring::hdp_flush_mask(k.gfx, k.pipe);
    let ring = if k.gfx { Gfx12Ring::Gfx } else { Gfx12Ring::Compute };
    Some(Gfx12Funcs { ring, hdp_req: hdp.1, hdp_done: hdp.0, hdp_bit: bit, vm: vm_regs(n, vmid12::cp_engine(k.me, k.pipe, k.queue)?)? })
}

/// SDMA engine `me`'s queue 0.
pub fn sdma(n: &NbRegs, hdp: (u32, u32), me: u32, burst_nop: bool) -> Option<Sdma7Funcs> {
    Some(Sdma7Funcs { burst_nop, hdp_req: hdp.1, hdp_done: hdp.0, hdp_bit: sdma7::hdp_flush_bit(me), vm: vm_regs(n, vmid12::sdma_engine(me)?)? })
}
