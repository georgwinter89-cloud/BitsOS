//! Wave 45, item FR: the job frames of GFX 12 and SDMA 7 against Linux 7.3.1's emit functions. The trace cannot
//! show a ring's packets (rings are memory), so the frames are held to the source two ways: dword arrays written
//! out by hand from the C text (each group with its source line), and a second transcription (`linux`, a ring
//! that mirrors the C functions by name and writes raw dwords) run over many random jobs. Both come from the
//! same text; the hand-written arrays guard against a mistake the two would share.

use std::boxed::Box;
use std::vec;
use std::vec::Vec;

use super::Rng;
use crate::gfx12::Gfx12Ring;
use crate::gfx12::frame::Gfx12Funcs;
use crate::jobframe::{self, FrameError, Ib, Job, RingFuncs, RingNow, VmRegs};
use crate::sdma7::frame::Sdma7Funcs;

pub const CTX0_LO: u32 = 0x2900;
pub const CTX0_HI: u32 = 0x2901;
pub const ENG0_REQ: u32 = 0x28A0;
pub const ENG0_ACK: u32 = 0x28B2;
pub const LUT: u32 = 0x10A0;
pub const HDP_REQ: u32 = 0x0D35;
pub const HDP_DONE: u32 = 0x0D36;
pub const FENCE_AT: u64 = 0x40_0000_0040;
pub const COND_AT: u64 = 0x40_0000_0060;
pub const PD: u64 = 0x3_F7DF_F001;
const PAD: u32 = 0xFFFF_1000;

/// `gfxhub_v12_0_get_invalidate_req(vmid, 0)`: the VMID's bit, L2 PTEs, PDE0-2 and L1 PTEs.
pub fn req(vmid: u32) -> u32 {
    (1 << vmid) | 0x00F8_0000
}

pub fn vm(inv_eng: u32) -> VmRegs {
    VmRegs { ctx0_base_lo: CTX0_LO, ctx0_base_hi: CTX0_HI, eng0_req: ENG0_REQ, eng0_ack: ENG0_ACK, inv_eng, ih_vmid0_lut: LUT, req }
}

pub fn gfx(ring: Gfx12Ring, inv_eng: u32, hdp_bit: u32) -> Gfx12Funcs {
    Gfx12Funcs { ring, hdp_req: HDP_REQ, hdp_done: HDP_DONE, hdp_bit, vm: vm(inv_eng) }
}

pub fn sdma(burst_nop: bool, inv_eng: u32) -> Sdma7Funcs {
    Sdma7Funcs { burst_nop, hdp_req: HDP_REQ, hdp_done: HDP_DONE, hdp_bit: 1 << 10, vm: vm(inv_eng) }
}

pub fn now(wptr: u64, sync_seq: u32, current_ctx: u64) -> RingNow {
    RingNow { wptr, sync_seq, current_ctx, fence_addr: FENCE_AT, cond_exe_addr: COND_AT }
}

pub fn job(vmid: u8, ibs: &[Ib]) -> Job<'_> {
    Job { vmid, vm: false, ibs, ctx: 0, explicit_sync: false, flush: None, pasid: None, cleaner: false, mem_sync: false, secure: false, user_fence: None }
}

