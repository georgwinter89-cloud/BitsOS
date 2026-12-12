//! Wave 46, item JB: the job half's bounds on the fake card (the rig: `ktests_rdna4jobrig`), each the one test
//! that fails when its check is gone:
//!
//! - `sdma_full`: on SDMA0 a frame that does not fit waits and never overwrites what the engine has not read;
//! - `commit_full`: `JobRing::commit` itself refuses a frame that does not fit, on a CP ring and on SDMA0, before a
//!   dword is written or a doorbell rung;
//! - `fallback`: a job whose entries never reach the hooks ends half a second after the last look (row
//!   `job-fence-fallback`);
//! - `uf_slots`: with every user-fence slot of the pool taken, a job with a user fence waits, and runs once one is
//!   free;
//! - `credit`: three jobs for one ring: two in flight, the third waits for the first's end;
//! - `broken_vm`: a job of a VM the backend broke (a table store the card did not take) ends EIO unrun;
//! - `uf_lost`: a user fence the ring did not write ends its job EIO and leaves the program's object untouched;
//! - `gfx_fault`: a VM fault of the gfx engine (CPG) is told to the job's VM, and its job goes on to its end.

use crate::ktests_rdna4jobhalf::UfMem;
use crate::ktests_rdna4jobrig::*;
use crate::gpucore::psp::Hw;
use crate::rdna4::host::{Card, Host};
use crate::rdna4::jobcard::JobCard;
use crate::rdna4::jobfake::FakeCard;
use crate::rdna4::jobhalf::JobHalf;
use crate::rdna4::jobpick::{COMP_HIGH, GFX, SDMA0};
use crate::rdna4::jobring::Queue;
use crate::rdna4::jobround::FALLBACK_US;
use crate::rdna4::jobstart::{self, Start};
use crate::rdna4::ringops::RING_DW;
use crate::rdna4::sdmaq::{QStop, lay};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use drm::fence;
use drm::gpu::{GpuVm, PtOp};
use drm::job::{SchedPriority, UserFence};
use drm::uapi::{AMDGPU_HW_IP_COMPUTE, AMDGPU_HW_IP_DMA, AMDGPU_HW_IP_GFX};
use ksync::SpinLock;
use ktest::kassert;
use linux::errno::EIO;
use rdna4_core::fault12::st;
use rdna4_core::hub41::Kind;
use rdna4_core::mes12::KERNEL_QUEUES;

const NORMAL: SchedPriority = SchedPriority::Normal;
const UF_VALUE: u64 = 0x0B5E_55ED_0000_0047;

/// SDMA0's ring memory as the engine reads it.
fn sdma_ring(h: &JobHalf, card: &FakeCard) -> Result<Vec<u8>, String> {
    let at = h.with_inner(|i| i.sdma.place.sys + lay::ring(0));
    let mut b = alloc::vec![0u8; RING_DW as usize * 4];
    kassert!(card.model(|m| m.sys_read(at, &mut b)), "SDMA0's ring pages");
    Ok(b)
}

/// SDMA0's read-pointer and fence slots (system addresses), its write pointer in dwords and its front job's fence.
fn sdma_slots(h: &JobHalf) -> Option<(u64, u64, u64, u32)> {
    h.with_inner(|i| {
        let q = i.sdma.q.first()?;
        let seq = i.rings[SDMA0].on.front()?.seq;
        Some((i.sdma.place.slot_sys(q.slots.rptr), i.sdma.place.slot_sys(q.slots.fence), q.wptr(), seq))
    })
}

