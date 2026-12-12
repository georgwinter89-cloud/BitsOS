//! Wave 45, item FR: what Linux's load trace on the RX 9070 XT (plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst)
//! shows of the job frames, read from the trace itself. Rings are memory, so the trace holds no packet; it holds
//! the flushes, the VMIDs the jobs were given, the jobs per ring and every entry the rings raised. Linux's rule
//! (`amdgpu_vm_flush`, amdgpu_vm.c:803-827: a VM block when the job needs a flush or its VMID's PASID mapping is
//! missing, other or not signalled yet; one fence for the block, one for the job) run over the trace's timing must
//! give each ring's entry count exactly.

use std::collections::BTreeMap;
use std::string::String;
use std::vec::Vec;

pub(super) fn trace() -> String {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst");
    assert!(p.exists(), "{} missing: Linux's load trace of the card is tracked there", p.display());
    let o = std::process::Command::new("zstd").arg("-dc").arg(&p).output();
    let o = o.unwrap_or_else(|e| panic!("zstd -dc {}: {e} (install zstd: pacman -S zstd)", p.display()));
    assert!(o.status.success(), "zstd -dc {} failed: {}", p.display(), o.status);
    String::from_utf8(o.stdout).expect("the trace is text")
}

/// `key=value` or `key:value` of an event's arguments, up to the next comma or blank (`id=` is not `pasid=`'s tail).
fn field<'a>(args: &'a str, key: &str) -> &'a str {
    let start = args.match_indices(key).find(|(i, _)| *i == 0 || args[..*i].ends_with([' ', ','])).map(|x| x.0);
    let at = start.unwrap_or_else(|| panic!("no {key} in {args}")) + key.len();
    let rest = &args[at..];
    &rest[..rest.find([',', ' ']).unwrap_or(rest.len())]
}

fn num(s: &str) -> u64 {
    s.parse().unwrap_or_else(|e| panic!("{s}: {e}"))
}

/// The job events and the rings' entries, in time order (ftrace's per-CPU buffers merged by timestamp).
fn events(text: &str) -> Vec<(f64, &str, &str)> {
    const KINDS: [&str; 4] = ["amdgpu_iv", "amdgpu_sched_run_job", "amdgpu_vm_grab_id", "amdgpu_vm_flush"];
    let mut ev = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let Some(kind) = KINDS.iter().find(|k| line.contains(&std::format!(": {k}: "))) else { continue };
        let (head, args) = line.split_once(&std::format!(": {kind}: ")).unwrap();
        let ts: f64 = head.rsplit(' ').next().unwrap().parse().unwrap_or_else(|e| panic!("{line}: {e}"));
        ev.push((ts, *kind, args));
    }
    ev.sort_by(|a, b| a.0.total_cmp(&b.0));
    ev
}

/// The ring an entry came from: the CP's end-of-pipe (client 20, source 181) by its ring id, SDMA's trap
/// (client 10, source 49) by engine << 4.
fn entry_ring(args: &str) -> Option<&'static str> {
    let (c, s, r) = (num(field(args, "client_id:")), num(field(args, "src_id:")), num(field(args, "ring:")));
    let cp = [(0, "gfx_0.0.0"), (4, "comp_1.0.0"), (5, "comp_1.1.0"), (20, "comp_1.0.1"), (21, "comp_1.1.1")];
    match (c, s) {
        (20, 181) => cp.iter().find(|x| x.0 == r).map(|x| x.1),
        (10, 49) => [(0, "sdma0"), (16, "sdma1")].iter().find(|x| x.0 == r).map(|x| x.1),
        _ => None,
    }
}

const RINGS: [&str; 7] = ["gfx_0.0.0", "comp_1.0.0", "comp_1.1.0", "comp_1.0.1", "comp_1.1.1", "sdma0", "sdma1"];