#[test]
fn a_gfx_job_with_its_flush_pasid_and_user_fence_is_linuxs_dwords() {
    let ibs = [Ib { addr: 0x1_0000_1000, len_dw: 16 }];
    let j = Job { ctx: 5, flush: Some(PD), pasid: Some(2), user_fence: Some((0x2_0000_0100, 0x77)), ..job(3, &ibs) };
    let f = jobframe::schedule(&gfx(Gfx12Ring::Gfx, 0, 1), &now(0x200, 10, 0), &j).unwrap();
    #[rustfmt::skip]
    let want: [u32; 79] = [
        // amdgpu_vm_flush :853 gfx_v12_0_ring_emit_init_cond_exec :4677-4692: COND_EXEC, the slot, 0, the count.
        0xC003_2200, 0x60, 0x40, 0, 39,
        // :857 gfx_v12_0_ring_emit_pipeline_sync :4598-4606: WAIT_REG_MEM mem, equal, PFP; sync_seq; interval 4.
        0xC005_3C00, 0x113, 0x40, 0x40, 10, 0xFFFF_FFFF, 4,
        // :866 gmc_v12_0_emit_flush_gpu_tlb :405-417 over gfx_v12_0_ring_emit_wreg :4711-4733 (ENGINE_SEL 1,
        // WR_CONFIRM): context 3's base, LO then HI, two dwords apart.
        0xC003_3700, 0x4010_0000, CTX0_LO + 6, 0, 0xF7DF_F001,
        0xC003_3700, 0x4010_0000, CTX0_HI + 6, 0, 0x3,
        // :419-423 gfx_v12_0_ring_emit_reg_write_reg_wait :4741-4749: write the request, poll the ack, PFP.
        0xC005_3C00, 0x143, ENG0_REQ, ENG0_ACK, 0x00F8_0008, 0x8, 0x20,
        // gfx_v12_0_ring_emit_vm_flush :4627-4630: PFP_SYNC_ME on the gfx ring.
        0xC000_4200, 0,
        // :870 gmc_v12_0_emit_pasid_mapping :436-448: IH_VMID_3_LUT.
        0xC003_3700, 0x4010_0000, LUT + 3, 0, 2,
        // :882 amdgpu_fence_emit(.., hw_vm_fence, 0) gfx_v12_0_ring_emit_fence :4567-4596: 32 bits, INT_SEL 2.
        0xC006_4900, 0x0660_0514, 0x2200_0000, 0x40, 0x40, 11, 0, 0,
        // amdgpu_ib_schedule :287 init_cond_exec again.
        0xC003_2200, 0x60, 0x40, 0, 30,
        // :293 amdgpu_device_flush_hdp gfx_v12_0_ring_emit_hdp_flush :4508-4523: write req, wait done, PFP.
        0xC005_3C00, 0x143, HDP_REQ, HDP_DONE, 1, 1, 0x20,
        // :301 gfx_v12_0_ring_emit_cntxcntl :4657-4675 with AMDGPU_HAVE_CTX_SWITCH.
        0xC001_2800, 0x8101_8003, 0,
        // :322 gfx_v12_0_ring_emit_ib_gfx :4525-4545: length | vmid << 24.
        0xC002_3F00, 0x1000, 0x1, 16 | (3 << 24),
        // :336 the user fence: 64 bits, no interrupt.
        0xC006_4900, 0x0660_0514, 0x4000_0000, 0x100, 0x2, 0x77, 0, 0,
        // :345 amdgpu_fence_emit: the job's fence, 32 bits, INT.
        0xC006_4900, 0x0660_0514, 0x2200_0000, 0x40, 0x40, 12, 0, 0,
    ];
    assert_eq!(f.words[..f.body_dw], want);
    // amdgpu_ring_commit :175-182: gfx_v12_ring_insert_nop to the 256-dword fetch size.
    assert_eq!(f.words.len(), 256);
    assert_eq!(f.words[79], 0xC0AF_1000);
    assert!(f.words[80..].iter().all(|w| *w == PAD));
    assert_eq!((f.vm_seq, f.seq, f.after.sync_seq, f.after.wptr, f.after.current_ctx), (Some(11), 12, 12, 0x300, 5));
}

