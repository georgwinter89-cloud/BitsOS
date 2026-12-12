use crate::common::*;
use std::process::Command;

/// A desk folder, a checkout with the sysroot, a worktree of lane us and the fake cargo.
fn setup(tag: &str) -> Tmp {
    let t = Tmp::new(tag);
    std::fs::create_dir_all(t.p("checkout/user/sysroot/out/sysroot")).unwrap();
    t.repo("wt", &[("a.txt", "a\n")]);
    std::fs::write(t.p("wt/.lane"), "us\n").unwrap();
    t.fake("cargo", CARGO_SHIM);
    fake_df(&t, 100);
    t
}

fn wave() -> String {
    format!("t{}", std::process::id())
}

fn gate(t: &Tmp, part: &str) -> Command {
    let line = format!(". {} {} {} us && exec desk-sh {} {} {part}", script("env.sh"), wave(), t.s("wt"), script("gate.sh"), t.s("wt"));
    let mut c = t.bash(&["-c", &line]);
    c.env("SHIM_LOCK", t.p("base/desk/gate.lock"));
    c
}

/// The gate runs the part's xtask command inside gate.lock, at the caller's own nice (no nice of its own) and in a
/// scope of CPU weight 1000; its log, run.txt (with the free space and the sizes), the logs and records it wrote (not
/// older ones) land in the results.
#[test]
fn the_gate_runs_in_its_lock_at_high_weight_and_keeps_its_results() {
    let t = setup("gate");
    std::fs::create_dir_all(t.p("wt/target/xtask")).unwrap();
    std::fs::write(t.p("wt/target/xtask/old.log"), "old\n").unwrap();
    assert!(Command::new("touch").args(["-d", "1 hour ago"]).arg(t.p("wt/target/xtask/old.log")).status().unwrap().success());
    let (code, out) = run(gate(&t, "A"));
    assert_eq!(code, 0, "{out}");
    let dir = format!("results/{}/gate-A", wave());
    let log = t.read(&format!("{dir}/run.log"));
    for want in ["shim: args xtask test-host".to_string(), format!("shim: nice {}", own_nice()), "shim: weight 1000".into(), "shim: gate.lock held".into()] {
        assert!(log.lines().any(|l| l == want), "no {want:?} in {log}");
    }
    let rec = t.read(&format!("{dir}/run.txt"));
    let head = t.git("wt", &["rev-parse", "HEAD"]);
    for want in [format!("commit: {head}"), "exit: 0".into(), "xtask: step host tests: 3 s".into()] {
        assert!(rec.lines().any(|l| l == want), "no {want:?} in {rec}");
    }
    assert!(rec.contains("CPUWeight 1000") && rec.contains("start loadavg: ") && rec.contains("end MemAvailable: "), "{rec}");
    for want in ["start free GB on the worktree's disk: 100, on the results' disk: 100", "end target size: ", "end results folder size: "] {
        assert!(rec.lines().any(|l| l.starts_with(want)), "no {want:?} in {rec}");
    }
    for kept in ["logs/ktest-plain.log", "logs/runs/zz-10-a/output.log", "records/r1.jsonl"] {
        assert!(t.p(&format!("{dir}/{kept}")).is_file(), "{kept} not kept");
    }
    assert!(!t.p(&format!("{dir}/logs/old.log")).exists(), "a log of an earlier run was copied");

    let mut c = gate(&t, "B");
    c.env("SHIM_EXIT", "1");
    let (code, out) = run(c);
    assert_eq!(code, 1, "{out}");
    let rec = t.read(&format!("results/{}/gate-B/run.txt", wave()));
    assert!(rec.contains("exit: 1") && t.read(&format!("results/{}/gate-B/run.log", wave())).contains("args xtask test-qemu"), "{rec}");
    let (code, out) = run(gate(&t, "both"));
    assert_eq!(code, 0, "{out}");
    let (code, out) = run(gate(&t, "both"));
    assert_eq!(code, 0, "{out}");
    let again = t.read(&format!("results/{}/gate-both-2/run.log", wave()));
    assert!(again.contains("args xtask test"), "a repeated run keeps its own folder: {again}");
}

