//! Wave 45 (item VM): the GFX 12 VMID managers and PASIDs against amdgpu_ids.c (the 492 grabs of Linux's load trace
//! are the amdgpu crate's tests/vm12_trace.rs).

use std::collections::BTreeSet;

use crate::ids12::{Fence, Fences, Grab, Hub, Job, PasidAlloc12, VmidMgr12};

/// The fences that signalled.
#[derive(Default)]
struct Done(BTreeSet<Fence>);

impl Fences for Done {
    fn signaled(&self, f: Fence) -> bool {
        self.0.contains(&f)
    }
}

fn job(vm: u64, ring: u32, seq: u64) -> Job {
    Job { vm, pd: 0x1000 * vm | 1, tlb_seq: 0, use_cpu: true, ring, fence: Fence { ring, seq }, pasid: vm as u32, reserved: false }
}

#[test]
fn the_hubs_hand_out_linuxs_ranges_from_the_top() {
    let (g, m) = (VmidMgr12::new(Hub::Gfx), VmidMgr12::new(Hub::Mm));
    assert_eq!((g.num_ids(), m.num_ids()), (8, 16));
    assert_eq!(g.lru(), &[1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(m.lru().len(), 15);
    // grab_idle walks the LRU backwards: a fresh manager gives 7, then 6 to a second VM while 7 is busy.
    let (mut g, mut f) = (VmidMgr12::new(Hub::Gfx), Done::default());
    assert_eq!(g.grab(&job(1, 0, 1), &f), Grab::Id { vmid: 7, needs_flush: true });
    assert_eq!(g.grab(&job(2, 0, 2), &f), Grab::Id { vmid: 6, needs_flush: true });
    // The first VM again: its own VMID, reused although busy (concurrent flush), and with the CPU's tables flushed.
    assert_eq!(g.grab(&job(1, 1, 3), &f), Grab::Id { vmid: 7, needs_flush: true });
    assert_eq!(g.lru(), &[1, 2, 3, 4, 5, 6, 7]);
    // Once VMID 7's jobs are done it is the first idle one from the end again: a third VM gets it, flushed.
    f.0.extend([Fence { ring: 0, seq: 1 }, Fence { ring: 1, seq: 3 }]);
    assert_eq!(g.grab(&job(3, 0, 4), &f), Grab::Id { vmid: 7, needs_flush: true });
}

#[test]
fn a_flush_follows_linuxs_rule_when_the_tables_are_written_by_sdma() {
    let (mut g, mut f) = (VmidMgr12::new(Hub::Gfx), Done::default());
    let sdma = |seq, tlb_seq, ring| Job { use_cpu: false, tlb_seq, ..job(1, ring, seq) };
    let Grab::Id { vmid, needs_flush: true } = g.grab(&sdma(1, 0, 0), &f) else { panic!() };
    let plan = g.plan(vmid, true, 1, &f);
    assert!(plan.vm_flush && plan.pasid_mapping && plan.pipeline_sync);
    g.emitted(vmid, plan, 1, Fence { ring: 0, seq: 100 });
    // Same ring, nothing changed: no flush; the PASID mapping only while its fence has not signalled.
    assert_eq!(g.grab(&sdma(2, 0, 0), &f), Grab::Id { vmid, needs_flush: false });
    assert!(g.plan(vmid, false, 1, &f).pasid_mapping);
    f.0.insert(Fence { ring: 0, seq: 100 });
    let p = g.plan(vmid, false, 1, &f);
    assert!(!p.fence() && !p.pipeline_sync);
    // Another ring while the last flush is signalled: none; the VM's sequence grew: a flush.
    assert_eq!(g.grab(&sdma(3, 0, 1), &f), Grab::Id { vmid, needs_flush: false });
    assert_eq!(g.grab(&sdma(4, 1, 1), &f), Grab::Id { vmid, needs_flush: true });
    // After that grab the VMID's last flush is unknown until it is emitted: the next job flushes too.
    assert_eq!(g.grab(&sdma(5, 1, 0), &f), Grab::Id { vmid, needs_flush: true });
    // Another PASID on the VMID: the mapping is written again.
    assert!(g.plan(vmid, false, 9, &f).pasid_mapping);
}

#[test]
fn every_vmid_busy_means_a_wait_on_the_least_recently_used_and_fairness() {
    let (mut g, mut f) = (VmidMgr12::new(Hub::Gfx), Done::default());
    for vm in 1..=7 {
        assert!(matches!(g.grab(&job(vm, 0, vm), &f), Grab::Id { .. }));
    }
    // Seven VMs took 7 down to 1, each moved to the LRU's end; an eighth finds nothing idle and waits for the head's
    // fence: VMID 7, VM 1's job.
    assert_eq!(g.lru(), &[7, 6, 5, 4, 3, 2, 1]);
    let fence = Fence { ring: 0, seq: 1 };
    assert_eq!(g.grab(&job(8, 0, 8), &f), Grab::Wait(fence));
    // While that fence has not signalled, every grab on the ring waits for it (`ring->vmid_wait`), even a VM
    // that owns a VMID.
    assert_eq!(g.grab(&job(1, 0, 9), &f), Grab::Wait(fence));
    // VMID 6 idle again (VM 2's job done): the ring still waits for the fence it recorded, a VMID free or not.
    f.0.insert(Fence { ring: 0, seq: 2 });
    assert_eq!(g.grab(&job(9, 0, 11), &f), Grab::Wait(fence));
    // Another ring has no such fence: it takes the idle VMID at once.
    assert_eq!(g.grab(&job(10, 1, 12), &f), Grab::Id { vmid: 6, needs_flush: true });
    f.0.insert(fence);
    assert_eq!(g.grab(&job(8, 0, 10), &f), Grab::Id { vmid: 7, needs_flush: true });
}

#[test]
fn a_reserved_vmid_leaves_the_round_robin() {
    let (mut g, f) = (VmidMgr12::new(Hub::Gfx), Done::default());
    assert_eq!(g.alloc_reserved(), Ok(1));
    assert_eq!(g.alloc_reserved(), Err(crate::errno::ENOENT));
    assert!(!g.lru().contains(&1));
    let r = Job { reserved: true, ..job(1, 0, 1) };
    assert_eq!(g.grab(&r, &f), Grab::Id { vmid: 1, needs_flush: true });
    // Another VM on the reserved one has to wait for its job.
    let other = Job { reserved: true, ..job(2, 0, 2) };
    assert_eq!(g.grab(&other, &f), Grab::Wait(Fence { ring: 0, seq: 1 }));
    g.free_reserved();
    assert_eq!(g.lru()[0], 1);
    g.reset(7);
    assert_eq!(g.id(7).unwrap().owner, None);
    assert!(g.id(0).is_none());
}

#[test]
fn pasids_are_cyclic_from_one() {
    // The trace: 1, 2, 3, 4, then 4 freed and the next is 5 (amdgpu_pasid_allocated/_freed events).
    let mut p = PasidAlloc12::new(16);
    assert_eq!((p.alloc(), p.alloc(), p.alloc(), p.alloc()), (Ok(1), Ok(2), Ok(3), Ok(4)));
    assert!(p.free(4));
    assert_eq!(p.alloc(), Ok(5));
    assert!(!p.free(4));
    // At the end it wraps to the lowest free one; a full allocator says ENOSPC.
    let mut p = PasidAlloc12::new(2);
    assert_eq!((p.alloc(), p.alloc(), p.alloc()), (Ok(1), Ok(2), Ok(3)));
    assert_eq!(p.alloc(), Err(crate::errno::ENOSPC));
    p.free(2);
    assert_eq!(p.alloc(), Ok(2));
}