#[test]
fn every_flush_is_vmid_7_on_gfxhub_with_the_page_directorys_flag_and_one_cp_job_has_none() {
    let text = trace();
    let ev = events(&text);
    let flushes: Vec<&str> = ev.iter().filter(|e| e.1 == "amdgpu_vm_flush").map(|e| e.2).collect();
    let grabs: Vec<&str> = ev.iter().filter(|e| e.1 == "amdgpu_vm_grab_id").map(|e| e.2).collect();
    assert_eq!((flushes.len(), grabs.len()), (491, 492));
    for f in &flushes {
        let pd = u64::from_str_radix(field(f, "pd_addr="), 16).unwrap();
        assert!(field(f, "id=") == "7" && field(f, "hub=") == "0" && pd & 1 == 1, "{f}");
    }
    assert!(grabs.iter().all(|g| field(g, "pasid=") == "2" && field(g, "id=") == "7"), "the trace's PASID and VMID");
    // The one job without a flush (a VM job whose VMID was still valid): comp_1.0.1's, one entry for its job.
    let none: Vec<&&str> = grabs.iter().filter(|g| g.ends_with("needs_flush=0")).collect();
    assert_eq!(none.len(), 1);
    assert_eq!(field(none[0], "ring="), "comp_1.0.1");
}

#[test]
fn linuxs_vm_block_rule_over_the_traces_timing_gives_every_rings_entries() {
    let text = trace();
    let mut got: BTreeMap<&str, u64> = BTreeMap::new();
    // Every ring's IB test (no job, so no VM block) raised its fence's entry before the first job.
    let mut emitted: BTreeMap<&str, u64> = RINGS.iter().map(|r| (*r, 1)).collect();
    let mut grabs: BTreeMap<&str, Vec<(u64, u64, bool)>> = BTreeMap::new();
    // Per VMID of GFXHUB (`id_mgr->ids`): the PASID and the fence (ring, its number on the ring) that mapped it.
    let mut mapping: BTreeMap<u64, (u64, &str, u64)> = BTreeMap::new();
    let mut pasid_only: BTreeMap<&str, u64> = BTreeMap::new();
    let mut jobs = 0;
    for (_, kind, a) in events(&text) {
        match kind {
            "amdgpu_iv" => {
                if let Some(r) = entry_ring(a) {
                    *got.entry(r).or_default() += 1;
                }
            }
            "amdgpu_vm_grab_id" => grabs.entry(field(a, "ring=")).or_default().push((num(field(a, "pasid=")), num(field(a, "id=")), a.ends_with("needs_flush=1"))),
            "amdgpu_sched_run_job" => {
                jobs += 1;
                let ring = RINGS.iter().find(|r| **r == field(a, "ring_name=")).copied().unwrap_or_else(|| panic!("{a}"));
                // A kernel job (no VMID grabbed) runs on VMID 0 with PASID 0 and no flush.
                let q = grabs.entry(ring).or_default();
                let (pasid, vmid, flush) = if q.is_empty() { (0, 0, false) } else { q.remove(0) };
                let signalled = |m: &(u64, &str, u64)| got.get(m.1).copied().unwrap_or(0) >= m.2;
                let need_map = mapping.get(&vmid).is_none_or(|m| m.0 != pasid || !signalled(m));
                let n = emitted.get_mut(ring).unwrap();
                if flush || need_map {
                    *n += 1;
                    if need_map {
                        mapping.insert(vmid, (pasid, ring, *n));
                    }
                    if !flush {
                        *pasid_only.entry(ring).or_default() += 1;
                    }
                }
                *n += 1;
            }
            _ => {}
        }
    }
    assert_eq!(jobs, 1680);
    assert!(grabs.values().all(|q| q.is_empty()), "every grabbed VMID ran a job");
    assert_eq!(emitted, got, "each fence raises one entry");
    let want: BTreeMap<&str, u64> = [("gfx_0.0.0", 7), ("comp_1.0.0", 1), ("comp_1.1.0", 497), ("comp_1.0.1", 482), ("comp_1.1.1", 1), ("sdma0", 1095), ("sdma1", 99)].into_iter().collect();
    assert_eq!(got, want);
    // The VM blocks without a flush: the first two kernel jobs on each SDMA ring, run before any trap could
    // signal VMID 0's mapping fence.
    assert_eq!(pasid_only.into_iter().collect::<Vec<_>>(), [("sdma0", 2), ("sdma1", 2)]);
}
