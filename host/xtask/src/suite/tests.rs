//! Host tests of suite.rs.
use super::*;
use crate::buildlint::source::mentions_unsafe;

/// A run of scripts that records nothing.
fn no_rec() -> ScenarioCtx {
    ScenarioCtx { rec: None, step: "test", t0: Instant::now() }
}

/// A script's record: one line with its verdict and seconds, the image and guest seconds its children wrote
/// summed, and the environment that lets the children join.
#[test]
fn a_scenario_is_recorded_with_its_childrens_phases() {
    let root = std::env::temp_dir().join(format!("xt-scen-rec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("a.sh");
    let phase = |p: &str, s: &str| format!("echo '{{\"type\":\"phase\",\"scenario\":\"'$BITSOS_RESULTS_SCENARIO'\",\"phase\":\"{p}\",\"secs\":{s}}}' >> \"$BITSOS_RESULTS\"\n");
    std::fs::write(&path, format!("{}{}{}exit 0\n", phase("image", "60.5"), phase("guest", "4"), phase("guest", "1.5"))).unwrap();
    let s = Script::new("bt", "a", path);
    let run = Run::open(&root, RunKind::Scenario).unwrap();
    let ctx = ScenarioCtx { rec: Some(run.clone()), step: "scenario", t0: Instant::now() };
    let (ok, msg) = run_script(&root, &s, Duration::from_secs(30), &ctx);
    assert!(ok, "{msg}");
    assert_eq!(rec::phase_sums(run.path(), "bt/a"), (Some(60.5), Some(5.5)));
    assert_eq!(rec::phase_sums(run.path(), "bt/b"), (None, None));
    let lines = rec::read_file(run.path()).unwrap();
    let tests: Vec<_> = lines.iter().filter(|j| j.get("type").and_then(|t| t.as_str()) == Some("test")).collect();
    assert_eq!(tests.len(), 1);
    let t = tests[0];
    let get = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    assert_eq!((get("id").as_str(), get("result").as_str(), get("step").as_str(), get("scenario").as_str()), ("scenario:bt/a", "pass", "scenario", ""));
    assert!(matches!(t.get("secs"), Some(crate::abi_diff::Json::Num(_))));
    let _ = std::fs::remove_dir_all(&root);
}

/// INT-W38: a script that empties its run dir (and so unlinks output.log) and then says it skipped is still red,
/// and its log is back in the run dir.
#[test]
fn a_skip_after_the_run_dir_was_emptied_is_red() {
    let root = std::env::temp_dir().join(format!("xt-runscript-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("wipe.sh");
    std::fs::write(&path, "rm -rf \"$BITSOS_RUN_DIR\"; mkdir -p \"$BITSOS_RUN_DIR\"; echo 'SKIP: tool missing'; exit 0\n").unwrap();
    let s = Script::new("bt", "wipe", path);
    let (ok, msg) = run_script(&root, &s, Duration::from_secs(30), &no_rec());
    assert!(!ok && msg.contains("SKIP: tool missing"), "{msg}");
    let log = std::fs::read_to_string(xdir(&root).join("runs/bt-wipe/output.log")).unwrap();
    assert!(log.contains("SKIP: tool missing"), "{log}");
    let _ = std::fs::remove_dir_all(&root);
}

/// SK: every script the gate runs without a class is there and may run in QEMU.
#[test]
fn always_in_gate_scripts_exist() {
    let root = crate::util::root();
    for run in ALWAYS_IN_GATE {
        let s = script_of(&root, run).unwrap_or_else(|| panic!("{run}: no host/tests/{run}.sh"));
        assert!(!s.marks.minipc, "{run} carries `# minipc:`");
    }
}

/// Made honest: without a home to search for the gate is red, never a green "skipped".
#[test]
fn the_home_gate_without_a_home_is_red() {
    let root = crate::util::root();
    for home in ["", "relative/x", "/"] {
        assert!(home_gate(&root, home).unwrap_err().contains("cannot search"), "{home:?}");
    }
}

/// Made honest: a folder of scripts that cannot be read is an error, not a run without its scripts; a run dir
/// that cannot be cleared is red, its old logs never count.
#[test]
fn unreadable_script_folders_and_stuck_run_dirs_are_red() {
    let root = std::env::temp_dir().join(format!("xt-honest-{}", std::process::id()));
    crate::util::unstick(&root);
    let d = root.join("host/tests/bt");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a.sh"), "exit 0\n").unwrap();
    crate::util::unreadable_dir(&root.join("host/tests/yy"));
    assert!(find_scripts(&root, false).err().is_some_and(|e| e.contains("host/tests/yy")));
    std::fs::set_permissions(root.join("host/tests/yy"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    assert_eq!(find_scripts(&root, false).unwrap().len(), 1);
    let run = xdir(&root).join("runs/bt-a");
    crate::util::stuck_dir(&run);
    let s = Script::new("bt", "a", d.join("a.sh"));
    let (ok, msg) = run_script(&root, &s, Duration::from_secs(10), &no_rec());
    assert!(!ok && msg.starts_with("cannot clear"), "{msg}");
    crate::util::unstick(&run);
    assert!(run_script(&root, &s, Duration::from_secs(10), &no_rec()).0);
    let _ = std::fs::remove_dir_all(&root);
}

/// Outcome 3: a script that cannot be read has no marks (it runs, and bash fails on it), and says why.
#[test]
fn an_unreadable_script_has_no_marks_and_a_warning() {
    let d = std::env::temp_dir().join(format!("xt-marks-{}", std::process::id()));
    crate::util::unstick(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a.sh"), "# slow\n# helper\n").unwrap();
    crate::util::unreadable(&d.join("a.sh"));
    crate::util::take_warnings();
    let m = marks(&d.join("a.sh"));
    assert!(!m.slow && !m.helper && !m.minipc && m.limit.is_none());
    assert!(crate::util::take_warnings()[0].contains("cannot read the marks"));
    std::fs::write(d.join("b.sh"), "# time-limit: soon\n").unwrap();
    assert_eq!(script_limit(&marks(&d.join("b.sh")), Duration::from_secs(DEFAULT_SCRIPT_TIMEOUT_S)), Duration::from_secs(DEFAULT_SCRIPT_TIMEOUT_S));
    assert!(crate::util::take_warnings()[0].contains("is no number"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn home_lines_find_the_home_as_a_path_only() {
    let t = b"a\nx=/home/ann/BitsOS/y\n'/home/ann'\n/home/anna/x\n/home/ann.bak\n$HOME/BitsOS\n/home/ann";
    assert_eq!(home_lines(t, "/home/ann"), [2, 3, 7]);
    assert!(home_lines(b"/data/home/1000/Downloads\n", "/home/ann").is_empty());
}

#[test]
fn the_tree_names_no_home_outside_plan() {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    if std::env::var("HOME").is_ok_and(|h| h.matches('/').count() >= 2) {
        home_path_gate(root).unwrap();
    }
}

#[test]
fn warning_lines_are_found() {
    let out = "   Compiling a v0.1.0\nwarning: unused import: `x`\n --> a.rs:1:5\nwarning: `a` (lib) generated 1 warning\n    Finished `dev`\n";
    assert_eq!(warning_lines(out).len(), 2);
    assert!(warning_lines("    Finished `dev` profile\nerror: no\n").is_empty());
}

#[test]
fn kernel_rustflags_from_config() {
    let cfg = "[build]\nx = 1\n[target.x86_64-unknown-none]\nrustflags = [\n  \"-C\", \"code-model=kernel\",\n  # a \"comment\"\n  \"-C\", \"force-frame-pointers=yes\",\n]\n[target.x86_64-unknown-uefi]\nrustflags = [\"-C\", \"x\"]\n";
    assert_eq!(kernel_rustflags(cfg), ["-C", "code-model=kernel", "-C", "force-frame-pointers=yes"]);
    let real = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.cargo/config.toml")).unwrap();
    assert!(kernel_rustflags(&real).iter().any(|f| f == "code-model=kernel"));
}

#[test]
fn unsafe_outside_src_detection() {
    assert!(mentions_unsafe("fn f() { unsafe { g() } }\n"));
    assert!(!mentions_unsafe("// unsafe here is only a comment\nfn f() {}\n"));
    assert!(!mentions_unsafe("fn unsafe_name() {}\n"));
}

#[test]
fn forbid_unsafe_detection() {
    assert!(has_forbid_unsafe("//! doc\n#![no_std]\n#![forbid(unsafe_code)]\npub fn f() {}\n"));
    assert!(has_forbid_unsafe("#![cfg_attr(not(test), no_std)]\n\n// c\n#![forbid(unsafe_code)]\n"));
    assert!(!has_forbid_unsafe("#![no_std]\npub fn f() {}\n#![forbid(unsafe_code)]\n"));
    assert!(!has_forbid_unsafe("#![no_std]\n// forbid(unsafe_code) in a comment\n"));
    assert!(!has_forbid_unsafe("#![deny(unsafe_code)]\n"));
    assert!(!has_forbid_unsafe(""));
}

#[test]
fn rustc_date() {
    assert_eq!(parse_rustc_date("rustc 1.101.0-nightly (822182db4 2026-10-13)").as_deref(), Some("2026-10-13"));
    assert_eq!(parse_rustc_date("rustc 1.99.0 (abc 2026-01-01)").as_deref(), Some("2026-01-01"));
    assert_eq!(parse_rustc_date("nothing"), None);
}

#[test]
fn slow_marker_in_first_lines() {
    let d = std::env::temp_dir().join(format!("xt-slow-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a.sh"), "#!/bin/bash\n# slow\necho\n").unwrap();
    std::fs::write(d.join("b.sh"), "#!/bin/bash\necho slow\n").unwrap();
    assert!(marks(&d.join("a.sh")).slow);
    assert!(!marks(&d.join("b.sh")).slow);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_script_can_only_lengthen_its_limit() {
    let d = std::env::temp_dir().join(format!("xt-limit-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a.sh"), "#!/bin/bash\n# time-limit: 1500\necho\n").unwrap();
    std::fs::write(d.join("b.sh"), "#!/bin/bash\necho time-limit: 1500\n").unwrap();
    let dflt = Duration::from_secs(DEFAULT_SCRIPT_TIMEOUT_S);
    assert_eq!(script_limit(&marks(&d.join("a.sh")), dflt), Duration::from_secs(1500));
    assert_eq!(script_limit(&marks(&d.join("b.sh")), dflt), dflt);
    assert_eq!(script_limit(&marks(&d.join("a.sh")), Duration::from_secs(5)), Duration::from_secs(5), "a short limit asked for stays");
    assert_eq!(script_limit(&marks(&d.join("a.sh")), Duration::from_secs(2000)), Duration::from_secs(2000));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_timeout_names_the_newest_serial_log() {
    let d = std::env::temp_dir().join(format!("xt-serial-{}", std::process::id()));
    std::fs::create_dir_all(d.join("sub")).unwrap();
    assert_eq!(newest_serial_age(&d, 3), None);
    std::fs::write(d.join("output.log"), "x").unwrap();
    assert_eq!(newest_serial_age(&d, 3), None, "only serial logs count");
    std::fs::write(d.join("sub/serial-2.log"), "x").unwrap();
    assert!(newest_serial_age(&d, 3).is_some_and(|a| a < Duration::from_secs(60)));
    assert_eq!(newest_serial_age(&d, 0), None);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn scenario_scripts_run_with_env_and_timeout() {
    let root = std::env::temp_dir().join(format!("xt-fullrun-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let d = root.join("host/tests/bt");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a_ok.sh"), "echo lane=$BITSOS_LANE $BITSOS_PORT_LO-$BITSOS_PORT_HI\ntest -d \"$BITSOS_RUN_DIR\"\n").unwrap();
    std::fs::write(d.join("b_bad.sh"), "exit 3\n").unwrap();
    std::fs::write(d.join("c_slow.sh"), "# slow\nsleep 30\n").unwrap();
    std::fs::write(d.join("d_tree.sh"), "#!/bin/bash\n# minipc: the check list\nexit 9\n").unwrap();
    std::fs::write(d.join("e_help.sh"), "#!/bin/bash\n# helper: called by the others\nexit 9\n").unwrap();
    std::fs::create_dir_all(root.join("host/tests/minipc")).unwrap();
    std::fs::write(root.join("host/tests/minipc/desk.sh"), "exit 9\n").unwrap();
    let chains = find_scripts(&root, false).unwrap();
    assert_eq!(chains.len(), 1);
    assert_eq!(chains[0].1.len(), 3);
    assert_eq!(find_scripts(&root, true).unwrap()[0].1.len(), 2);
    let sc = &chains[0].1;
    assert!(run_script(&root, &sc[0], Duration::from_secs(10), &no_rec()).0);
    let log = std::fs::read_to_string(xdir(&root).join("runs/bt-a_ok/output.log")).unwrap();
    assert!(log.contains("lane=bt 20500-20999"), "{log}");
    assert!(!run_script(&root, &sc[1], Duration::from_secs(10), &no_rec()).0);
    let t = Instant::now();
    let (ok, msg) = run_script(&root, &sc[2], Duration::from_secs(1), &no_rec());
    assert!(!ok && msg.contains("timeout") && t.elapsed() < Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&root);
}

/// Made honest: a crate folder, lib.rs or source the forbid-unsafe gate cannot read is red, never a crate unchecked.
#[test]
fn the_unsafe_gate_is_red_on_what_it_cannot_read() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("xt-unsafe-gate-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(root.join("crates/drivers")).unwrap();
    std::fs::create_dir_all(root.join("crates/a/src")).unwrap();
    std::fs::create_dir_all(root.join("crates/a/tests")).unwrap();
    std::fs::write(root.join("crates/a/Cargo.toml"), "").unwrap();
    std::fs::write(root.join("crates/a/src/lib.rs"), "#![forbid(unsafe_code)]\n").unwrap();
    std::fs::write(root.join("crates/a/tests/t.rs"), "fn t() {}\n").unwrap();
    assert!(forbid_unsafe_gate(&root).is_ok());
    let back = |p: &str, m: u32| std::fs::set_permissions(root.join(p), std::fs::Permissions::from_mode(m)).unwrap();
    for (p, mode) in [("crates/a/src/lib.rs", 0o644), ("crates/a/tests/t.rs", 0o644), ("crates/a/tests", 0o755), ("crates/drivers", 0o755)] {
        crate::util::unreadable(&root.join(p));
        assert!(forbid_unsafe_gate(&root).is_err(), "{p} cannot be read: red");
        back(p, mode);
    }
    assert!(forbid_unsafe_gate(&root).is_ok());
    crate::util::unstick(&root);
}

/// Made honest: a tracked file the home gate cannot read is red, never a file passed over.
#[test]
fn the_home_gate_is_red_on_a_file_it_cannot_read() {
    crate::util::need_tools("the_home_gate_is_red_on_a_file_it_cannot_read", &[("git", "git")]);
    let root = std::env::temp_dir().join(format!("xt-home-gate-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "no home here\n").unwrap();
    for args in [&["init", "-q"][..], &["add", "a.txt"]] {
        assert!(Command::new("git").arg("-C").arg(&root).args(args).status().unwrap().success());
    }
    assert!(home_gate(&root, "/home/zz-nobody").is_ok());
    crate::util::unreadable(&root.join("a.txt"));
    assert!(home_gate(&root, "/home/zz-nobody").unwrap_err().contains("cannot read a.txt"));
    crate::util::unstick(&root);
}

/// Made honest: a tracked file whose name is not UTF-8 is red; a lossy name would read as a deleted file and its
/// lines would go unsearched.
#[test]
fn the_home_gate_is_red_on_a_name_that_is_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    crate::util::need_tools("the_home_gate_is_red_on_a_name_that_is_not_utf8", &[("git", "git")]);
    let root = std::env::temp_dir().join(format!("xt-home-gate-name-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(&root).unwrap();
    let name = std::ffi::OsStr::from_bytes(b"bad-\xff.txt");
    std::fs::write(root.join(name), "/home/zz-nobody/x\n").unwrap();
    assert!(Command::new("git").arg("-C").arg(&root).args(["init", "-q"]).status().unwrap().success());
    assert!(Command::new("git").arg("-C").arg(&root).arg("add").arg(name).status().unwrap().success());
    assert!(home_gate(&root, "/home/zz-nobody").unwrap_err().contains("not UTF-8"));
    crate::util::unstick(&root);
}

/// Made honest: a script's log that cannot be read is red, its SKIP line would go unseen.
#[test]
fn a_log_that_cannot_be_read_is_red() {
    use std::os::unix::process::ExitStatusExt;
    let root = std::env::temp_dir().join(format!("xt-log-read-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(&root).unwrap();
    let s = Script { lane: "zz".into(), path: root.join("a.sh"), name: "a".into(), marks: Marks::default() };
    // A folder opens as a file on Linux and fails at the read.
    let mut reader = std::fs::File::open(&root).unwrap();
    let (ok, msg) = script_done(&root, &s, &root.join("run"), &root.join("run/output.log"), &mut reader, std::process::ExitStatus::from_raw(0));
    assert!(!ok && msg.contains("its log cannot be read"), "{msg}");
    crate::util::unstick(&root);
}

/// A red script's record carries the last 5 lines of its log that say RED or FAIL, then its verdict; a green one
/// carries none; a script whose log is gone gives its verdict alone (and says so).
#[test]
fn a_red_scenarios_record_carries_its_last_red_lines() {
    let root = std::env::temp_dir().join(format!("xt-scen-msg-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(&root).unwrap();
    let red = root.join("red.sh");
    std::fs::write(&red, "for i in 1 2 3 4 5 6 7; do echo \"RED: check $i\"; done\necho 'all else ok'\necho 'FAIL: the last'\nexit 1\n").unwrap();
    std::fs::write(root.join("green.sh"), "echo 'RED: only a word'\nexit 0\n").unwrap();
    let run = Run::open(&root, RunKind::Scenario).unwrap();
    let ctx = ScenarioCtx { rec: Some(run.clone()), step: "scenario", t0: Instant::now() };
    let (ok, verdict) = run_script(&root, &Script::new("bt", "red", red), Duration::from_secs(30), &ctx);
    assert!(!ok);
    assert!(run_script(&root, &Script::new("bt", "green", root.join("green.sh")), Duration::from_secs(30), &ctx).0);
    let lines = rec::read_file(run.path()).unwrap();
    let msg = |id: &str| {
        let t = lines.iter().find(|j| j.get("id").and_then(|v| v.as_str()) == Some(id)).unwrap_or_else(|| panic!("{id}"));
        t.get("message").and_then(|v| v.as_str()).map(String::from)
    };
    assert_eq!(msg("scenario:bt/red"), Some(format!("RED: check 4\nRED: check 5\nRED: check 6\nRED: check 7\nFAIL: the last\n{verdict}")));
    assert_eq!(msg("scenario:bt/green"), None);
    let gone = Script::new("bt", "gone", root.join("gone.sh"));
    crate::util::take_warnings();
    assert_eq!(scenario_message(&root, &gone, "exit status: 1"), "exit status: 1");
    assert!(crate::util::take_warnings().iter().any(|w| w.contains("the log of bt/gone")));
    crate::util::unstick(&root);
}

/// `cargo xtask precheck` runs the gate's own checks from the one table and no test: the source checks are the gate's
/// first steps, the measure build, the register and the warnings are part A's steps of those names (the register only
/// lists tests, build rule 12), and precheck's command starts no host test, script or QEMU step. Part A names the checks only through the table, so the two
/// cannot drift apart.
#[test]
fn precheck_runs_the_gates_own_checks_and_no_test() {
    use host_steps::{GATE_STEPS, Part, SOURCE_CHECKS, precheck_checks};
    let names: Vec<&str> = precheck_checks().map(|c| c.name).collect();
    assert_eq!(names, ["forbid-unsafe", "drop-bounds", "home paths", "build rules", "measure build", "test register", "warnings"]);
    let first: Vec<&str> = GATE_STEPS.iter().take(SOURCE_CHECKS.len()).map(|s| s.name).collect();
    assert_eq!(first, names[..SOURCE_CHECKS.len()]);
    for n in &names {
        assert!(GATE_STEPS.iter().any(|s| s.name == *n && s.part == Part::A), "{n}");
    }
    let a = include_str!("part_a.rs");
    let pre = &a[a.find("pub fn cmd_precheck").unwrap()..];
    for no in ["host_phase", "HOST_STEPS", "SCRIPT_STEPS", "run_part_a", "Run::open"] {
        assert!(!pre.contains(no), "precheck reaches {no}");
    }
    assert!(pre.contains("for c in precheck_checks()"));
    for src in [a, include_str!("hostphase.rs")] {
        for lit in ["\"forbid-unsafe\"", "\"drop-bounds\"", "\"home paths\"", "\"build rules\"", "\"measure build\"", "\"test register\"", "\"warnings\""] {
            assert!(!src.contains(lit), "{lit} named beside the table");
        }
    }
    assert!(a.contains("for c in SOURCE_CHECKS {") && a.contains("(REGISTER.run)(root)") && a.contains("(WARNINGS.run)(root)") && include_str!("hostphase.rs").contains("(MEASURE_BUILD.run)(root)"));
}

/// Every gate step is in part A or part B, A first; part A's steps are, in this order, the source checks, the six
/// `cargo test` steps, the measure build, the script steps, the register and the warnings (what `run_part_a` runs).
#[test]
fn part_a_and_part_b_make_the_whole_gate() {
    use host_steps::{GATE_STEPS, HOST_STEPS, MEASURE_BUILD, Part, REGISTER, SCRIPT_STEPS, SOURCE_CHECKS, WARNINGS};
    let parts: Vec<Part> = GATE_STEPS.iter().map(|s| s.part).collect();
    let b_from = parts.iter().position(|p| *p == Part::B).unwrap();
    assert!(parts[b_from..].iter().all(|p| *p == Part::B) && b_from > 0, "A is a prefix: {parts:?}");
    let mut want: Vec<&str> = SOURCE_CHECKS.iter().map(|c| c.name).collect();
    want.extend(HOST_STEPS.iter().map(|h| h.name));
    want.push(MEASURE_BUILD.name);
    want.extend(SCRIPT_STEPS.iter().map(|s| s.name));
    want.extend([REGISTER.name, WARNINGS.name]);
    let a: Vec<&str> = GATE_STEPS[..b_from].iter().map(|s| s.name).collect();
    assert_eq!(a, want);
    let all: std::collections::BTreeSet<&str> = GATE_STEPS.iter().map(|s| s.name).collect();
    assert_eq!(all.len(), GATE_STEPS.len(), "a step name twice");
    let b: Vec<&str> = GATE_STEPS[b_from..].iter().map(|s| s.name).collect();
    assert_eq!(b[..2], ["sysroot", "ledger start"]);
    assert_eq!(b.last(), Some(&"ledger"));
}

/// W59 AF: a scenario folder with no lane port range is red with the reason, before the script runs or its run
/// folder is touched; it never borrows the desk's ports.
#[test]
fn a_folder_without_a_port_range_is_red() {
    let root = std::env::temp_dir().join(format!("xt-noports-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let d = root.join("host/tests/zz");
    std::fs::create_dir_all(&d).unwrap();
    let ran = root.join("ran");
    std::fs::write(d.join("a.sh"), format!("touch {}\n", ran.display())).unwrap();
    let s = Script::new("zz", "a", d.join("a.sh"));
    let (ok, msg) = run_script(&root, &s, Duration::from_secs(10), &no_rec());
    assert!(!ok && msg.contains("host/tests/zz/ has no lane port range"), "{msg}");
    assert!(!ran.exists() && !xdir(&root).join("runs/zz-a").exists(), "the script ran or its run folder was made");
    let _ = std::fs::remove_dir_all(&root);
}

/// Every folder of the real tree that holds scenario scripts has a port range, so no new folder goes red only in
/// the gate.
#[test]
fn every_real_scenario_folder_has_a_port_range() {
    let folders = find_scripts(&crate::util::root(), false).unwrap();
    assert!(folders.len() > 20, "{} folders", folders.len());
    for (folder, _) in folders {
        if let Err(e) = scenario_ports(&folder) {
            panic!("{e}");
        }
    }
}

/// Fullrun's plan after the gate: the scripts the gate did not run, and the open load rows of the tree's
/// plan/KNOWN-REDS.md (`reds::open_load_tests`) in the quiet phase.
#[test]
fn fullruns_plan_runs_the_open_load_rows_alone() {
    let root = std::env::temp_dir().join(format!("xt-fullrun-quiet-{}", std::process::id()));
    crate::util::unstick(&root);
    crate::reds::tests::write_quiet_table(&root);
    std::fs::create_dir_all(root.join("host/tests/rb")).unwrap();
    for s in ["10-ran", "60-reboot-park"] {
        std::fs::write(root.join(format!("host/tests/rb/{s}.sh")), "#!/bin/bash\nexit 0\n").unwrap();
    }
    let plan = fullrun_plan(&root, false, &BTreeSet::from(["rb/10-ran".to_string()])).unwrap();
    let scripts: Vec<String> = plan.scripts.iter().map(|s| format!("{}/{}", s.lane, s.name)).collect();
    assert_eq!(scripts, ["rb/60-reboot-park"]);
    let alone: Vec<String> = plan.alone.iter().map(|t| t.to_string()).collect();
    assert_eq!(alone, crate::reds::tests::QUIET);
    crate::util::unstick(&root);
}