pub(crate) fn sdma_full() -> ktest::TestResult {
    let mut r = rig(0xB0)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let e = Ctx::new().entity(AMDGPU_HW_IP_DMA, NORMAL);
    let ea = submit(&h, &vm, e.clone(), alloc::vec![vm.ib(&card, 0, &sdma_ib(0, 0x5D7A_0001)?)?], Vec::new(), None)?;
    h.round();
    let (rptr_at, fence_at, wptr, seq) = sdma_slots(&h).ok_or("SDMA0's job is not on its ring")?;
    // As if the engine had read little of the ring and not reached the job's fence: no room for a second frame.
    let (mut rptr, mut fence_now) = ([0u8; 8], [0u8; 4]);
    kassert!(card.model(|m| m.sys_read(rptr_at, &mut rptr) && m.sys_read(fence_at, &mut fence_now)), "SDMA0's slots");
    let behind = wptr.wrapping_sub(RING_DW - 16).wrapping_mul(4);
    kassert!(card.model(|m| m.sys_write(rptr_at, &behind.to_le_bytes()) && m.sys_write(fence_at, &seq.wrapping_sub(1).to_le_bytes())), "SDMA0's slots");
    let before = sdma_ring(&h, &card)?;
    let eb = submit(&h, &vm, e, alloc::vec![vm.ib(&card, 1, &sdma_ib(1, 0x5D7A_0002)?)?], Vec::new(), None)?;
    for _ in 0..3 {
        h.round();
    }
    kassert!(!fence::is_signaled(&eb.scheduled) && sdma_ring(&h, &card)? == before, "a frame went on SDMA0 with no room for it");
    // The engine read on: the first job ends, the second goes out.
    kassert!(card.model(|m| m.sys_write(rptr_at, &rptr) && m.sys_write(fence_at, &fence_now)), "SDMA0's slots");
    settle(&h, &[&ea, &eb], 10)?;
    kassert!(status(&ea) == RAN && status(&eb) == RAN && vm.get(&card, P + 16) == 0x5D7A_0002, "{} {}", status(&ea), status(&eb));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.sdma_full", Safe, sdma_full);

/// `commit` of `words` on ring `ri`, as the job half calls it.
fn commit(h: &JobHalf, ri: usize, words: &[u32]) -> Option<Result<u64, QStop>> {
    h.with_inner(|i| {
        let mut res = None;
        let ok = {
            let crate::rdna4::jobround::Inner { rings, card, mes, sdma, .. } = i;
            card.with(&mut |c| res = Some(rings[ri].commit(c, &mes.place, sdma, words)))
        };
        if ok { res } else { None }
    })
}

pub(crate) fn commit_full() -> ktest::TestResult {
    let mut r = rig(0xB1)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let cx = Ctx::new();
    let ea = submit(&h, &vm, cx.entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::High), alloc::vec![vm.ib(&card, 0, &stuck_ib(0))?], Vec::new(), None)?;
    let eb = submit(&h, &vm, cx.entity(AMDGPU_HW_IP_DMA, NORMAL), alloc::vec![vm.ib(&card, 1, &sdma_ib(1, 1)?)?], Vec::new(), None)?;
    h.round();
    let (cp_rptr, wptr) = h.with_inner(|i| match i.rings[COMP_HIGH].queue {
        Queue::Cp(q) => (i.mes.place.slot_sys(q.slots.rptr), i.rings[COMP_HIGH].now.wptr),
        Queue::Sdma(_) => (0, 0),
    });
    let (sdma_rptr, _, sdma_wptr, _) = sdma_slots(&h).ok_or("SDMA0's job is not on its ring")?;
    let cp_behind = (wptr as u32).wrapping_sub(RING_DW as u32 - 8);
    let sdma_behind = sdma_wptr.wrapping_sub(RING_DW - 16).wrapping_mul(4);
    kassert!(card.model(|m| m.sys_write(cp_rptr, &cp_behind.to_le_bytes()) && m.sys_write(sdma_rptr, &sdma_behind.to_le_bytes())), "the read pointers' slots");
    let (writes, cp_bells, sdma_before) = (card.model(|m| m.writes.len()), card.model(|m| m.cp.doorbells.len()), sdma_ring(&h, &card)?);
    let words = alloc::vec![amdgpu_fmt::pm4::PAD; 64];
    let cp = commit(&h, COMP_HIGH, &words);
    let sdma = commit(&h, SDMA0, &alloc::vec![0u32; 64]);
    kassert!(matches!(cp, Some(Err(QStop::Ring(_)))) && matches!(sdma, Some(Err(QStop::Ring(_)))), "a frame over unread dwords: cp {cp:?}, sdma {sdma:?}");
    kassert!(card.model(|m| m.writes.len()) == writes && card.model(|m| m.cp.doorbells.len()) == cp_bells && sdma_ring(&h, &card)? == sdma_before, "a refused commit wrote the ring or rang its doorbell");
    // Room again: the stuck job ends, the rings are as the job half left them.
    kassert!(card.model(|m| m.sys_write(cp_rptr, &(wptr as u32).to_le_bytes())), "the read pointer's slot");
    unstick(&vm, &card, 0)?;
    kassert!(repoll(&card, KERNEL_QUEUES[COMP_HIGH].doorbell), "the doorbell");
    settle(&h, &[&ea, &eb], 10)?;
    kassert!(status(&ea) == RAN && status(&eb) == RAN, "{} {}", status(&ea), status(&eb));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.commit_full", Safe, commit_full);

/// The fake card with its IH entries held back from the hooks while `deaf` is set: lost entries for the job half.
struct Deaf<'a, 'r> {
    card: &'a FakeCard<'r>,
    deaf: AtomicBool,
}

impl JobCard for Deaf<'_, '_> {
    fn with(&self, f: &mut dyn FnMut(&mut dyn Card)) -> bool {
        self.card.with(f)
    }
    fn pump_on(&self, c: &mut dyn Card) {
        if !self.deaf.load(Ordering::Acquire) {
            self.card.pump_on(c);
        }
    }
    fn refused(&self) -> u32 {
        self.card.refused()
    }
}

#[inline(never)]
fn on_deaf<'c, 'r: 'c>(p: &mut Parts<'r>, card: &'c Deaf<'c, 'r>) -> Result<JobHalf<'c>, String> {
    let parts = jobstart::take(p.s)?;
    let s = Start { rt: p.rt, card: Box::new(card), hang: p.hang, index: 0, n: p.n.clone(), hdp: p.hdp, table: p.table, key: p.key };
    jobstart::start(parts, s).map(|x| x.0).map_err(|(e, lines)| format!("{e}\n{}", lines.join("\n")))
}

pub(crate) fn fallback() -> ktest::TestResult {
    let mut r = rig(0xB2)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let deaf = Deaf { card: &card, deaf: AtomicBool::new(false) };
    let h = on_deaf(&mut p, &deaf)?;
    let vm = vm(&p)?;
    // The rungs heard their entries; from here on none reaches the hooks.
    deaf.deaf.store(true, Ordering::Release);
    let e = submit(&h, &vm, Ctx::new().entity(AMDGPU_HW_IP_GFX, NORMAL), alloc::vec![vm.ib(&card, 0, &stuck_ib(0))?], Vec::new(), None)?;
    h.round();
    h.round();
    unstick(&vm, &card, 0)?;
    kassert!(repoll(&card, KERNEL_QUEUES[GFX].doorbell), "the gfx doorbell");
    h.round();
    kassert!(!fence::is_signaled(&e.finished), "the job ended with no entry and before the fallback");
    card.model(|m| m.delay_us(FALLBACK_US - 1_000));
    h.round();
    kassert!(!fence::is_signaled(&e.finished), "the slot was read before half a second");
    card.model(|m| m.delay_us(2_000));
    h.round();
    kassert!(status(&e) == RAN && !p.hang.is_lost(), "the job did not end by the fallback: {}", status(&e));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.fallback", Safe, fallback);

fn user_fence() -> (Arc<UfMem>, UserFence) {
    let mem = Arc::new(UfMem(SpinLock::named("test.uf", [0; 16])));
    (mem.clone(), UserFence { mem, offset: 8, value: UF_VALUE })
}

fn held(mem: &UfMem) -> u64 {
    let b = mem.0.lock();
    u64::from_le_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]])
}