#[test]
fn a_compute_job_has_no_cond_exec_cntxcntl_or_pfp_and_its_seq_wraps() {
    let ibs = [Ib { addr: 0x1_0000_2000, len_dw: 8 }, Ib { addr: 0x1_0000_3000, len_dw: 4 }];
    let j = Job { flush: Some(PD), mem_sync: true, ..job(7, &ibs) };
    let f = jobframe::schedule(&gfx(Gfx12Ring::Compute, 4, 1 << 3), &now(0x300, u32::MAX, 0), &j).unwrap();
    #[rustfmt::skip]
    let want: [u32; 63] = [
        // pipeline sync on the ME (usepfp 0), sync_seq 0xffffffff.
        0xC005_3C00, 0x13, 0x40, 0x40, u32::MAX, u32::MAX, 4,
        // the base of context 7 (compute: WR_CONFIRM alone), engine 4's request and ack.
        0xC003_3700, 0x0010_0000, CTX0_LO + 14, 0, 0xF7DF_F001,
        0xC003_3700, 0x0010_0000, CTX0_HI + 14, 0, 0x3,
        0xC005_3C00, 0x43, ENG0_REQ + 4, ENG0_ACK + 4, 0x00F8_0080, 0x80, 0x20,
        // the VM fence: the number wraps to 0.
        0xC006_4900, 0x0660_0514, 0x2200_0000, 0x40, 0x40, 0, 0, 0,
        // :257 gfx_v12_0_emit_mem_sync :5131-5152.
        0xC006_5800, 0, 0xFFFF_FFFF, 0x00FF_FFFF, 0, 0, 0xA, 0xC3B1,
        // the HDP flush on the ME, CP2 << pipe.
        0xC005_3C00, 0x43, HDP_REQ, HDP_DONE, 1 << 3, 1 << 3, 0x20,
        // gfx_v12_0_ring_emit_ib_compute :4547-4565: INDIRECT_BUFFER_VALID.
        0xC002_3F00, 0x2000, 0x1, 8 | (1 << 23) | (7 << 24),
        0xC002_3F00, 0x3000, 0x1, 4 | (1 << 23) | (7 << 24),
        0xC006_4900, 0x0660_0514, 0x2200_0000, 0x40, 0x40, 1, 0, 0,
    ];
    assert_eq!(f.words[..f.body_dw], want);
    assert_eq!((f.vm_seq, f.seq, f.words.len()), (Some(0), 1, 256));
}

#[test]
fn a_kernel_job_without_flush_or_context_switch_is_the_ib_part_alone() {
    let ibs = [Ib { addr: 0x40_0000_1000, len_dw: 5 }];
    let f = jobframe::schedule(&gfx(Gfx12Ring::Gfx, 0, 1), &now(0, 3, 0), &job(0, &ibs)).unwrap();
    #[rustfmt::skip]
    let want: [u32; 27] = [
        0xC003_2200, 0x60, 0x40, 0, 22,
        0xC005_3C00, 0x143, HDP_REQ, HDP_DONE, 1, 1, 0x20,
        // no context switch: load_enable alone.
        0xC001_2800, 0x8000_0000, 0,
        0xC002_3F00, 0x1000, 0x40, 5,
        0xC006_4900, 0x0660_0514, 0x2200_0000, 0x40, 0x40, 4, 0, 0,
    ];
    assert_eq!(f.words[..f.body_dw], want);
    assert_eq!((f.vm_seq, f.seq), (None, 4));
    // A first job on VMID 0 whose mapping fence has not signalled carries Linux's PASID 0 entry and a VM fence
    // (amdgpu_vm.c:803-806; on each SDMA ring of the trace the first two kernel jobs, amdgpu test `rdna4jobtrace`).
    let f = jobframe::schedule(&gfx(Gfx12Ring::Gfx, 0, 1), &now(0, 3, 0), &Job { pasid: Some(0), ..job(0, &ibs) }).unwrap();
    assert_eq!(f.words[..5], [0xC003_2200, 0x60, 0x40, 0, 13]);
    assert_eq!(f.words[5..10], [0xC003_3700, 0x4010_0000, LUT, 0, 0]);
    assert_eq!((f.vm_seq, f.seq), (Some(4), 5));
}

#[test]
fn the_cleaner_shader_and_an_explicit_sync_take_their_places() {
    let ibs = [Ib { addr: 0x1000, len_dw: 4 }];
    let f = jobframe::schedule(&gfx(Gfx12Ring::Gfx, 0, 1), &now(0, 9, 0), &Job { cleaner: true, ..job(1, &ibs) }).unwrap();
    // gfx_v12_0_ring_emit_cleaner_shader :5169-5174 after the (absent) pipeline sync, then the VM fence.
    assert_eq!(f.words[..15], [0xC003_2200, 0x60, 0x40, 0, 10, 0xC000_D200, 0, 0xC006_4900, 0x0660_0514, 0x2200_0000, 0x40, 0x40, 10, 0, 0]);
    // An explicit sync without a VM block: the pipeline sync opens the IB part.
    let f = jobframe::schedule(&gfx(Gfx12Ring::Compute, 1, 1 << 2), &now(0, 9, 0), &Job { explicit_sync: true, ..job(0, &ibs) }).unwrap();
    assert_eq!(f.words[..7], [0xC005_3C00, 0x13, 0x40, 0x40, 9, u32::MAX, 4]);
    // SDMA has no cleaner shader: the flag writes nothing there.
    let f = jobframe::schedule(&sdma(true, 9), &now(0, 9, 0), &Job { cleaner: true, ..job(1, &[Ib { addr: 0x1000, len_dw: 4 }]) }).unwrap();
    assert_eq!(f.vm_seq, None);
}

