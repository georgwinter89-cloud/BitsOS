//! Host tests of the register: a made-up tree for each rule, and the real tree against stable.txt.
use super::*;

fn scratch(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xt-register-{what}-{}", std::process::id()));
    crate::util::unstick(&d);
    d
}

fn put(root: &Path, p: &str, text: &str) {
    let f = root.join(p);
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(f, text).unwrap();
}

fn entry<'a>(reg: &'a Register, id: &str) -> &'a Entry {
    reg.entries.iter().find(|e| e.id.to_string() == id).unwrap_or_else(|| panic!("{id} not in the register"))
}

/// A class names its run and its scenario; a missing or `# minipc:` script leaves the test in no run; a script's run
/// follows the classes, its marks give proves and resources, and a `# run:` mark that says otherwise is a problem, as
/// is a planned script without its `# vcpus:` or `# mem:` mark or with only one of them 0.
#[test]
fn runs_come_from_the_classes_and_the_marks() {
    let root = scratch("runs");
    put(&root, "crates/a/src/lib.rs", "/// Sees the card.\nfn card() {}\nktest!(\"nv.card\", Run(\"nv/10-nvme\"), card);\nktest!(\"nv.gone\", Run(\"nv/99-gone\"), card);\n\
        ktest!(\"wn.tree\", Run(\"wn/40-tree\"), card);\nktest!(\"sched.x\", Screen, card);\nktest!(\"nv.card\", Safe, card);\n");
    put(&root, "host/tests/nv/10-nvme.sh", "#!/bin/bash\n# proves: the NVMe driver under QEMU\n# vcpus: 4\n# mem: 4G\n# run: fullrun\nexit 0\n");
    put(&root, "host/tests/nv/20-other.sh", "#!/bin/bash\n# judges-time\n# vcpus: lots\nexit 0\n");
    put(&root, "host/tests/nv/30-host.sh", "#!/bin/bash\n# vcpus: 0\n# mem: 0\nexit 0\n");
    put(&root, "host/tests/nv/40-odd.sh", "#!/bin/bash\n# vcpus: 0\n# mem: 2G\nexit 0\n");
    put(&root, "host/tests/wn/40-tree.sh", "#!/bin/bash\n# minipc: the guide\nexit 0\n");
    put(&root, "host/tests/wn/h.sh", "#!/bin/bash\n# helper\n");
    put(&root, "host/tests/minipc/bare.sh", "#!/bin/bash\n");
    put(&root, "host/tests/minipc/blk0.sh", "#!/bin/bash\n");
    let reg = from_sources(&root).unwrap();
    let card = entry(&reg, "ktest:nv.card");
    assert_eq!((card.runs.clone(), card.vcpus, card.mem.as_deref()), (vec![FixedRun::Gate], Some(4), Some("4G")));
    assert_eq!(card.proves.as_deref(), Some("Sees the card."));
    assert!(card.problems.is_empty());
    assert!(entry(&reg, "ktest:nv.gone").no_run.as_deref().unwrap().contains("does not exist"));
    assert!(entry(&reg, "ktest:wn.tree").runs.is_empty());
    let sched = entry(&reg, "ktest:sched.x");
    assert_eq!((sched.runs.clone(), sched.owner.as_deref()), (vec![FixedRun::Gate, FixedRun::MinipcBare], Ok("sc")));
    assert_eq!(reg.entries.iter().filter(|e| e.id.to_string() == "ktest:nv.card").count(), 2);
    assert!(reg.entries.iter().any(|e| e.id.to_string() == "ktest:nv.card" && e.problems.iter().any(|p| p.contains("twice"))));
    let nv10 = entry(&reg, "scenario:nv/10-nvme");
    assert_eq!(nv10.runs, [FixedRun::Gate]);
    assert!(nv10.problems[0].contains("`# run: fullrun`"), "{:?}", nv10.problems);
    let nv20 = entry(&reg, "scenario:nv/20-other");
    assert_eq!((nv20.runs.clone(), nv20.judges_time, nv20.proves.clone()), (vec![FixedRun::Fullrun], true, None));
    assert!(nv20.problems[0].contains("vcpus"));
    assert!(nv20.problems.iter().any(|p| p.contains("no `# mem:` mark")), "{:?}", nv20.problems);
    assert!(entry(&reg, "scenario:nv/30-host").problems.is_empty(), "no guest: 0 and 0");
    let odd = &entry(&reg, "scenario:nv/40-odd").problems;
    assert!(odd.len() == 1 && odd[0].contains("disagree"), "{odd:?}");
    assert!(entry(&reg, "scenario:minipc/bare").problems.is_empty(), "the desk's scripts on the Mini-PC are planned by no scheduler");
    assert!(entry(&reg, "scenario:wn/40-tree").no_run.is_some());
    assert_eq!(entry(&reg, "scenario:minipc/bare").runs, [FixedRun::MinipcBare]);
    assert_eq!(entry(&reg, "scenario:minipc/blk0").runs, [FixedRun::MinipcHand]);
    assert_eq!(reg.helpers, ["wn/h"]);
    let step = entry(&reg, "step:test register");
    assert_eq!((step.runs.clone(), step.owner.as_deref()), (vec![FixedRun::Gate], Ok("desk")));
    assert_eq!(entry(&reg, "step:deps").runs, [FixedRun::Fullrun]);
    crate::util::unstick(&root);
}

