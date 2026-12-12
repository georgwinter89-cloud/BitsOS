//! Wave 46, item JB: the job half on the host: the checks the ktests `gx.rdna4.jobs.*` make
//! (`ktests_rdna4jobhalf`), and what only the host checks (the pure parts: room, fence order, ring choice, the
//! frame's list).

use crate::ktests_rdna4jobbound as b;
use crate::ktests_rdna4jobedge as e;
use crate::ktests_rdna4jobhalf as k;

#[test]
fn the_start_runs_the_six_job_rungs_first_and_gives_their_window_back() {
    k::rungs_first().unwrap();
}

#[test]
fn a_job_on_each_of_the_six_rings_ends_through_its_two_entries() {
    k::rings().unwrap();
}

#[test]
fn every_job_of_a_client_vm_flushes_its_vmid_and_maps_its_pasid_when_due() {
    k::flushes().unwrap();
}

#[test]
fn a_vm_let_go_keeps_its_tables_until_its_last_job_ended() {
    k::vm_tables().unwrap();
}

#[test]
fn a_privileged_write_in_a_clients_ib_ends_that_job_and_stops_only_its_queue() {
    e::priv_write().unwrap();
}

#[test]
fn a_job_that_never_ends_raises_the_hang_flag_once_after_two_seconds() {
    e::hang().unwrap();
}

#[test]
fn with_every_vmid_busy_the_next_vms_job_waits_and_runs_once_one_ended() {
    e::vmid_wait().unwrap();
}

#[test]
fn a_dependency_on_the_entitys_job_on_its_own_ring_counts_as_met() {
    e::deps().unwrap();
}

#[test]
fn a_frame_that_does_not_fit_waits_and_never_overwrites_the_ring() {
    e::full_ring().unwrap();
}

#[test]
fn a_frame_that_asks_another_rings_engine_is_refused_before_it_goes_out() {
    e::refused_frame().unwrap();
}

#[test]
fn a_compute_job_stopped_at_a_vm_fault_ends_and_its_queue_goes_out_of_use() {
    e::fault_stall().unwrap();
}

#[test]
fn the_fences_go_over_the_32_bit_wrap_through_the_rungs_and_the_jobs() {
    k::seq_wrap().unwrap();
}

#[test]
fn a_stop_ends_what_is_queued_and_holds_what_the_card_may_still_run() {
    e::stop().unwrap();
}

#[test]
fn an_sdma_frame_that_does_not_fit_waits_and_never_overwrites_the_ring() {
    b::sdma_full().unwrap();
}

#[test]
fn a_commit_over_unread_dwords_is_refused_before_anything_is_written() {
    b::commit_full().unwrap();
}

#[test]
fn a_job_whose_entries_are_lost_ends_by_the_half_second_fallback() {
    b::fallback().unwrap();
}

#[test]
fn with_every_user_fence_slot_taken_a_job_waits_for_one() {
    b::uf_slots().unwrap();
}

#[test]
fn a_ring_takes_two_jobs_in_flight_and_the_third_waits() {
    b::credit().unwrap();
}

#[test]
fn a_job_of_a_vm_the_backend_broke_ends_eio_unrun() {
    b::broken_vm().unwrap();
}

#[test]
fn a_user_fence_the_ring_did_not_write_ends_its_job_eio() {
    b::uf_lost().unwrap();
}

#[test]
fn a_gfx_engine_fault_is_told_to_the_vm_and_its_job_goes_on() {
    b::gfx_fault().unwrap();
}
