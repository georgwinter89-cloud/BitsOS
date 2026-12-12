//! How boots and scripts become the scheduler's jobs (no QEMU: the plan only).
use super::*;
use crate::testreg::marks::Marks;

fn script(lane: &str, name: &str, vcpus: Option<u32>, mem: Option<&str>) -> Script {
    let marks = Marks { vcpus, mem: mem.map(String::from), ..Marks::default() };
    Script { lane: lane.into(), name: name.into(), path: format!("host/tests/{lane}/{name}.sh").into(), marks }
}

/// A script without its `# vcpus:` or `# mem:` mark is a plain red that names the script and what is missing; a script
/// with no guest says 0 for both and is planned with nothing.
#[test]
fn an_unmarked_script_is_red_with_its_name() {
    let e = script_job(&script("fs", "30-fat", None, None)).unwrap_err();
    assert_eq!(e, "host/tests/fs/30-fat.sh has no # vcpus: and no # mem: mark: the scheduler cannot know what its guests need");
    let e = script_job(&script("fs", "31-fat-cold", Some(2), None)).unwrap_err();
    assert_eq!(e, "host/tests/fs/31-fat-cold.sh has no # mem: mark: the scheduler cannot know what its guests need");
    let j = script_job(&script("mm", "81-load-long", Some(16), Some("4G"))).unwrap();
    assert_eq!((j.name.as_str(), j.vcpus, j.mem_mb), ("mm/81-load-long", 16, 4096));
    let j = script_job(&script("fs", "10-cases-linux", Some(0), Some("0"))).unwrap();
    assert_eq!((j.vcpus, j.mem_mb), (0, 0), "a script with no guest");
    let (jobs, red) = script_jobs(&[script("a", "10", Some(1), Some("1G")), script("a", "20", None, Some("1G"))], &BTreeSet::new(), &BTreeMap::new());
    assert_eq!((jobs.len(), red.len(), red[0].0), (1, 1, 1));
}

/// A folder's scripts are a chain; an alone script leaves it (the next one waits for the one before it); a script's
/// seconds are what is left of its chain from it on.
#[test]
fn a_folder_is_a_chain_and_an_alone_script_leaves_it() {
    let s = [script("a", "10", Some(2), Some("2G")), script("a", "20", Some(2), Some("2G")), script("a", "30", Some(2), Some("2G")), script("b", "10", Some(4), Some("1G"))];
    let alone: BTreeSet<TestId> = [TestId::Scenario { folder: "a".into(), script: "20".into() }].into();
    let secs: BTreeMap<String, f64> = [("a/10", 5.0), ("a/20", 100.0), ("a/30", 7.0), ("b/10", 9.0)].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    let (jobs, red) = script_jobs(&s, &alone, &secs);
    assert!(red.is_empty());
    let after: Vec<(&str, Option<usize>, bool)> = jobs.iter().map(|(_, j)| (j.name.as_str(), j.after, j.alone)).collect();
    assert_eq!(after, [("a/10", None, false), ("a/20", None, true), ("a/30", Some(0), false), ("b/10", None, false)]);
    let prio: Vec<Option<f64>> = jobs.iter().map(|(_, j)| j.prio).collect();
    assert_eq!(prio, [Some(12.0), Some(100.0), Some(7.0), Some(9.0)]);
    crate::sched::check(&jobs.into_iter().map(|(_, j)| j).collect::<Vec<_>>()).unwrap();
}

/// A ktest boot's job has the vCPUs and memory its QEMU gets: the `-smp` among the extra arguments counts.
#[test]
fn a_boot_job_has_its_qemus_vcpus_and_memory() {
    let mut o = super::super::part_b::gate_boot("ktest-nmi-storm", &["ab.signal.nmi_storm"], "none", &["-smp", "16"], &[]);
    let j = boot_job(&o, "ktest-nmi-storm").unwrap();
    assert_eq!((j.vcpus, j.mem_mb), (16, 2048));
    o.extra.clear();
    assert_eq!(boot_job(&o, "x").unwrap().vcpus, 2);
}