#[test]
fn an_sdma_job_with_its_flush_is_linuxs_dwords_at_its_place_on_the_ring() {
    let ibs = [Ib { addr: 0x1_0000_4000, len_dw: 12 }];
    let j = Job { flush: Some(PD), pasid: Some(5), user_fence: Some((0x2_0000_0200, 0x1_0000_0009)), ..job(2, &ibs) };
    let f = jobframe::schedule(&sdma(true, 9), &now(0x40, 20, 0), &j).unwrap();
    #[rustfmt::skip]
    let want: [u32; 80] = [
        // sdma_v7_0_ring_init_cond_exec :143-157: COND_EXE on the slot, reference 1, the count.
        0x0000_0009, 0x60, 0x40, 1, 36,
        // sdma_v7_0_ring_emit_pipeline_sync :1169-1186: POLL_REGMEM mem, equal; retry 0xfff, interval 4.
        0xB000_0008, 0x40, 0x40, 20, 0xFFFF_FFFF, 0x0FFF_0004,
        // sdma_v7_0_ring_emit_wreg :1203-1212: the opcode alone, the byte address.
        0x0000_000E, (CTX0_LO + 4) << 2, 0xF7DF_F001,
        0x0000_000E, (CTX0_HI + 4) << 2, 0x3,
        // sdma_v7_0_ring_emit_reg_write_reg_wait :1228-1236 on engine 9: the request, a wait on it with mask 0,
        // the wait on the ack (reg_wait :1214-1226, interval 10).
        0x0000_000E, (ENG0_REQ + 9) << 2, 0x00F8_0004,
        0x3000_0008, (ENG0_REQ + 9) << 2, 0, 0, 0, 0x0FFF_000A,
        0x3000_0008, (ENG0_ACK + 9) << 2, 0, 4, 4, 0x0FFF_000A,
        // IH_VMID_2_LUT.
        0x0000_000E, (LUT + 2) << 2, 5,
        // sdma_v7_0_ring_emit_fence :358-390: FENCE (MTYPE 3) and TRAP.
        0x0003_0005, 0x40, 0x40, 21, 0x0000_0006, 0,
        0x0000_0009, 0x60, 0x40, 1, 32,
        // sdma_v7_0_ring_emit_hdp_flush :327-346: HDP_FLUSH, equal; done << 2, req << 2; SDMA0's bit.
        0x3400_0008, HDP_DONE << 2, HDP_REQ << 2, 1 << 10, 1 << 10, 0x0FFF_000A,
        // sdma_v7_0_ring_emit_ib :267-300 at wptr 0x74: six NOPs (burst), then INDIRECT ending at 0x80.
        0x0005_0000, 0, 0, 0, 0, 0,
        0x0002_0004, 0x4000, 0x1, 12, 0, 0,
        // the user fence, 64 bits as two writes, no trap.
        0x0003_0005, 0x200, 0x2, 0x9, 0x0003_0005, 0x204, 0x2, 0x1,
        0x0003_0005, 0x40, 0x40, 22, 0x0000_0006, 0,
        // amdgpu_ring_commit: to 16 dwords (align_mask 0xf), burst.
        0x0001_0000, 0,
    ];
    assert_eq!(f.words, want);
    assert_eq!((f.body_dw, f.vm_seq, f.seq, f.after.wptr), (78, Some(21), 22, 0x40 + 80));
    // The same job one dword further on: the padding before the IB is one shorter, the commit's one longer.
    let g = jobframe::schedule(&sdma(true, 9), &now(0x41, 20, 0), &j).unwrap();
    assert_eq!((g.words[52], g.words.len()), (0x0004_0000, 79));
    // Plain NOPs on an engine without the burst form.
    let h = jobframe::schedule(&sdma(false, 9), &now(0x40, 20, 0), &j).unwrap();
    assert!(h.words[52..58].iter().all(|w| *w == 0) && h.words[78..] == [0, 0]);
}

