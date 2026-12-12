//! Wave 46, item JB: the job half's edges on the fake card (the rig: `ktests_rdna4jobrig`):
//!
//! - `priv_write`: a client's IB that writes a privileged register stops its queue with the CP's entry; that job
//!   ends ETIME, its context is guilty (a later job of it ECANCELED), the queue takes no more jobs, every other
//!   ring goes on and the card is not called hung; a client's state packets run;
//! - `hang`: a job that never ends raises the card's hang flag once after Linux's 2 s, every job ends, nothing is
//!   written to the card after the verdict, later submissions answer ENODEV;
//! - `vmid_wait`: with all seven of GFXHUB's VMIDs busy the next VM's job waits in the queue and runs once one ended;
//! - `deps`: a dependency on the entity's own job on its ring counts as met (the frame's explicit sync);
//! - `full_ring`: a frame that does not fit waits and never overwrites what the engine has not read;
//! - `refused_frame`: a frame that would ask another ring's invalidation engine is refused before it goes out.

use crate::ktests_rdna4jobrig::*;
use crate::rdna4::jobcard::JobCard;
use crate::rdna4::jobfake::FakeCard;
use crate::rdna4::jobhalf::JobHalf;
use crate::rdna4::jobpick::{COMP_HIGH, GFX};
use crate::rdna4::jobring::{Funcs, Queue};
use crate::gpucore::psp::Hw;
use crate::rdna4::host::Host;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use drm::fence;
use drm::gpu::GpuVm;
use drm::job::SchedPriority;
use drm::uapi::{AMDGPU_HW_IP_COMPUTE, AMDGPU_HW_IP_GFX};
use ktest::kassert;
use linux::ab::errno_more::ECANCELED;
use linux::errno::{ENODEV, ETIME};
use rdna4_core::gc12ring as rg;
use rdna4_core::mes12::KERNEL_QUEUES;
use rdna4_core::{hub41, vmid12};

const NORMAL: SchedPriority = SchedPriority::Normal;