/// An ignored host test runs where a scenario that names it (or a helper file it calls) runs.
#[test]
fn an_ignored_test_is_fed_by_the_scenario_that_names_it() {
    let root = scratch("fed");
    put(&root, "host/tests/fs/50-data.sh", "#!/bin/bash\ncargo test -p fs-ext4 --lib tests::data::extract_volume -- --ignored\n");
    put(&root, "host/tests/in/20-console.sh", "#!/bin/bash\npython3 host/tests/in/console_check.py\n");
    put(&root, "host/tests/in/console_check.py", "# cargo test ... screendump_matches_model\n");
    assert_eq!(feeders(&root, "extract_volume").unwrap(), ["fs/50-data"]);
    assert_eq!(feeders(&root, "screendump_matches_model").unwrap(), ["in/20-console"]);
    assert!(feeders(&root, "nobody_names_me").unwrap().is_empty());
    crate::util::unstick(&root);
}

/// The real tree: every scenario script is a test or a helper, no identity twice, every ktest's name is one the
/// sources hold, and every test `stable.txt` names that still exists is in the register (its old gate steps are named
/// with why they are not).
#[test]
fn the_register_of_the_tree_holds_what_stable_txt_names() {
    let root = crate::util::root();
    let reg = from_sources(&root).unwrap();
    let ids: BTreeSet<String> = reg.entries.iter().map(|e| e.id.to_string()).collect();
    let twice: Vec<&Entry> = reg.entries.iter().filter(|e| e.problems.iter().any(|p| p.contains("twice"))).collect();
    assert!(twice.is_empty(), "{twice:?}");
    assert_eq!(ids.len(), reg.entries.len());
    let names = crate::stable::source_names(&root).unwrap();
    let kt: Vec<&Entry> = reg.entries.iter().filter(|e| matches!(e.id, TestId::Ktest(_))).collect();
    assert!(kt.len() > 1500, "{} ktests", kt.len());
    for e in &kt {
        let TestId::Ktest(n) = &e.id else { unreachable!() };
        assert!(names.contains(n), "{n}");
    }
    let scripts = script_marks(&root).unwrap();
    for name in scripts.keys() {
        assert!(ids.contains(&format!("scenario:{name}")) || reg.helpers.contains(name), "{name}");
    }
    let st = crate::stable::load(&root).unwrap();
    for n in st.ktest.iter().filter(|n| reg.entries.iter().any(|e| e.id == TestId::Ktest(n.to_string())) || names.contains(*n)) {
        assert!(ids.contains(&format!("ktest:{n}")), "stable.txt's ktest:{n} exists but is not in the register");
    }
    for s in st.scenario.iter().filter(|s| root.join(format!("host/tests/{s}.sh")).is_file()) {
        assert!(ids.contains(&format!("scenario:{s}")), "{s}");
    }
    // stable.txt's steps of 14.11. ran in the gate of wave 36's desktop on the GPU, which left the gate (Georg 18.11.).
    for s in &st.step {
        assert!(ids.contains(&format!("step:{s}")) || s.starts_with("wy "), "stable.txt's step:{s}");
    }
}

/// The real tree: every scenario says what it proves, says its run in its `# run:` mark as the register derives it
/// (the first of its runs; none for a script in no run), and its own lines give the register no problem.
#[test]
fn every_scenario_of_the_tree_says_what_it_proves_and_its_run() {
    let root = crate::util::root();
    let reg = from_sources(&root).unwrap();
    let scripts = script_marks(&root).unwrap();
    let mut n = 0;
    for e in &reg.entries {
        let TestId::Scenario { folder, script } = &e.id else { continue };
        let proves = e.proves.as_deref().unwrap_or_else(|| panic!("{}: no `# proves:` line", e.id));
        // What a script proves is a sentence read from it, not its name again: three words at least beside its name's.
        let own = proves.split_whitespace().filter(|w| !script.split('-').any(|n| n.eq_ignore_ascii_case(w))).count();
        assert!(own >= 3, "{}: `# proves: {proves}` says little beside the script's name", e.id);
        assert!(e.problems.is_empty(), "{}: {:?}", e.id, e.problems);
        let mark = scripts[&format!("{folder}/{script}")].run.as_deref();
        assert_eq!(mark, e.runs.first().map(|r| r.word()), "{}: its `# run:` mark against the derived runs {:?}", e.id, e.runs);
        n += 1;
    }
    assert!(n > 200, "{n} scenarios");
}