#[test]
fn what_linux_refuses_the_builder_refuses() {
    let ibs = [Ib { addr: 0x1000, len_dw: 4 }];
    let g = gfx(Gfx12Ring::Gfx, 0, 1);
    assert_eq!(jobframe::schedule(&g, &now(0, 0, 0), &job(1, &[])), Err(FrameError::NoIbs));
    assert_eq!(jobframe::schedule(&g, &now(0, 0, 0), &Job { flush: Some(PD), ..job(0, &ibs) }), Err(FrameError::VmWithoutId));
    // A VM job on VMID 0 is refused without a flush as well: Linux tests `job->vm`, not the flush.
    assert_eq!(jobframe::schedule(&g, &now(0, 0, 0), &Job { vm: true, ..job(0, &ibs) }), Err(FrameError::VmWithoutId));
    assert!(jobframe::schedule(&g, &now(0, 0, 0), &Job { vm: true, ..job(1, &ibs) }).is_ok());
    assert_eq!(jobframe::schedule(&g, &now(0, 0, 0), &Job { secure: true, ..job(1, &ibs) }), Err(FrameError::Secure));
    let many = vec![Ib { addr: 0x1000, len_dw: 4 }; 218];
    assert_eq!(jobframe::schedule(&g, &now(0, 0, 0), &job(1, &many)), Err(FrameError::TooBig { need: 1280 }));
    assert!(jobframe::schedule(&g, &now(0, 0, 0), &job(1, &many[..217])).is_ok(), "154 + 4 x 217 = 1022 fits 1024");
    // A 64-bit user fence wants 8-byte alignment (Linux's WARN_ON), an SDMA IB 32 bytes.
    assert!(jobframe::schedule(&g, &now(0, 0, 0), &Job { user_fence: Some((0x1004, 1)), ..job(1, &ibs) }).is_err());
    assert!(jobframe::schedule(&sdma(true, 9), &now(0, 0, 0), &job(1, &[Ib { addr: 0x1010, len_dw: 4 }])).is_err());
}

/// A second transcription of the C functions, by name, writing raw dwords into a ring.
mod linux {
    use std::vec::Vec;

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Type {
        Gfx,
        Compute,
        Sdma,
    }

    pub struct Ring {
        pub ty: Type,
        pub ring: Vec<u32>,
        pub wptr: u64,
        pub sync_seq: u32,
        pub current_ctx: u64,
        pub pipe_bit: u32,
        pub inv_eng: u32,
        pub burst_nop: bool,
    }

