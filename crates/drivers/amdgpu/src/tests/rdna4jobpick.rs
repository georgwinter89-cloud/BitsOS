//! Wave 46, item JB, on the host: the job half's ring choice (`jobpick::Attached`) replayed over every program
//! job of Linux's load trace on the RX 9070 XT (plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst). Each
//! `drm_sched_job_queue` names the ring Linux armed the job on; each `drm_sched_job_done` ends one. With the score
//! of 7.3.1 (jobs pushed and not done plus the entities on the run queue) and the first of the list on a tie, the
//! rule must choose the trace's ring for every job, kwin's one compute entity alternating between comp_1.1.0 and
//! comp_1.0.1 included. The kernel's own SDMA jobs (VM updates and moves) are not the job half's: BitsOS writes
//! tables with the CPU.

use super::rdna4jobtrace::trace;
use crate::rdna4::jobpick::{self, Attached, COMP_HIGH, GFX};
use drm::job::SchedPriority;
use drm::uapi::{AMDGPU_HW_IP_COMPUTE, AMDGPU_HW_IP_GFX};
use std::collections::BTreeMap;
use std::vec::Vec;

/// The job half's index of a CP ring by Linux's name.
fn ring(name: &str) -> Option<usize> {
    ["comp_1.0.0", "comp_1.1.0", "comp_1.0.1", "comp_1.1.1", "gfx_0.0.0"].iter().position(|n| *n == name)
}

/// `fence=C:S` of an event: the entity's fence context and the job's number.
fn fence(args: &str) -> (u64, u64) {
    let f = args.split("fence=").nth(1).unwrap();
    let f = &f[..f.find([',', ' ']).unwrap_or(f.len())];
    let (c, s) = f.split_once(':').unwrap();
    (c.parse().unwrap(), s.parse().unwrap())
}

enum Ev {
    Queue { ctx: u64, seq: u64, ring: usize },
    Done { ctx: u64, seq: u64 },
}

fn events(text: &str) -> Vec<(f64, Ev)> {
    let mut v = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        for kind in ["drm_sched_job_queue", "drm_sched_job_done"] {
            let Some((head, args)) = line.split_once(&std::format!(": {kind}: ")) else { continue };
            let ts: f64 = head.rsplit(' ').next().unwrap().parse().unwrap();
            let (ctx, seq) = fence(args);
            if kind == "drm_sched_job_done" {
                v.push((ts, Ev::Done { ctx, seq }));
                continue;
            }
            let name = args.split("ring=").nth(1).unwrap().split(',').next().unwrap();
            let client: u64 = args.rsplit("client_id:").next().unwrap().trim().parse().unwrap();
            // A kernel entity's client id is a negative owner as u64; all of them are SDMA jobs.
            if client > u64::MAX / 2 {
                assert!(name.starts_with("sdma"), "a kernel job on {name}");
                continue;
            }
            v.push((ts, Ev::Queue { ctx, seq, ring: ring(name).unwrap_or_else(|| panic!("a program's job on {name}")) }));
        }
    }
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

#[test]
fn the_ring_choice_replays_every_program_job_of_linuxs_trace() {
    let ev = events(&trace());
    let mut att = Attached::default();
    let mut jobs = [0u64; jobpick::RINGS];
    let mut busy: BTreeMap<u64, u64> = BTreeMap::new();
    let mut ran: BTreeMap<(u64, u64), usize> = BTreeMap::new();
    let mut per_ring = [0u64; jobpick::RINGS];
    for (ts, e) in ev {
        match e {
            Ev::Queue { ctx, seq, ring } => {
                let cands = match ring {
                    GFX => jobpick::candidates(AMDGPU_HW_IP_GFX, SchedPriority::Normal),
                    COMP_HIGH => jobpick::candidates(AMDGPU_HW_IP_COMPUTE, SchedPriority::High),
                    _ => jobpick::candidates(AMDGPU_HW_IP_COMPUTE, SchedPriority::Normal),
                };
                let n = busy.entry(ctx).or_default();
                let got = att.arm(ctx, cands, *n > 0, |_| true, |r| jobs[r]);
                assert_eq!(got, Some(ring), "job {ctx}:{seq} at {ts}: Linux armed it on ring {ring}, the rule chose {got:?}");
                *n += 1;
                jobs[ring] += 1;
                per_ring[ring] += 1;
                ran.insert((ctx, seq), ring);
            }
            Ev::Done { ctx, seq } => {
                // A kernel job's end: not replayed.
                let Some(r) = ran.remove(&(ctx, seq)) else { continue };
                jobs[r] -= 1;
                *busy.get_mut(&ctx).unwrap() -= 1;
            }
        }
    }
    // kwin's jobs as the trace counts them: 248 on comp_1.1.0, 241 on comp_1.0.1, 3 on gfx, none elsewhere.
    assert_eq!(per_ring, [0, 248, 241, 0, 3, 0]);
    assert!(ran.is_empty(), "jobs without an end in the trace: {ran:?}");
}

#[test]
fn an_idle_entity_counts_on_its_own_ring_and_moves_a_busy_one_stays() {
    let normal = jobpick::candidates(AMDGPU_HW_IP_COMPUTE, SchedPriority::Normal);
    let mut a = Attached::default();
    assert_eq!(a.arm(1, normal, false, |_| true, |_| 0), Some(1), "a tie: the first of the list");
    // Its job ended: its own place on comp_1.1.0 still counts there, so it moves (sched_rq.c:274-275).
    assert_eq!(a.arm(1, normal, false, |_| true, |_| 0), Some(2));
    assert_eq!((a.count(1), a.count(2)), (0, 1));
    // With a job not ended it stays, whatever the scores.
    assert_eq!(a.arm(1, normal, true, |_| true, |r| if r == 2 { 9 } else { 0 }), Some(2));
    // A second entity counts the first one's place.
    assert_eq!(a.arm(2, normal, false, |_| true, |_| 0), Some(1));
    // A busy entity whose ring stopped has no ring; an idle one takes the next.
    assert_eq!(a.arm(1, normal, true, |r| r != 2, |_| 0), None);
    assert_eq!(a.arm(1, normal, false, |r| r != 2, |_| 0), Some(3));
    // An entity that ended leaves its run queue.
    a.sweep(|e| e == 2);
    assert_eq!(a.count(1), 0);
}
