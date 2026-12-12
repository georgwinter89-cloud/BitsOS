//! Wave 45, the joins of its items on the host: the checks the ktests `gx.rdna4.join.*` make (`ktests_rdna4join`),
//! and what only the host checks: FR's frames flush a VMID with exactly the writes VM's `ring_vm_flush` names, the
//! one fake of the client VMIDs is the only one left, and no stage nor the boot runner asks a hub for a client
//! VMID's flush.

use super::rdna4cp::n_of;
use super::rdna4fix::*;
use super::rdna4sdma::sr;
use crate::ktests_rdna4join as k;
use crate::rdna4::jobfuncs;
use amdgpu_fmt::gfx12::{Gfx12Ring, frame as g};
use amdgpu_fmt::jobframe::RingFuncs;
use amdgpu_fmt::sdma7::frame as s7;
use rdna4_core::hub41::{self, Kind};
use rdna4_core::mes12::KERNEL_QUEUES;
use rdna4_core::vmid12::{self, RingOp};
use std::vec::Vec;

#[test]
fn a_vm_whose_tables_come_from_the_heap_runs_the_job_frames() {
    k::heap_vm().unwrap();
}

#[test]
fn a_map_that_finds_the_heap_empty_rolls_back() {
    k::dry().unwrap();
}

#[test]
fn two_vms_at_one_address_each_reach_their_own_page() {
    k::two_vms().unwrap();
}

#[test]
fn the_hooks_take_the_fences_and_the_fault() {
    k::hooks().unwrap();
}

#[test]
fn the_runtimes_hw_writes_tables_the_hub_walks_and_no_other_register() {
    k::runhw().unwrap();
}

#[test]
fn the_heaps_windows_are_slices_of_one_mapping() {
    k::ownerio().unwrap();
}

#[test]
fn the_start_reports_the_display_before_and_after_the_chain() {
    k::boot_look().unwrap();
}

/// VM's ops as FR's packets would write them on a ring of this kind.
fn packets(ops: &[RingOp], dword: &dyn Fn(rdna4_core::regmap::Reg) -> u32, ring: Option<Gfx12Ring>) -> Vec<u32> {
    let mut out = Vec::new();
    for op in ops {
        match (*op, ring) {
            (RingOp::Write { reg, value }, Some(r)) => g::wreg(&mut out, r, dword(reg), value),
            (RingOp::Write { reg, value }, None) => s7::wreg(&mut out, dword(reg), value).unwrap(),
            (RingOp::WriteWait { req, ack, value, mask }, Some(r)) => g::reg_write_reg_wait(&mut out, r, dword(req), dword(ack), value, mask).unwrap(),
            (RingOp::WriteWait { req, ack, value, mask }, None) => s7::reg_write_reg_wait(&mut out, dword(req), dword(ack), value, mask).unwrap(),
            (RingOp::Wait { .. }, _) => panic!("GFXHUB's flush takes no semaphore"),
        }
    }
    out
}