    pub struct Job<'a> {
        pub vmid: u32,
        pub ibs: &'a [(u64, u32)],
        pub ctx: u64,
        pub explicit: bool,
        pub vm_needs_flush: bool,
        pub pd: u64,
        pub pasid_needed: bool,
        pub pasid: u32,
        pub cleaner: bool,
        pub mem_sync: bool,
        pub uf: Option<(u64, u64)>,
    }

    use super::{COND_AT, CTX0_HI, CTX0_LO, ENG0_ACK, ENG0_REQ, FENCE_AT, HDP_DONE, HDP_REQ, LUT};
    const INT: u32 = 1;
    const B64: u32 = 2;

    fn packet3(op: u32, n: u32) -> u32 {
        (3 << 30) | ((n & 0x3FFF) << 16) | ((op & 0xFF) << 8)
    }
    fn lo(a: u64) -> u32 {
        a as u32
    }
    fn hi(a: u64) -> u32 {
        (a >> 32) as u32
    }

    impl Ring {
        fn w(&mut self, v: u32) {
            self.ring.push(v);
            self.wptr += 1;
        }
        fn wait_reg_mem(&mut self, eng: u32, mem: u32, opt: u32, a0: u32, a1: u32, r: u32, m: u32, inv: u32) {
            self.w(packet3(0x3C, 5));
            self.w((mem << 4) | (opt << 6) | 3 | (eng << 8));
            for v in [a0, a1, r, m, inv] {
                self.w(v);
            }
        }
        fn poll(&mut self, hdr: u32, a0: u32, a1: u32, r: u32, m: u32, interval: u32) {
            for v in [hdr, a0, a1, r, m, (0xFFF << 16) | interval] {
                self.w(v);
            }
        }
        fn insert_nop(&mut self, n: u32) {
            match self.ty {
                Type::Sdma => {
                    for i in 0..n {
                        self.w(if self.burst_nop && i == 0 { (n - 1) << 16 } else { 0 });
                    }
                }
                _ if n == 1 => self.w(packet3(0x10, 0x3FFF)),
                _ => {
                    self.w(packet3(0x10, (n - 2).min(0x3FFE)));
                    for _ in 0..n - 1 {
                        self.w(packet3(0x10, 0x3FFF));
                    }
                }
            }
        }
        fn init_cond_exec(&mut self) -> Option<usize> {
            match self.ty {
                Type::Compute => None,
                Type::Gfx => {
                    for v in [packet3(0x22, 3), lo(COND_AT), hi(COND_AT), 0] {
                        self.w(v);
                    }
                    self.w(0);
                    Some(self.ring.len() - 1)
                }
                Type::Sdma => {
                    for v in [9, lo(COND_AT), hi(COND_AT), 1] {
                        self.w(v);
                    }
                    self.w(0);
                    Some(self.ring.len() - 1)
                }
            }
        }
        fn patch_cond_exec(&mut self, at: Option<usize>) {
            if let Some(at) = at {
                self.ring[at] = (self.ring.len() - 1 - at) as u32;
            }
        }
        fn emit_pipeline_sync(&mut self) {
            let seq = self.sync_seq;
            match self.ty {
                Type::Sdma => self.poll(8 | (3 << 28) | (1 << 31), lo(FENCE_AT) & !3, hi(FENCE_AT), seq, u32::MAX, 4),
                t => self.wait_reg_mem(u32::from(t == Type::Gfx), 1, 0, lo(FENCE_AT), hi(FENCE_AT), seq, u32::MAX, 4),
            }
        }
        fn emit_wreg(&mut self, reg: u32, val: u32) {
            match self.ty {
                Type::Sdma => {
                    for v in [14, reg << 2, val] {
                        self.w(v);
                    }
                }
                t => {
                    let cmd = if t == Type::Gfx { (1 << 30) | (1 << 20) } else { 1 << 20 };
                    for v in [packet3(0x37, 3), cmd, reg, 0, val] {
                        self.w(v);
                    }
                }
            }
        }
        fn emit_reg_write_reg_wait(&mut self, r0: u32, r1: u32, r: u32, m: u32) {
            match self.ty {
                Type::Sdma => {
                    self.emit_wreg(r0, r);
                    self.poll(8 | (3 << 28), r0 << 2, 0, 0, 0, 10);
                    self.poll(8 | (3 << 28), r1 << 2, 0, m, m, 10);
                }
                t => self.wait_reg_mem(u32::from(t == Type::Gfx), 0, 1, r0, r1, r, m, 0x20),
            }
        }
        fn emit_vm_flush(&mut self, vmid: u32, pd: u64) {
            let req = (1 << vmid) | (0x1F << 19);
            self.emit_wreg(CTX0_LO + 2 * vmid, lo(pd));
            self.emit_wreg(CTX0_HI + 2 * vmid, hi(pd));
            let e = self.inv_eng;
            self.emit_reg_write_reg_wait(ENG0_REQ + e, ENG0_ACK + e, req, 1 << vmid);
            if self.ty == Type::Gfx {
                self.w(packet3(0x42, 0));
                self.w(0);
            }
        }
        fn emit_fence(&mut self, addr: u64, seq: u64, flags: u32) {
            match self.ty {
                Type::Sdma => {
                    for v in [5 | (3 << 16), lo(addr), hi(addr), lo(seq)] {
                        self.w(v);
                    }
                    if flags & B64 != 0 {
                        for v in [5 | (3 << 16), lo(addr + 4), hi(addr + 4), hi(seq)] {
                            self.w(v);
                        }
                    }
                    if flags & INT != 0 {
                        self.w(6);
                        self.w(0);
                    }
                }
                _ => {
                    self.w(packet3(0x49, 6));
                    self.w((1 << 22) | (1 << 21) | (3 << 25) | 0x14 | (5 << 8));
                    self.w((if flags & B64 != 0 { 2 } else { 1 } << 29) | (if flags & INT != 0 { 2 } else { 0 } << 24));
                    for v in [lo(addr), hi(addr), lo(seq), hi(seq), 0] {
                        self.w(v);
                    }
                }
            }
        }
        fn amdgpu_fence_emit(&mut self, flags: u32) -> u32 {
            self.sync_seq = self.sync_seq.wrapping_add(1);
            let s = self.sync_seq;
            self.emit_fence(FENCE_AT, u64::from(s), flags | INT);
            s
        }
        fn emit_hdp_flush(&mut self) {
            match self.ty {
                Type::Sdma => self.poll(8 | (1 << 26) | (3 << 28), HDP_DONE << 2, HDP_REQ << 2, self.pipe_bit, self.pipe_bit, 10),
                t => {
                    let eng = u32::from(t == Type::Gfx);
                    self.wait_reg_mem(eng, 0, 1, HDP_REQ, HDP_DONE, self.pipe_bit, self.pipe_bit, 0x20)
                }
            }
        }
        fn emit_mem_sync(&mut self) {
            match self.ty {
                Type::Sdma => {
                    let g = (1 << 14) | (1 << 15) | (1 << 5) | (1 << 9) | (1 << 8) | (1 << 7) | 1;
                    for v in [17, 0, g << 16, g >> 16, 0] {
                        self.w(v);
                    }
                }
                _ => {
                    let g = (1 << 14) | (1 << 15) | (1 << 9) | (1 << 8) | (1 << 7) | (1 << 5) | (1 << 4) | 1;
                    for v in [packet3(0x58, 6), 0, 0xFFFF_FFFF, 0xFF_FFFF, 0, 0, 0xA, g] {
                        self.w(v);
                    }
                }
            }
        }
        fn emit_ib(&mut self, vmid: u32, addr: u64, len: u32) {
            match self.ty {
                Type::Sdma => {
                    self.insert_nop((2u64.wrapping_sub(self.wptr) & 7) as u32);
                    for v in [4 | ((vmid & 0xF) << 16), lo(addr) & 0xFFFF_FFE0, hi(addr), len, 0, 0] {
                        self.w(v);
                    }
                }
                t => {
                    let valid = if t == Type::Compute { 1 << 23 } else { 0 };
                    for v in [packet3(0x3F, 2), lo(addr), hi(addr), valid | len | (vmid << 24)] {
                        self.w(v);
                    }
                }
            }
        }

        /// amdgpu_ib_schedule with amdgpu_vm_flush. (VM seq, job seq).
        pub fn amdgpu_ib_schedule(&mut self, job: &Job) -> (Option<u32>, u32) {
            let need_ctx_switch = self.current_ctx != job.ctx;
            let mut need_pipe_sync = job.explicit || need_ctx_switch || (job.vmid != 0 && job.vm_needs_flush);
            let cleaner_needed = job.cleaner && self.ty != Type::Sdma;
            let mut vm = None;
            if job.vm_needs_flush || job.pasid_needed || cleaner_needed {
                let patch = self.init_cond_exec();
                if need_pipe_sync {
                    self.emit_pipeline_sync();
                    need_pipe_sync = false;
                }
                if cleaner_needed {
                    self.w(packet3(0xD2, 0));
                    self.w(0);
                }
                if job.vm_needs_flush {
                    self.emit_vm_flush(job.vmid, job.pd);
                }
                if job.pasid_needed {
                    self.emit_wreg(LUT + job.vmid, job.pasid);
                }
                vm = Some(self.amdgpu_fence_emit(0));
                self.patch_cond_exec(patch);
            }
            if need_pipe_sync {
                self.emit_pipeline_sync();
            }
            if job.mem_sync {
                self.emit_mem_sync();
            }
            let cond = self.init_cond_exec();
            self.emit_hdp_flush();
            if self.ty == Type::Gfx {
                let dw2 = 0x8000_0000 | if need_ctx_switch { 0x8001 | 0x0100_0000 | 0x10002 } else { 0 };
                for v in [packet3(0x28, 1), dw2, 0] {
                    self.w(v);
                }
            }
            for &(a, l) in job.ibs {
                self.emit_ib(job.vmid, a, l);
            }
            if let Some((a, s)) = job.uf {
                self.emit_fence(a, s, B64);
            }
            let seq = self.amdgpu_fence_emit(0);
            self.patch_cond_exec(cond);
            self.current_ctx = job.ctx;
            let mask: u64 = if self.ty == Type::Sdma { 0xF } else { 0xFF };
            let count = (mask + 1 - (self.wptr & mask)) & mask;
            if count != 0 {
                self.insert_nop(count as u32);
            }
            (vm, seq)
        }
    }
}