/// At nice 19 the dynamic check above cannot see a nice that gate.sh added, so the gate's path (gate.sh and lib.sh)
/// is also read: it starts nothing through nice, renice, ionice or chrt and sets no Nice= on its scope.
#[test]
fn the_gate_path_sets_no_nice() {
    let seen = |l: &str| unquoted(l).split_whitespace().any(|w| w == "nice");
    assert!(seen("\tnice -n 5 cargo x # y") && !seen("echo \"runs at nice $n\"") && !seen("# nice"), "the reading itself");
    for f in ["gate.sh", "lib.sh", "envlib.sh"] {
        let text = std::fs::read_to_string(desk().join(f)).unwrap();
        for (n, line) in text.lines().enumerate() {
            let code = unquoted(line);
            let words: Vec<&str> = code.split(|c: char| c.is_whitespace() || c == ';' || c == '(' || c == '|' || c == '&').collect();
            for w in ["nice", "renice", "ionice", "chrt"] {
                assert!(!words.contains(&w), "{f}:{} starts {w}: {line}", n + 1);
            }
            assert!(!code.contains("Nice="), "{f}:{} sets Nice=: {line}", n + 1);
        }
    }
}

/// A line of shell without its comment and its quoted words, which name things the line does not run.
fn unquoted(line: &str) -> String {
    if line.trim_start().starts_with('#') {
        return String::new();
    }
    let mut out = String::new();
    let mut quote = None;
    for c in line.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '#') if out.ends_with(' ') => break,
            (None, _) => out.push(c),
            _ => {}
        }
    }
    out
}