pub(crate) fn priv_write() -> ktest::TestResult {
    let mut r = rig(0x70)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let (a, b) = (Ctx::new(), Ctx::new());
    let ea = a.entity(AMDGPU_HW_IP_COMPUTE, NORMAL);
    // radeonsi's kind of state first: it runs.
    let mut ok = alloc::vec![amdgpu_fmt::pm4::packet3(amdgpu_fmt::pm4::op::SET_CONTEXT_REG, 1), 0x20, 6];
    ok.extend(write_ib(0)?);
    let e0 = submit(&h, &vm, ea.clone(), alloc::vec![vm.ib(&card, 0, &ok)?], Vec::new(), None)?;
    settle(&h, &[&e0], 10)?;
    kassert!(status(&e0) == RAN && wrote(&vm, &card, 0), "a client's state packets halted the queue: {}", model_lines(&card));
    // VMID 7's page-table base: the kernel's frames write it, a client's IB never may.
    let base = p.n.byte(vmid12::base_regs(&hub41::GC, 7).0).ok_or("no base register")? / 4;
    let mut bad = Vec::new();
    amdgpu_fmt::gfx12::frame::wreg(&mut bad, amdgpu_fmt::gfx12::Gfx12Ring::Compute, base, 0xDEAD_0000);
    let (raised, writes) = card.model(|m| (m.cp.raised.len(), m.writes.len()));
    let e1 = submit(&h, &vm, ea.clone(), alloc::vec![vm.ib(&card, 1, &bad)?], Vec::new(), None)?;
    settle(&h, &[&e1], 10)?;
    kassert!(status(&e1) == -(ETIME as i32), "the privileged write's job: status {}", status(&e1));
    kassert!(a.guilty.load(core::sync::atomic::Ordering::Acquire), "its context is not guilty");
    let entries: Vec<(u8, u8)> = card.model(|m| m.cp.raised[raised..].to_vec());
    kassert!(entries.iter().any(|x| x.0 == rg::SRC_PRIV_REG), "no privileged-register entry: {entries:?}");
    kassert!(card.model(|m| m.refused.iter().any(|x| x.contains("Illegal register access"))), "{}", model_lines(&card));
    let stopped: Vec<String> = h.with_inner(|i| i.rings.iter().filter(|r| r.dead.is_some()).map(|r| r.name.clone()).collect());
    kassert!(stopped.len() == 1, "stopped rings: {stopped:?}");
    // The context's later job ends unrun; another context's jobs run on the gfx ring and on a living compute ring.
    let e2 = submit(&h, &vm, a.entity(AMDGPU_HW_IP_GFX, NORMAL), alloc::vec![vm.ib(&card, 2, &write_ib(2)?)?], Vec::new(), None)?;
    let e3 = submit(&h, &vm, b.entity(AMDGPU_HW_IP_GFX, NORMAL), alloc::vec![vm.ib(&card, 3, &write_ib(3)?)?], Vec::new(), None)?;
    let e4 = submit(&h, &vm, b.entity(AMDGPU_HW_IP_COMPUTE, NORMAL), alloc::vec![vm.ib(&card, 4, &write_ib(4)?)?], Vec::new(), None)?;
    settle(&h, &[&e2, &e3, &e4], 10)?;
    kassert!(status(&e2) == -(ECANCELED as i32) && !wrote(&vm, &card, 2), "the guilty context's later job: status {}", status(&e2));
    kassert!(status(&e3) == RAN && status(&e4) == RAN && wrote(&vm, &card, 3) && wrote(&vm, &card, 4), "the other context's jobs: {} {}", status(&e3), status(&e4));
    kassert!(!p.hang.is_lost() && card.refused() == 0, "the card was called hung, or the rule refused {}", card.refused());
    // The client's write never reached a register: the model saw no write of the base from it.
    kassert!(card.model(|m| m.writes[writes..].iter().all(|w| w.0 / 4 != base)), "the base register was written by the CPU");
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.priv_write", Safe, priv_write);

pub(crate) fn hang() -> ktest::TestResult {
    let mut r = rig(0x71)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let (a, b) = (Ctx::new(), Ctx::new());
    let ea = submit(&h, &vm, a.entity(AMDGPU_HW_IP_GFX, NORMAL), alloc::vec![vm.ib(&card, 0, &stuck_ib(0))?], Vec::new(), None)?;
    // On its ring, and the engine seen reading its frame up to the IB that waits: the last progress (the watch
    // counts the read pointer's moves, row `job-timeout-rule`).
    h.round();
    h.round();
    // A second ring's job that does not end either, one second later.
    card.model(|m| m.delay_us(1_000_000));
    let eb = submit(&h, &vm, b.entity(AMDGPU_HW_IP_COMPUTE, NORMAL), alloc::vec![vm.ib(&card, 1, &stuck_ib(1))?], Vec::new(), None)?;
    for _ in 0..4 {
        h.round();
    }
    kassert!(!fence::is_signaled(&ea.finished) && !p.hang.is_lost(), "before the timeout");
    // Just under Linux's 2 s for the first job nothing happens, past it the card hung.
    card.model(|m| m.delay_us(999_000));
    h.round();
    kassert!(!p.hang.is_lost(), "called hung before 2 s");
    card.model(|m| m.delay_us(2_000));
    let hooks = p.table.of(p.key).names().len();
    // The late job's IB is in place before (writing it flushes HDP, the test's CPU write, not the job half's).
    let late_ib = vm.ib(&card, 2, &write_ib(2)?)?;
    let (writes, bells) = card.model(|m| (m.writes.len(), m.cp.doorbells.len()));
    h.round();
    kassert!(p.hang.is_lost(), "no hang after 2 s: {}", h.describe().join("\n"));
    kassert!(status(&ea) == -(ETIME as i32) && a.guilty.load(core::sync::atomic::Ordering::Acquire), "the hung job: {}", status(&ea));
    kassert!(status(&eb) == -(ECANCELED as i32) && !b.guilty.load(core::sync::atomic::Ordering::Acquire), "the other ring's job: {}", status(&eb));
    // Once only: a second verdict says nothing new.
    kassert!(!p.hang.lost(0, "a second verdict"), "the flag was raised twice");
    let late = submit(&h, &vm, b.entity(AMDGPU_HW_IP_GFX, NORMAL), alloc::vec![late_ib], Vec::new(), None);
    kassert!(late.as_ref().is_err_and(|e| e.contains(&format!("errno {ENODEV}"))), "a submission after the hang: {:?}", late.as_ref().err());
    for _ in 0..4 {
        h.round();
    }
    // Nothing switched off, nothing rung, the hooks as they were; both jobs held for the card.
    let after = card.model(|m| (m.writes.len(), m.cp.doorbells.len()));
    let new: Vec<(u32, u32)> = card.model(|m| m.writes[writes..].to_vec());
    kassert!(after == (writes, bells), "writes or doorbells after the verdict: {:?} -> {after:?}: {new:x?}", (writes, bells));
    kassert!(p.table.of(p.key).names().len() == hooks && h.with_inner(|i| i.grave.len()) == 2, "hooks or held jobs");
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.hang", Safe, hang);

pub(crate) fn vmid_wait() -> ktest::TestResult {
    let mut r = rig(0x72)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let cx = Ctx::new();
    let mut vms = Vec::new();
    let mut ends = Vec::new();
    // Seven VMs with a job each that does not end: six on the normal compute rings, one on gfx.
    for k in 0..7u64 {
        let v = vm(&p)?;
        let ip = if k == 6 { AMDGPU_HW_IP_GFX } else { AMDGPU_HW_IP_COMPUTE };
        ends.push(submit(&h, &v, cx.entity(ip, NORMAL), alloc::vec![v.ib(&card, 0, &stuck_ib(0))?], Vec::new(), None)?);
        vms.push(v);
    }
    h.round();
    let busy: usize = h.with_inner(|i| i.rings.iter().map(|r| r.on.len()).sum());
    kassert!(busy == 7, "jobs on rings: {busy}");
    // The eighth VM on the empty high-priority ring: no VMID is idle, so it waits.
    let last = vm(&p)?;
    let e8 = submit(&h, &last, cx.entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::High), alloc::vec![last.ib(&card, 0, &write_ib(0)?)?], Vec::new(), None)?;
    for _ in 0..3 {
        h.round();
    }
    kassert!(!fence::is_signaled(&e8.scheduled), "the eighth VM's job ran with every VMID busy");
    // The gfx job ends and frees its VMID, but the waiting job waits for the least recently used VMID's job
    // (`amdgpu_vmid_grab_idle`'s `ring->vmid_wait`, for fairness): still not on its ring.
    unstick(&vms[6], &card, 0)?;
    kassert!(repoll(&card, KERNEL_QUEUES[GFX].doorbell), "the gfx doorbell");
    settle(&h, &[&ends[6]], 10)?;
    h.round();
    kassert!(!fence::is_signaled(&e8.scheduled), "the eighth VM's job did not wait for the VMID it was told to");
    // The first VM's job (VMID 7, the first grabbed, on comp_1.1.0) ends: the eighth runs.
    unstick(&vms[0], &card, 0)?;
    kassert!(repoll(&card, KERNEL_QUEUES[1].doorbell), "comp_1.1.0's doorbell");
    settle(&h, &[&ends[0], &e8], 10)?;
    kassert!(status(&e8) == RAN && wrote(&last, &card, 0), "the eighth job: {}", status(&e8));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.vmid_wait", Safe, vmid_wait);

pub(crate) fn deps() -> ktest::TestResult {
    let mut r = rig(0x73)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let e = Ctx::new().entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::High);
    let ea = submit(&h, &vm, e.clone(), alloc::vec![vm.ib(&card, 0, &stuck_ib(0))?], Vec::new(), None)?;
    h.round();
    let eb = submit(&h, &vm, e, alloc::vec![vm.ib(&card, 1, &write_ib(1)?)?], alloc::vec![ea.finished.clone()], None)?;
    h.round();
    kassert!(fence::is_signaled(&eb.scheduled) && !fence::is_signaled(&ea.finished), "the dependent job waits for its dependency's end instead of going on its ring");
    unstick(&vm, &card, 0)?;
    kassert!(repoll(&card, KERNEL_QUEUES[COMP_HIGH].doorbell), "the doorbell");
    settle(&h, &[&ea, &eb], 10)?;
    kassert!(status(&ea) == RAN && status(&eb) == RAN && wrote(&vm, &card, 1), "{} {}", status(&ea), status(&eb));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.deps", Safe, deps);

/// The ring's memory as the card reads it.
fn ring_words(h: &JobHalf, card: &FakeCard, ri: usize) -> Result<Vec<u8>, String> {
    let at = h.with_inner(|i| match i.rings[ri].queue {
        Queue::Cp(q) => Some(q.ring_sys),
        Queue::Sdma(_) => None,
    });
    let at = at.ok_or("not a CP ring")?;
    let mut b = alloc::vec![0u8; crate::rdna4::ringops::RING_DW as usize * 4];
    kassert!(card.model(|m| m.sys_read(at, &mut b)), "the ring's pages");
    Ok(b)
}

pub(crate) fn full_ring() -> ktest::TestResult {
    let mut r = rig(0x74)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let e = Ctx::new().entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::High);
    let ea = submit(&h, &vm, e.clone(), alloc::vec![vm.ib(&card, 0, &stuck_ib(0))?], Vec::new(), None)?;
    h.round();
    // The engine as if it had read only the frame's first dwords: little room on the ring.
    let (rptr_sys, wptr) = h.with_inner(|i| match i.rings[COMP_HIGH].queue {
        Queue::Cp(q) => (i.mes.place.slot_sys(q.slots.rptr), i.rings[COMP_HIGH].now.wptr),
        Queue::Sdma(_) => (0, 0),
    });
    let mut real = [0u8; 4];
    kassert!(card.model(|m| m.sys_read(rptr_sys, &mut real)), "the read pointer's slot");
    let behind = (wptr as u32).wrapping_sub(1900);
    kassert!(card.model(|m| m.sys_write(rptr_sys, &behind.to_le_bytes())), "the read pointer's slot");
    let before = ring_words(&h, &card, COMP_HIGH)?;
    let eb = submit(&h, &vm, e, alloc::vec![vm.ib(&card, 1, &write_ib(1)?)?], Vec::new(), None)?;
    for _ in 0..3 {
        h.round();
    }
    kassert!(!fence::is_signaled(&eb.scheduled) && ring_words(&h, &card, COMP_HIGH)? == before, "a frame went on a ring with no room for it");
    // The engine read on: the frame goes out.
    kassert!(card.model(|m| m.sys_write(rptr_sys, &real)), "the read pointer's slot");
    h.round();
    kassert!(fence::is_signaled(&eb.scheduled), "the waiting frame did not go out once there was room");
    unstick(&vm, &card, 0)?;
    kassert!(repoll(&card, KERNEL_QUEUES[COMP_HIGH].doorbell), "the doorbell");
    settle(&h, &[&ea, &eb], 10)?;
    kassert!(status(&ea) == RAN && status(&eb) == RAN, "{} {}", status(&ea), status(&eb));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.full_ring", Safe, full_ring);

pub(crate) fn refused_frame() -> ktest::TestResult {
    let mut r = rig(0x75)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    // The gfx ring's frame builder told another ring's engine (comp_1.0.0's, 1).
    h.with_inner(|i| {
        if let Funcs::Cp(f) = &mut i.rings[GFX].funcs {
            f.vm.inv_eng = 1;
        }
    });
    let before = ring_words(&h, &card, GFX)?;
    let bells = card.model(|m| m.cp.doorbells.len());
    let e = submit(&h, &vm, Ctx::new().entity(AMDGPU_HW_IP_GFX, NORMAL), alloc::vec![vm.ib(&card, 0, &write_ib(0)?)?], Vec::new(), None)?;
    settle(&h, &[&e], 5)?;
    kassert!(status(&e) == -(linux::errno::EINVAL as i32), "the refused frame's job: {}", status(&e));
    kassert!(ring_words(&h, &card, GFX)? == before && card.model(|m| m.cp.doorbells.len()) == bells, "a refused frame reached the ring or its doorbell");
    kassert!(!wrote(&vm, &card, 0) && card.refused() == 0, "the IB ran");
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.refused_frame", Safe, refused_frame);

pub(crate) fn fault_stall() -> ktest::TestResult {
    let mut r = rig(0x76)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let cx = Ctx::new();
    // A write to an address the VM does not map: the compute engine stops at it (CPC, client 5).
    let mut bad = Vec::new();
    amdgpu_fmt::gfx12::ib_test(&mut bad, VA + 16 * P).map_err(|e| format!("{e:?}"))?;
    let e = submit(&h, &vm, cx.entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::High), alloc::vec![vm.ib(&card, 0, &bad)?], Vec::new(), None)?;
    h.round();
    h.round();
    kassert!(!fence::is_signaled(&e.finished) && p.rt.faults.count() == 1, "the fault: {} noted, job ended {}", p.rt.faults.count(), fence::is_signaled(&e.finished));
    let seen = vm.vm.last_fault();
    kassert!(seen.is_some_and(|f| f.addr == VA + 16 * P), "the VM's last fault: {seen:?}");
    // Within the grace nothing ends; past it the queue counts as stopped there.
    card.model(|m| m.delay_us(4_000));
    h.round();
    kassert!(!fence::is_signaled(&e.finished), "ended inside the grace");
    card.model(|m| m.delay_us(2_000));
    h.round();
    kassert!(status(&e) == -(ETIME as i32) && cx.guilty.load(core::sync::atomic::Ordering::Acquire), "the faulted job: {}", status(&e));
    kassert!(!p.hang.is_lost() && h.with_inner(|i| i.rings[COMP_HIGH].dead.is_some()), "the card was called hung or the queue still takes jobs");
    // The other compute rings take another context's jobs.
    let e2 = submit(&h, &vm, Ctx::new().entity(AMDGPU_HW_IP_COMPUTE, NORMAL), alloc::vec![vm.ib(&card, 1, &write_ib(1)?)?], Vec::new(), None)?;
    settle(&h, &[&e2], 10)?;
    kassert!(status(&e2) == RAN && wrote(&vm, &card, 1), "{}", status(&e2));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.fault_stall", Safe, fault_stall);

pub(crate) fn stop() -> ktest::TestResult {
    let mut r = rig(0x77)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let e = Ctx::new().entity(AMDGPU_HW_IP_GFX, NORMAL);
    let ea = submit(&h, &vm, e.clone(), alloc::vec![vm.ib(&card, 0, &stuck_ib(0))?], Vec::new(), None)?;
    h.round();
    let held = h.stop();
    kassert!(held.len() == 1 && status(&ea) == -(ECANCELED as i32), "held {}, the running job {}", held.len(), status(&ea));
    let late = submit(&h, &vm, e, alloc::vec![vm.ib(&card, 1, &write_ib(1)?)?], Vec::new(), None);
    kassert!(late.is_err() && !p.hang.is_lost(), "a submission after the stop");
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.stop", Safe, stop);
