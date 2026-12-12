//! Wave 46, item JB: the job half on the fake card after RT's start ran the chain, with the runtime of
//! `cardrt::make` (the rig: `ktests_rdna4jobrig`). What the tests check cannot be seen on the screen:
//!
//! - `rungs_first`: the job half's start runs the six job rungs as its first caller and gives their window back;
//! - `rings`: a job on each of the six rings ends through the hooks' entries (two per job: the VM fence's and the
//!   job's), normal compute contexts spread over the three normal compute rings, a high-priority one on
//!   comp_1.0.0, SDMA0's job writes its value and its user fence arrives before `finished`;
//! - `flushes`: every job of a client VM flushes its VMID once, a second job of the same VM again (BitsOS's rule),
//!   the PASID entry only while the VMID's mapping is not this VM's done one;
//! - `vm_tables`: a VM the program let go with two jobs on rings stays, with its tables, until the second ended
//!   (the jobs' holds on it, `CardGpuVm::job`).
//!
//! Each phase in a function of its own and every new fake part in a box: the release run holds a test to 48 KiB.

use crate::ktests_rdna4jobrig::*;
use crate::rdna4::jobfake::FakeCard;
use crate::rdna4::jobpick::{COMP_HIGH, GFX, SDMA0};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use crate::rdna4::jobcard::JobCard;
use drm::dma_buf::Exporter;
use mm::device::Aperture;
use drm::job::{SchedPriority, UserFence};
use drm::uapi::{AMDGPU_HW_IP_COMPUTE, AMDGPU_HW_IP_DMA, AMDGPU_HW_IP_GFX};
use ksync::SpinLock;
use ktest::kassert;

/// The SDMA job's value.
const SDMA_VALUE: u32 = 0x5D7A_0046;

pub(crate) fn rungs_first() -> ktest::TestResult {
    let mut r = rig(0x80)?;
    let before = r.rt.mem.heaps.bytes();
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, lines) = p.half(&card)?;
    let passed = lines.iter().filter(|l| l.starts_with("rung job-") && l.contains(": PASS: ")).count();
    kassert!(passed == 6, "{}", lines.join("\n"));
    kassert!(lines.last().is_some_and(|l| l.starts_with("given back: the rungs' VM")), "{}", lines.join("\n"));
    kassert!(p.rt.vms.lock().is_empty() && p.rt.mem.heaps.bytes().table_used == before.table_used, "the rungs' VM or its tables stayed");
    crate::ktests_rdna4heap::whole(&p.rt.mem.heap.lock(), "after the rungs")?;
    kassert!(card.refused() == 0, "the card's rule refused {} accesses of the rungs", card.refused());
    // The session holds no live ring any more: the job half has them.
    kassert!(p.s.mes.up.is_none() && p.s.sdma.up.is_none(), "the session kept MES or SDMA");
    drop(h);
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.rungs_first", Safe, rungs_first);

/// A user fence's object: 16 bytes the CPU reads.
pub(crate) struct UfMem(pub SpinLock<[u8; 16]>);

impl Exporter for UfMem {
    fn name(&self) -> &'static str {
        "test"
    }
    fn size(&self) -> u64 {
        4096
    }
    fn aperture(&self) -> Option<Aperture> {
        None
    }
    fn page_phys(&self, _: u64) -> Option<u64> {
        None
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        let b = self.0.lock();
        b.get(off as usize..off as usize + out.len()).map(|s| out.copy_from_slice(s)).is_some()
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        let mut b = self.0.lock();
        b.get_mut(off as usize..off as usize + data.len()).map(|s| s.copy_from_slice(data)).is_some()
    }
}