/// TERM to a running gate stops its scope with every process in it, writes the record and frees gate.lock.
#[test]
fn a_stopped_gate_stops_its_run_and_keeps_the_record() {
    let t = setup("gate-term");
    let mut c = gate(&t, "A");
    c.env("SHIM_SLEEP", "300").stdout(std::fs::File::create(t.p("out.txt")).unwrap()).stderr(std::fs::File::create(t.p("err.txt")).unwrap());
    let mut g = c.spawn().unwrap();
    let log = t.p(&format!("results/{}/gate-A/run.log", wave()));
    let mut shim = None;
    for _ in 0..200 {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("xtask: step host tests") {
            shim = text.lines().find_map(|l| l.strip_prefix("shim: pid ").map(str::to_string));
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let shim = shim.unwrap_or_else(|| panic!("the fake cargo never started: {}", t.read("out.txt")));
    assert!(Command::new("kill").args(["-TERM", &g.id().to_string()]).status().unwrap().success());
    let mut st = None;
    for _ in 0..600 {
        if let Some(s) = g.try_wait().unwrap() {
            st = Some(s);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let Some(st) = st else {
        let scope = format!("desk-gate-{}-A-{}.scope", wave(), g.id());
        g.kill().unwrap();
        if !Command::new("systemctl").args(["--user", "stop", &scope]).status().is_ok_and(|s| s.success()) {
            eprintln!("note: the scope {scope} may still run its sleep");
        }
        panic!("the gate went on for 30 s after TERM: {}", t.read("err.txt"));
    };
    assert!(!st.success(), "a stopped gate said success");
    assert!(!std::path::Path::new(&format!("/proc/{shim}")).exists(), "the fake cargo {shim} outlived the stopped gate");
    let rec = t.read(&format!("results/{}/gate-A/run.txt", wave()));
    assert!(rec.contains("interrupted: the scope desk-gate-") && rec.contains("exit: "), "{rec}");
    assert!(t.read("err.txt").contains("desk: interrupted: stopping the scope"), "{}", t.read("err.txt"));
    let free = Command::new("flock").args(["-n"]).arg(t.p("base/desk/gate.lock")).arg("true").status().unwrap().success();
    assert!(free, "gate.lock is still held after the gate stopped");
}

/// Below 50 GB free on the worktree's or the results' disk the gate refuses before it runs anything; the real df
/// gives free_gb a number.
#[test]
fn the_gate_refuses_a_full_disk() {
    let t = setup("gate-disk");
    fake_df(&t, 10);
    let (code, out) = run(gate(&t, "A"));
    assert!(code == 2 && out.contains("only 10 GB free on the disk of") && out.contains("below 50 GB"), "{code}: {out}");
    assert!(!out.contains("shim: args"), "the gate ran on a full disk: {out}");
    let mut c = Command::new(t.p("bin/desk-sh"));
    c.args(["-c", &format!(". {} && free_gb /", script("lib.sh"))]);
    let (code, out) = run(c);
    assert!(code == 0 && !out.trim().is_empty() && out.trim().bytes().all(|b| b.is_ascii_digit()), "{code}: {out}");
}

/// A gate waits while another holds gate.lock and runs once it is free.
#[test]
fn a_second_gate_waits_for_the_lock() {
    let t = setup("gate-wait");
    let holder = hold(&t.p("base/desk/gate.lock"));
    let mut c = gate(&t, "A");
    c.stdout(std::fs::File::create(t.p("out.txt")).unwrap());
    let mut g = c.spawn().unwrap();
    let mut waited = false;
    for _ in 0..100 {
        if t.read("out.txt").contains("desk: waiting for gate.lock") {
            waited = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    let still = g.try_wait().unwrap().is_none();
    release(holder);
    let st = g.wait().unwrap();
    assert!(waited && still, "the gate did not wait: {}", t.read("out.txt"));
    assert!(st.success(), "{}", t.read("out.txt"));
    assert!(t.read(&format!("results/{}/gate-A/run.log", wave())).contains("args xtask test-host"));
}

/// The gate refuses with exit 2 and a plain reason, running nothing: while a full run holds fullrun.lock, without
/// env.sh, for an unknown part, and without a user manager (XDG_RUNTIME_DIR).
#[test]
fn the_gate_refuses_what_it_cannot_run() {
    let t = setup("gate-no");
    let holder = hold(&t.p("base/desk/fullrun.lock"));
    let g = gate(&t, "A").stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    let pid = g.id();
    let o = g.wait_with_output().unwrap();
    release(holder);
    let out = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(o.status.code() == Some(2) && out.contains("a full run on main is running"), "{:?}: {out}", o.status);
    // It took gate.lock before it looked at fullrun.lock, so a full run starting in the same moment sees the gate.
    assert_eq!(std::fs::read_to_string(t.p("base/desk/gate.lock")).unwrap_or_default(), format!("{pid}\n"), "the gate looked at fullrun.lock before it held gate.lock");
    let (code, out) = run(gate(&t, "C"));
    assert!(code == 2 && out.contains("the part is A, B or both"), "{code}: {out}");
    let (code, out) = run(t.bash(&[&script("gate.sh"), &t.s("wt"), "A"]));
    assert!(code == 2 && out.contains("source host/desk/env.sh"), "{code}: {out}");
    let mut c = gate(&t, "A");
    c.env_remove("XDG_RUNTIME_DIR");
    let (code, out) = run(c);
    assert!(code == 2 && out.contains("XDG_RUNTIME_DIR is not set"), "{code}: {out}");
    assert!(!t.p("results").join(wave()).join("gate-A/run.log").exists(), "a refused gate ran");
}

fn fullrun_setup(tag: &str) -> Tmp {
    let t = setup(tag);
    t.repo("checkout", &[("b.txt", "b\n")]);
    for d in ["user/sysroot/out", "user/ports/bubblewrap/build", "user/ports/bubblewrap/out", "user/ports/busybox/build", "user/ports/busybox/out", "user/ports/llama-cpp/build", "user/ports/llama-cpp/out", "user/ports/wine-wayland/out", "target/xtask/pkg/stick", "target/xtask/pkg/bin", "target/xtask/pkg/locale", "target/xtask/pkg/cargo"] {
        std::fs::create_dir_all(t.p("prebuilt").join(d)).unwrap();
        std::fs::write(t.p("prebuilt").join(d).join("f"), "f\n").unwrap();
    }
    t
}

fn fullrun(t: &Tmp, commit: &str) -> Command {
    let mut c = t.bash(&[&script("fullrun.sh"), commit]);
    c.env("SHIM_LOCK", t.p("base/desk/gate.lock"));
    c
}

/// The full run makes its worktree once (lane desk, the prebuilt trees, never pkg/cargo), runs cargo xtask fullrun
/// at nice 19 (whatever the caller's nice) in a scope of weight 10 with gate.lock free, keeps its results per commit, and reuses the worktree.
#[test]
fn the_full_run_runs_low_and_outside_the_gate_lock() {
    let t = fullrun_setup("fullrun");
    let head = t.git("checkout", &["rev-parse", "HEAD"]);
    let (code, out) = run(fullrun(&t, "main"));
    assert_eq!(code, 0, "{out}");
    let dir = format!("results/main-{}/fullrun", &head[..8]);
    let log = t.read(&format!("{dir}/run.log"));
    for want in ["shim: args xtask fullrun".to_string(), "shim: nice 19".into(), "shim: weight 10".into(), "shim: gate.lock free".into()] {
        assert!(log.lines().any(|l| l == want), "no {want:?} in {log}");
    }
    assert_eq!(t.read("fullrun/.lane"), "desk\n");
    assert_eq!(t.git("fullrun", &["rev-parse", "HEAD"]), head);
    assert!(t.p("fullrun/target/xtask/pkg/stick/f").is_file() && t.p("fullrun/user/ports/llama-cpp/out/f").is_file());
    assert!(!t.p("fullrun/target/xtask/pkg/cargo").exists(), "pkg/cargo was copied");
    assert!(t.read(&format!("{dir}/run.txt")).contains("exit: 0"));
    let next = t.commit("checkout", &[("b.txt", "c\n")], "next");
    let (code, out) = run(fullrun(&t, &next));
    assert_eq!(code, 0, "{out}");
    assert_eq!(t.git("fullrun", &["rev-parse", "HEAD"]), next);
    assert!(t.p(&format!("results/main-{}/fullrun/run.txt", &next[..8])).is_file());
}

/// A second full run, a full run beside a gate and a full run of a commit not on main are refused with exit 2.
#[test]
fn the_full_run_refuses_a_second_run_a_gate_and_other_branches() {
    let t = fullrun_setup("fullrun-no");
    let holder = hold(&t.p("base/desk/fullrun.lock"));
    let (code, out) = run(fullrun(&t, "main"));
    release(holder);
    assert!(code == 2 && out.contains("a full run is already running"), "{code}: {out}");
    let holder = hold(&t.p("base/desk/gate.lock"));
    let f = fullrun(&t, "main").stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    let pid = f.id();
    let o = f.wait_with_output().unwrap();
    release(holder);
    let out = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(o.status.code() == Some(2) && out.contains("a gate holds gate.lock"), "{:?}: {out}", o.status);
    assert_eq!(std::fs::read_to_string(t.p("base/desk/fullrun.lock")).unwrap_or_default(), format!("{pid}\n"), "the full run looked at gate.lock before it held fullrun.lock");
    t.git("checkout", &["checkout", "--quiet", "-b", "side"]);
    let side = t.commit("checkout", &[("s.txt", "s\n")], "side");
    let (code, out) = run(fullrun(&t, &side));
    assert!(code == 2 && out.contains("is not on main"), "{code}: {out}");
    assert!(!t.p("fullrun").exists(), "a refused full run made its worktree");
}

/// gate.sh, fullrun.sh, release.sh and install.sh refuse a wave agent (BITSOS_AGENT set) with exit 2 and take no lock.
#[test]
fn a_wave_agent_never_runs_the_desks_scripts() {
    let t = setup("agent");
    for name in ["gate.sh", "fullrun.sh", "release.sh", "install.sh"] {
        let out = t.bash(&[&script(name), "x"]).env("BITSOS_AGENT", "lane SK").output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{name}: {err}");
        assert!(err.contains("is the desk's alone") && err.contains("lane SK"), "{name}: {err}");
    }
    assert!(!t.p("base/desk/gate.lock").exists(), "a refused gate took its lock");
}
