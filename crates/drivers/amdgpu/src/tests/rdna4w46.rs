//! Wave 46, IN on the host: the joins' checks the ktests `gx.rdna4.w46.*` make on the fake card
//! (`ktests_rdna4w46`, `ktests_rdna4w46scan`).

use crate::ktests_rdna4w46 as k;
use crate::ktests_rdna4w46scan as s;

#[test]
fn a_programs_cs_runs_through_the_backend_on_the_job_half_holding_its_vm() {
    k::submit_through_the_backend().unwrap();
}

#[test]
fn a_job_past_two_seconds_loses_the_card_for_the_backend_and_keeps_its_vm() {
    k::hang_through_the_backend().unwrap();
}

#[test]
fn a_compute_fault_names_the_address_to_the_backends_vm_and_holds_the_job() {
    k::fault_through_the_backend().unwrap();
}

#[test]
fn scanout_b_as_the_flip_names_it_maps_as_vram_in_a_programs_vm_and_nothing_past_it() {
    s::scanout().unwrap();
}

#[test]
fn the_console_and_bitscomp_flip_through_gopfbs_seam_on_the_fake_display() {
    s::flip().unwrap();
}

#[test]
fn the_start_runs_the_chain_of_twenty_with_the_dmub_and_the_flip_keeps_off_its_registers() {
    s::chain().unwrap();
}

#[test]
fn a_backend_vms_job_waits_for_a_vmid_holding_nothing_and_runs_when_one_is_free() {
    k::vmid_wait_through_the_backend().unwrap();
}

#[test]
fn a_vm_writes_nothing_to_a_lost_card_and_keeps_what_its_tables_reach() {
    crate::ktests_rdna4w46fix::lost_vm().unwrap();
}

#[test]
fn a_userptr_of_read_only_memory_maps_without_writeable() {
    crate::ktests_rdna4w46fix::userptr_readonly().unwrap();
}