#[inline(never)]
fn on_every_ring(h: &crate::rdna4::jobhalf::JobHalf, card: &FakeCard, vm: &Vm) -> ktest::TestResult {
    let cx = Ctx::new();
    let jobs = [(AMDGPU_HW_IP_GFX, SchedPriority::Normal), (AMDGPU_HW_IP_COMPUTE, SchedPriority::High), (AMDGPU_HW_IP_COMPUTE, SchedPriority::Normal), (AMDGPU_HW_IP_COMPUTE, SchedPriority::Normal), (AMDGPU_HW_IP_COMPUTE, SchedPriority::Normal)];
    let mut ends = Vec::new();
    for (k, (ip, prio)) in jobs.into_iter().enumerate() {
        let ib = vm.ib(card, k as u64, &write_ib(k as u64)?)?;
        ends.push(submit(h, vm, cx.entity(ip, prio), alloc::vec![ib], Vec::new(), None)?);
    }
    let uf_mem = Arc::new(UfMem(SpinLock::named("test.uf", [0; 16])));
    let uf = UserFence { mem: uf_mem.clone(), offset: 8, value: 0x0B5E_55ED_0000_0046 };
    let ib = vm.ib(card, 5, &sdma_ib(5, SDMA_VALUE)?)?;
    ends.push(submit(h, vm, cx.entity(AMDGPU_HW_IP_DMA, SchedPriority::Normal), alloc::vec![ib], Vec::new(), Some(uf))?);
    let before: Vec<u64> = h.with_inner(|i| i.rings.iter().map(|r| r.entries).collect());
    let all: Vec<&_> = ends.iter().collect();
    settle(h, &all, 20)?;
    for (k, e) in ends.iter().enumerate() {
        kassert!(status(e) == RAN && drm::fence::is_signaled(&e.scheduled), "job {k}: status {}", status(e));
    }
    for k in 0..5 {
        kassert!(wrote(vm, card, k), "job {k}'s IB did not write its target");
    }
    kassert!(vm.get(card, P + 5 * 16) == SDMA_VALUE, "SDMA0's IB did not write its value");
    let mut held = [0u8; 8];
    kassert!(uf_mem.read(8, &mut held) && u64::from_le_bytes(held) == 0x0B5E_55ED_0000_0046, "the user fence holds {held:x?}");
    // One job per ring, each ended by its two entries: comp_1.0.0 for the high context, the three normal ones
    // spread as `drm_sched_pick_best` spreads them over comp_1.1.0, comp_1.0.1 and comp_1.1.1.
    let (signalled, entries): (Vec<u64>, Vec<u64>) = h.with_inner(|i| (i.rings.iter().map(|r| r.watch.timeline().signalled()).collect(), i.rings.iter().map(|r| r.entries).collect()));
    kassert!(signalled.iter().all(|&s| s == 1), "jobs ended per ring: {signalled:?}");
    let grew: Vec<u64> = entries.iter().zip(&before).map(|(a, b)| a - b).collect();
    kassert!(grew.iter().all(|&g| g == 2), "entries per ring: {grew:?}");
    kassert!(h.with_inner(|i| i.rings[GFX].name == "gfx_0.0.0" && i.rings[COMP_HIGH].name == "comp_1.0.0" && i.rings[SDMA0].name == "sdma0"), "the rings' order");
    Ok(())
}