pub(crate) fn uf_slots() -> ktest::TestResult {
    let mut r = rig(0xB3)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let taken: Vec<amdgpu_fmt::wb::Slot> = h.with_inner(|i| core::iter::from_fn(|| i.pool(GFX).get().ok()).collect());
    kassert!(!taken.is_empty(), "the pool had no slot to take");
    let (mem, uf) = user_fence();
    let e = submit(&h, &vm, Ctx::new().entity(AMDGPU_HW_IP_GFX, NORMAL), alloc::vec![vm.ib(&card, 0, &write_ib(0)?)?], Vec::new(), Some(uf))?;
    for _ in 0..3 {
        h.round();
    }
    kassert!(!fence::is_signaled(&e.scheduled), "a job with a user fence went out with no slot for it: status {}", status(&e));
    h.with_inner(|i| i.free_slot(GFX, taken[0]));
    settle(&h, &[&e], 10)?;
    kassert!(status(&e) == RAN && held(&mem) == UF_VALUE, "status {}, user fence {:#x}", status(&e), held(&mem));
    h.with_inner(|i| taken[1..].iter().for_each(|s| i.free_slot(GFX, *s)));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.uf_slots", Safe, uf_slots);

pub(crate) fn credit() -> ktest::TestResult {
    let mut r = rig(0xB4)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let e = Ctx::new().entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::High);
    let mut ends = Vec::new();
    for k in 0..3u64 {
        ends.push(submit(&h, &vm, e.clone(), alloc::vec![vm.ib(&card, k, &stuck_ib(k))?], Vec::new(), None)?);
    }
    for _ in 0..3 {
        h.round();
    }
    let on = h.with_inner(|i| i.rings[COMP_HIGH].on.len());
    kassert!(on == 2 && !fence::is_signaled(&ends[2].scheduled), "jobs in flight on comp_1.0.0: {on} (Linux's credit is two)");
    for k in 0..3 {
        unstick(&vm, &card, k)?;
    }
    for _ in 0..4 {
        kassert!(repoll(&card, KERNEL_QUEUES[COMP_HIGH].doorbell), "the doorbell");
        h.round();
    }
    let all: Vec<&_> = ends.iter().collect();
    settle(&h, &all, 10)?;
    kassert!(ends.iter().all(|x| status(x) == RAN), "{:?}", ends.iter().map(status).collect::<Vec<_>>());
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.credit", Safe, credit);

pub(crate) fn broken_vm() -> ktest::TestResult {
    let mut r = rig(0xB5)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let ib = vm.ib(&card, 0, &write_ib(0)?)?;
    // The card takes no store while its memory is away: the clear's entries do not land and the VM breaks.
    let model = p.bars.take();
    let u = vm.vm.update(&[PtOp::Clear { va: VA, pages: PAGES }]);
    p.bars.put(model);
    kassert!(u.error == Some(EIO) && vm.vm.counts().3, "a store the card did not take: {:?}", u.error);
    let e = submit(&h, &vm, Ctx::new().entity(AMDGPU_HW_IP_GFX, NORMAL), alloc::vec![ib], Vec::new(), None)?;
    settle(&h, &[&e], 5)?;
    kassert!(status(&e) == -(EIO as i32) && !wrote(&vm, &card, 0), "a broken VM's job: status {}", status(&e));
    kassert!(p.rt.vms.lock().seq_and_jobs(vm.pasid).map(|x| x.1) == Some(0), "the refused job was counted on its VM");
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.broken_vm", Safe, broken_vm);

pub(crate) fn uf_lost() -> ktest::TestResult {
    let mut r = rig(0xB6)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let (mem, uf) = user_fence();
    let e = submit(&h, &vm, Ctx::new().entity(AMDGPU_HW_IP_GFX, NORMAL), alloc::vec![vm.ib(&card, 0, &stuck_ib(0))?], Vec::new(), Some(uf))?;
    h.round();
    let at = h.with_inner(|i| i.rings[GFX].on.front().and_then(|o| o.uf).map(|s| i.slot_at(GFX, s).0)).ok_or("the job has no user-fence slot")?;
    unstick(&vm, &card, 0)?;
    kassert!(repoll(&card, KERNEL_QUEUES[GFX].doorbell), "the gfx doorbell");
    let mut wrote_uf = [0u8; 8];
    kassert!(card.model(|m| m.sys_read(at, &mut wrote_uf)) && u64::from_le_bytes(wrote_uf) == UF_VALUE, "the ring did not write the user fence: {wrote_uf:x?}");
    // The slot as if the ring's write had not landed.
    kassert!(card.model(|m| m.sys_write(at, &0u64.to_le_bytes())), "the slot");
    settle(&h, &[&e], 10)?;
    kassert!(status(&e) == -(EIO as i32) && held(&mem) == 0, "status {}, the program's object {:#x}", status(&e), held(&mem));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.uf_lost", Safe, uf_lost);

pub(crate) fn gfx_fault() -> ktest::TestResult {
    let mut r = rig(0xB7)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let e = submit(&h, &vm, Ctx::new().entity(AMDGPU_HW_IP_GFX, NORMAL), alloc::vec![vm.ib(&card, 0, &stuck_ib(0))?], Vec::new(), None)?;
    h.round();
    let vmid = h.with_inner(|i| i.rings[GFX].on.front().map(|o| o.vmid)).ok_or("the gfx job is not on its ring")?;
    // The gfx engine (CPG, client 6) faults at a page the VM does not map, drops the access and goes on
    // (gfxhub_v12_0.c:423-425 sets CPG_UTCL1_ERROR_HALT_DISABLE): the card raises the fault, the queue runs.
    let bad = VA + 16 * P;
    let status_word = st::VMID.put(st::RW.put(st::CID.put(st::MAPPING_ERROR.put(0, 1), 6), 1), u32::from(vmid));
    let raised = p.bars.lend(|m| m.raise_fault(Kind::Gc, bad, status_word, true))?;
    kassert!(raised.is_ok(), "the fault: {raised:?}");
    h.round();
    kassert!(p.rt.faults.count() == 1 && vm.vm.last_fault().is_some_and(|f| f.addr == bad), "the fault was not told to the job's VM: {:?}", vm.vm.last_fault());
    // Past the compute engine's grace the gfx ring still takes jobs and its job runs to its end.
    card.model(|m| m.delay_us(10_000));
    h.round();
    kassert!(!fence::is_signaled(&e.finished) && h.with_inner(|i| i.rings[GFX].dead.is_none()), "the gfx job ended or its ring stopped at a fault CPG drops");
    unstick(&vm, &card, 0)?;
    kassert!(repoll(&card, KERNEL_QUEUES[GFX].doorbell), "the gfx doorbell");
    settle(&h, &[&e], 10)?;
    kassert!(status(&e) == RAN && !p.hang.is_lost(), "the gfx job after the fault: {}", status(&e));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.gfx_fault", Safe, gfx_fault);