/// The VM block of every kernel ring's frame and of SDMA0's: the page-table base, the request on the ring's own
/// engine (`hubseq::invalidate_req`, which is `vmid12::inv_req` with type 0) and the wait, and the PASID entry,
/// as VM's `ring_vm_flush` and `pasid_mapping` name them, register by register in the same order.
#[test]
fn the_frames_flush_a_vmid_as_vms_ring_ops_name_it() {
    let rig = Rig::new();
    let (n, hdp) = (n_of(&rig), sr(&rig).hdp_flush_dwords().unwrap());
    let dword = |r| n.byte(r).unwrap() / 4;
    let pd = 0x3_f7df_f001;
    for vmid in 1..16u8 {
        assert_eq!(hub41::f::PER_VMID_INVALIDATE_REQ.get(rdna4_core::hubseq::invalidate_req(u32::from(vmid))), 1 << vmid);
        assert_eq!(rdna4_core::hubseq::invalidate_req(u32::from(vmid)), vmid12::inv_req(Kind::Gc, u32::from(vmid), 0));
        for k in &KERNEL_QUEUES {
            let f = jobfuncs::cp(&n, hdp, k).unwrap();
            let eng = vmid12::cp_engine(k.me, k.pipe, k.queue).unwrap();
            let mut got = Vec::new();
            f.vm_flush(&mut got, vmid, pd).unwrap();
            f.pasid_mapping(&mut got, vmid, 2).unwrap();
            let mut want = packets(&vmid12::ring_vm_flush(&hub41::GC, u32::from(vmid), pd, eng), &dword, Some(f.ring));
            // gfx_v12_0_ring_emit_vm_flush (gfx_v12_0.c:4620-4631): the gfx ring then syncs its PFP to the ME.
            if f.ring == Gfx12Ring::Gfx {
                amdgpu_fmt::gfx12::pfp_sync_me(&mut want);
            }
            want.extend(packets(&[vmid12::pasid_mapping(Kind::Gc, u32::from(vmid), 2)], &dword, Some(f.ring)));
            assert_eq!(got, want, "{k:?} VMID {vmid}");
        }
        let f = jobfuncs::sdma(&n, hdp, 0, true).unwrap();
        let mut got = Vec::new();
        f.vm_flush(&mut got, vmid, pd).unwrap();
        f.pasid_mapping(&mut got, vmid, 2).unwrap();
        let mut ops = vmid12::ring_vm_flush(&hub41::GC, u32::from(vmid), pd, vmid12::sdma_engine(0).unwrap());
        ops.push(vmid12::pasid_mapping(Kind::Gc, u32::from(vmid), 2));
        assert_eq!(got, packets(&ops, &dword, None), "SDMA0 VMID {vmid}");
    }
}

/// The chain, sdmatest and ringtest ask no hub for a client VMID's invalidation; the job rungs ask GFXHUB only, one
/// request per rung.
#[test]
fn only_the_jobs_flush_a_client_vmid() {
    let (_, _, m) = super::rdna4jobs::ready();
    assert_eq!((m.gc.vm.requests, m.gc.vm.ring_flushes.len()), (0, 0));
    let c = k::booted(0x55).unwrap();
    let m = c.fake.m.as_ref().unwrap();
    assert_eq!((m.gc.vm.requests, m.gc.vm.ring_flushes.len()), (0, 0), "RT's start");
}

/// FR's own fake of the client contexts is gone: one fake (`fakevm12`) answers every ring.
#[test]
fn one_fake_of_the_client_vmids_is_left() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = std::vec![root];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") && p.file_name().is_some_and(|f| f != "rdna4join.rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                for word in ["fakevmid", "m.vmids", "FlatWindow", "vminv12"] {
                    assert!(!text.contains(word), "{} names {word}", p.display());
                }
            }
        }
    }
}

#[test]
fn a_table_store_lands_only_in_a_table_page_the_vm_holds() {
    crate::ktests_rdna4joinedge::table_stores().unwrap();
}

#[test]
fn a_vm_destroyed_while_its_jobs_run_keeps_its_tables_until_the_last_ended() {
    crate::ktests_rdna4joinedge::vm_jobs().unwrap();
}

#[test]
fn the_fault_hook_keeps_the_last_faults_with_their_status() {
    crate::ktests_rdna4joinedge::fault_bound().unwrap();
}

#[test]
fn the_gpu_tools_display_look_never_makes_the_kept_mappings() {
    use crate::devs::{Device, Family, Key};
    use crate::rdna4::Card;
    use crate::rdna4::fakecard::FakeCard;
    use crate::rdna4::{livedcn, owner};
    let key = Key::new(0, 0xa6, 0, 0);
    let dev = Device::detached(key, 0, Family::Rdna4, true);
    let card = dev.card.get_or_attach(|| Card::attach(crate::ktests_devs::card_facts(key), FakeCard::measured()).0);
    assert!(card.state.is_ok() && card.facts.bar0.is_some(), "the attach");
    // Before any stage call the look reads nothing and says why, and it did not try the owner: the first make
    // happens below (it fails on the host, where nothing maps), not a refusal kept from the look's try.
    assert_eq!(livedcn::look(dev), [livedcn::NO_OWNER]);
    let first = owner::of(dev).err().unwrap();
    assert!(!first.contains("not tried again"), "{first}");
    assert!(owner::of(dev).err().unwrap().contains("not tried again"));
}