pub(crate) fn rings() -> ktest::TestResult {
    let mut r = rig(0x81)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    on_every_ring(&h, &card, &vm)?;
    // Every job's end gave its hold back: the VM goes at once.
    kassert!(p.rt.vms.lock().seq_and_jobs(vm.pasid).map(|x| x.1) == Some(0), "a job's hold on its VM stayed");
    drop(vm);
    kassert!(p.rt.vms.lock().is_empty(), "the VM stayed after its last hold");
    kassert!(card.refused() == 0 && card.model(|m| m.refused.is_empty()), "refused: card {}, model {:?}", card.refused(), card.model(|m| m.refused.clone()));
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.rings", Safe, rings);

pub(crate) fn flushes() -> ktest::TestResult {
    let mut r = rig(0x82)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let (a, b) = (vm(&p)?, vm(&p)?);
    let cx = Ctx::new();
    let e = cx.entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::Normal);
    let flushes = || card.model(|m| m.gc.vm.ring_flushes.len());
    let lut = |vmid: u8| card.model(|m| m.gc.vm.lut[0][usize::from(vmid)]);
    let run = |vm: &Vm, k: u64| -> Result<u8, String> {
        let before = flushes();
        let ib = vm.ib(&card, k, &write_ib(k)?)?;
        let end = submit(&h, vm, e.clone(), alloc::vec![ib], Vec::new(), None)?;
        settle(&h, &[&end], 10).map_err(|x| format!("{x}\n{}", model_lines(&card)))?;
        kassert!(status(&end) == RAN && wrote(vm, &card, k) && flushes() == before + 1, "job {k}: status {}, flushes {} -> {}", status(&end), before, flushes());
        Ok(card.model(|m| m.gc.vm.ring_flushes.last().map_or(0, |f| f.1)))
    };
    let vmid = run(&a, 0)?;
    kassert!(lut(vmid) == a.pasid as u16, "the first job's PASID entry");
    // The same VM right behind: flushed again (the CPU wrote the tables), the PASID entry not written again.
    card.model(|m| m.gc.vm.lut[0][usize::from(vmid)] = 0xBEEF);
    kassert!(run(&a, 1)? == vmid && lut(vmid) == 0xBEEF, "the second job of the VM: VMID or PASID entry");
    // Another VM takes the VMID (the LRU's idle end): its PASID entry is written.
    let other = run(&b, 2)?;
    kassert!(other == vmid && lut(vmid) == b.pasid as u16, "VM B on VMID {other}: the entry holds {}", lut(vmid));
    // And back: VM A's entry again.
    run(&a, 3)?;
    kassert!(lut(vmid) == a.pasid as u16, "VM A's entry after B");
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.flushes", Safe, flushes);

pub(crate) fn vm_tables() -> ktest::TestResult {
    let mut r = rig(0x83)?;
    let mut p = r.split()?;
    let card = p.card()?;
    let (h, _) = p.half(&card)?;
    let vm = vm(&p)?;
    let before = p.rt.mem.heaps.bytes().table_used;
    let cx = Ctx::new();
    // Two stuck jobs on two rings: gfx and the high compute ring.
    let ga = vm.ib(&card, 0, &stuck_ib(0))?;
    let gb = vm.ib(&card, 1, &stuck_ib(1))?;
    let ea = submit(&h, &vm, cx.entity(AMDGPU_HW_IP_GFX, SchedPriority::Normal), alloc::vec![ga], Vec::new(), None)?;
    let eb = submit(&h, &vm, cx.entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::High), alloc::vec![gb], Vec::new(), None)?;
    h.round();
    h.round();
    kassert!(!drm::fence::is_signaled(&ea.finished) && !drm::fence::is_signaled(&eb.finished), "a stuck job ended");
    // The program lets the VM go: the two jobs' holds keep it and its tables.
    let (pasid, w) = (vm.pasid, vm.w.clone());
    drop(vm);
    let jobs = || p.rt.vms.lock().seq_and_jobs(pasid).map(|x| x.1);
    let held = p.rt.mem.heaps.bytes().table_used;
    kassert!(jobs() == Some(2) && held == before, "a VM let go with jobs running: holds {:?}, tables {before:#x} -> {held:#x}", jobs());
    // The first one ends: the VM and its tables stay.
    unstick(&w, &card, 0)?;
    kassert!(repoll(&card, rdna4_core::mes12::KERNEL_QUEUES[GFX].doorbell), "the gfx queue's doorbell");
    settle(&h, &[&ea], 10)?;
    kassert!(status(&ea) == RAN && jobs() == Some(1) && p.rt.mem.heaps.bytes().table_used == held, "after the first job's end: holds {:?}", jobs());
    unstick(&w, &card, 1)?;
    kassert!(repoll(&card, rdna4_core::mes12::KERNEL_QUEUES[COMP_HIGH].doorbell), "the compute queue's doorbell");
    settle(&h, &[&eb], 10)?;
    let after = p.rt.mem.heaps.bytes().table_used;
    kassert!(status(&eb) == RAN && jobs().is_none() && p.rt.vms.lock().is_empty() && after < held, "after the last job's end: holds {:?}, tables {held:#x} -> {after:#x}", jobs());
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.vm_tables", Safe, vm_tables);

/// Every ring's fence numbers just below the 32-bit wrap before the start (the slots and the session's numbers).
#[inline(never)]
fn near_wrap(p: &mut Parts) -> ktest::TestResult {
    use crate::rdna4::host::Host;
    let start = u32::MAX - 2;
    let up = p.s.mes.up.as_ref().ok_or("MES")?;
    for i in 0..5 {
        let q = crate::rdna4::meskq::KernelQueue::of(up, i).ok_or("no queue")?;
        let at = up.place.slot_sys(q.slots.fence);
        kassert!(p.bars.lend(|m| m.sys_write(at, &start.to_le_bytes()))?, "the fence slot");
        p.s.rings.seq[i] = start;
    }
    let sup = p.s.sdma.up.as_mut().ok_or("SDMA")?;
    let slot = sup.place.slot_sys(sup.q[0].slots.fence);
    kassert!(p.bars.lend(|m| m.sys_write(slot, &start.to_le_bytes()))?, "SDMA0's fence slot");
    sup.q[0].seq = start;
    Ok(())
}

pub(crate) fn seq_wrap() -> ktest::TestResult {
    let mut r = rig(0x84)?;
    let mut p = r.split()?;
    near_wrap(&mut p)?;
    let card = p.card()?;
    // The rungs take each ring to u32::MAX, the jobs over the wrap.
    let (h, _) = p.half(&card)?;
    let seqs: Vec<u32> = h.with_inner(|i| i.rings.iter().map(|r| r.now.sync_seq).collect());
    kassert!(seqs.iter().all(|&s| s == u32::MAX), "after the rungs: {seqs:x?}");
    let vm = vm(&p)?;
    on_every_ring(&h, &card, &vm)?;
    let seqs: Vec<u32> = h.with_inner(|i| i.rings.iter().map(|r| r.now.sync_seq).collect());
    kassert!(seqs.iter().all(|&s| s == 1), "after the jobs: {seqs:x?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.jobs.seq_wrap", Safe, seq_wrap);