#[test]
fn the_builder_equals_the_second_transcription_over_random_jobs() {
    let mut rng = Rng::new(45);
    for case in 0..3000 {
        let ty = [linux::Type::Gfx, linux::Type::Compute, linux::Type::Sdma][rng.below(3) as usize];
        let vmid = rng.below(16) as u8;
        let n = 1 + rng.below(4) as usize;
        let ibs: Vec<Ib> = (0..n).map(|_| Ib { addr: (rng.below(1 << 30) << 5) | 0x1_0000_0000, len_dw: 1 + rng.below(0x1000) as u32 }).collect();
        let li: Vec<(u64, u32)> = ibs.iter().map(|i| (i.addr, i.len_dw)).collect();
        let flush = vmid != 0 && rng.chance(70);
        let pasid = rng.chance(40).then(|| rng.below(1 << 16) as u32);
        let uf = rng.chance(50).then(|| (rng.below(1 << 40) << 3, rng.next()));
        let (wptr, seq, cur, ctx) = (rng.below(1 << 20), rng.next() as u32, rng.below(3), rng.below(3));
        let (inv, bit, burst) = (rng.below(17) as u32, 1 << rng.below(12), rng.chance(50));
        let j = Job { vmid, vm: vmid != 0, ibs: &ibs, ctx, explicit_sync: rng.chance(20), flush: flush.then_some(PD + (rng.below(1 << 20) << 12)), pasid, cleaner: rng.chance(10), mem_sync: rng.chance(30), secure: false, user_fence: uf };
        let mut l = linux::Ring { ty, ring: Vec::new(), wptr, sync_seq: seq, current_ctx: cur, pipe_bit: bit, inv_eng: inv, burst_nop: burst };
        let lj = linux::Job { vmid: u32::from(vmid), ibs: &li, ctx, explicit: j.explicit_sync, vm_needs_flush: flush, pd: j.flush.unwrap_or(0), pasid_needed: pasid.is_some(), pasid: pasid.unwrap_or(0), cleaner: j.cleaner, mem_sync: j.mem_sync, uf };
        let (vm_seq, job_seq) = l.amdgpu_ib_schedule(&lj);
        let funcs: Box<dyn RingFuncs> = match ty {
            linux::Type::Gfx => Box::new(Gfx12Funcs { hdp_bit: bit, ..gfx(Gfx12Ring::Gfx, inv, bit) }),
            linux::Type::Compute => Box::new(gfx(Gfx12Ring::Compute, inv, bit)),
            linux::Type::Sdma => Box::new(Sdma7Funcs { burst_nop: burst, hdp_bit: bit, ..sdma(burst, inv) }),
        };
        let f = jobframe::schedule(funcs.as_ref(), &now(wptr, seq, cur), &j).unwrap_or_else(|e| panic!("case {case}: {e:?}"));
        assert_eq!(f.words, l.ring, "case {case}");
        assert_eq!((f.vm_seq, f.seq, f.after.sync_seq, f.after.current_ctx, f.after.wptr), (vm_seq, job_seq, l.sync_seq, l.current_ctx, l.wptr), "case {case}");
        // The frame stays inside amdgpu_ring_alloc's reservation and ends on the fetch size.
        assert!(f.body_dw as u64 <= jobframe::alloc_dw(funcs.as_ref(), n), "case {case}");
        assert_eq!(f.after.wptr & funcs.align_mask(), 0, "case {case}");
    }
}
