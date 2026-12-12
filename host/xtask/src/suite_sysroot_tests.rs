//! L7-RESTE-AB 4: the gate's step order in a fresh worktree: the sysroot comes before the first step whose image needs it.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static BUILDS: AtomicUsize = AtomicUsize::new(0);

fn fake_build(_: &Path) -> Result<(), String> {
    BUILDS.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

#[test]
fn sysroot_runs_once_before_the_first_v2_script() {
    let root = std::env::temp_dir().join(format!("xtask-gate-order-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("host/tests/wy")).unwrap();
    std::fs::write(root.join("host/tests/wy/1-host.sh"), "cargo test\n").unwrap();
    std::fs::write(root.join("host/tests/wy/2-v2.sh"), "cargo xtask image --name x\n").unwrap();
    std::fs::write(root.join("host/tests/wy/3-v2.sh"), "cargo xtask qemu --name x\n").unwrap();
    let mut gate = Gate { root: &root, res: Vec::new(), interim: None, sysroot_done: false, build_sysroot: fake_build, rec: None, t0: Instant::now() };
    // A fresh tree: nothing built yet; `true` stands in for the scripts.
    for (name, script) in [("host", "host/tests/wy/1-host.sh"), ("v2 a", "host/tests/wy/2-v2.sh"), ("v2 b", "host/tests/wy/3-v2.sh")] {
        gate.script(name, &mut Command::new("true"), script);
    }
    gate.ensure_sysroot();
    let order: Vec<&str> = gate.res.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(order, ["host", "sysroot", "v2 a", "v2 b"]);
    assert_eq!(BUILDS.load(Ordering::SeqCst), 1, "built once, the ktest's ensure finds it done");
    let _ = std::fs::remove_dir_all(&root);
}

/// Every script the gate runs goes through `Gate::script` (a plain `gate.step` with `run_status` would skip the
/// sysroot check), and the ktest boots ask for it through `ensure_sysroot`.
#[test]
fn the_gate_runs_its_scripts_through_the_sysroot_check() {
    // The gate's steps and nothing else follow run_test_scripts in suite/gate.rs and run_part_a in suite/part_a.rs: a
    // function that is no step would be read as one here, so a new one is named in this list or goes elsewhere.
    let fns_after = |src: &'static str, first: &str| -> Vec<&'static str> {
        let body = &src[src.find(first).unwrap()..];
        body.lines().filter_map(|l| l.split("fn ").nth(1).filter(|_| !l.starts_with(' ')).and_then(|r| r.split('(').next())).collect()
    };
    let src = include_str!("suite/gate.rs");
    let body = &src[src.find("fn run_test_scripts").unwrap()..];
    // W59: the ktest boots and the scenarios are part B (suite/part_b.rs), which asks for the sysroot first.
    assert_eq!(fns_after(src, "fn run_test_scripts"), ["run_test_scripts"]);
    let a = include_str!("suite/part_a.rs");
    assert_eq!(fns_after(a, "fn run_part_a"), ["run_part_a", "bash_script", "host_script_steps", "cmd_test_host", "cmd_precheck"]);
    let part_b = include_str!("suite/part_b.rs");
    for b in [body, a, part_b] {
        assert!(!b.contains("run_status(&mut w"), "a script step bypasses Gate::script");
        assert!(!b.contains("gate.step(\"sysroot\""));
    }
    assert!(body.contains("super::part_a::run_part_a(&mut gate);") && body.contains("super::part_b::part_b(&mut gate, &mut ran_scripts);"));
    let pb = &part_b[part_b.find("pub(super) fn part_b(").unwrap()..];
    assert!(pb.find("gate.ensure_sysroot();").unwrap() < pb.find("jobs::run(").unwrap());
    // The script steps are a table now: each row goes through the one `gate.script` call of the loop.
    assert!(a.contains("for st in SCRIPT_STEPS {") && a.matches("gate.script(").count() == 1 && a.contains("gate.script(st.name, &mut w, st.script);"));
    let scripts = super::host_steps::SCRIPT_STEPS.len();
    assert!(scripts >= 4, "{scripts} script steps");
}

/// Every step leaves one record with its verdict and seconds.
#[test]
fn each_step_is_recorded() {
    let root = std::env::temp_dir().join(format!("xtask-gate-rec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let run = crate::testreg::record::Run::open(&root, crate::testreg::record::RunKind::Gate).unwrap();
    let mut gate = Gate { root: &root, res: Vec::new(), interim: None, sysroot_done: true, build_sysroot: fake_build, rec: Some(run.clone()), t0: Instant::now() };
    gate.step("green one", || Ok(()));
    gate.step("red one", || Err("no".into()));
    let lines = crate::testreg::record::read_file(run.path()).unwrap();
    let got: Vec<(String, String, Option<String>)> = lines
        .iter()
        .filter(|j| j.get("type").and_then(|t| t.as_str()) == Some("test"))
        .map(|j| {
            let s = |k: &str| j.get(k).and_then(|v| v.as_str()).map(String::from);
            (s("id").unwrap(), s("result").unwrap(), s("message"))
        })
        .collect();
    // A red step's error is its record's message (`xtask reds` reads it), a green one has none.
    assert_eq!(got, [("step:green one".into(), "pass".into(), None), ("step:red one".into(), "fail".into(), Some("no".into()))]);
    assert_eq!(gate.res, [("green one".to_string(), true), ("red one".to_string(), false)]);
    let _ = std::fs::remove_dir_all(&root);
}

/// The step names gate.rs uses are the ones of the one table (suite/host_steps.rs), which `stable.txt`'s steps and
/// the register read.
#[test]
fn the_gate_names_its_steps_from_the_table() {
    use super::host_steps::{GATE_BOOTS, HOST_STEPS, MEASURE_BUILD, REGISTER, SCRIPT_STEPS, SOURCE_CHECKS, WARNINGS};
    let tables = HOST_STEPS.iter().map(|s| s.name).chain(SCRIPT_STEPS.iter().map(|s| s.name)).chain(GATE_BOOTS.iter().map(|b| b.name));
    let checks = SOURCE_CHECKS.iter().chain([&MEASURE_BUILD, &REGISTER, &WARNINGS]).map(|c| c.name);
    let mut used: std::collections::BTreeSet<String> = tables.chain(checks).map(String::from).collect();
    // W59: part B takes its steps from the table (suite/part_b.rs `steps`); part_b_tests.rs checks that each of them
    // gets its verdict.
    used.extend(super::super::part_b::steps().into_iter().map(String::from));
    for src in [include_str!("suite/gate.rs"), include_str!("suite/part_a.rs"), include_str!("suite/hostphase.rs"), include_str!("suite/part_b.rs")] {
        for pat in ["step(\"", "script(\"", "boot(\"", "ended(\"", "wants(\""] {
            for (at, _) in src.match_indices(pat) {
                let rest = &src[at + pat.len()..];
                used.insert(rest[..rest.find('"').unwrap()].to_string());
            }
        }
    }
    let table: std::collections::BTreeSet<String> = super::host_steps::GATE_STEPS.iter().map(|s| s.name.to_string()).collect();
    assert_eq!(used, table);
    let root = crate::util::root();
    for st in super::host_steps::SCRIPT_STEPS {
        assert!(root.join(st.script).is_file(), "{}: {}", st.name, st.script);
    }
    assert!(super::host_steps::gate_boot_named("gate/nmi-nested") && !super::host_steps::gate_boot_named("gate/none"));
}
