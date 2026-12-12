//! `test`, `fullrun` and `toolchain`: the gates the desk and every lane run.
use crate::interim::Interim;
use crate::{deps, ktest};
use std::collections::BTreeSet;
use std::os::unix::process::CommandExt;
use crate::image::BuildOpts;
use crate::util::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "suite/gate.rs"]
mod gate;
pub(crate) use part_b::boot_opts_for;
use gate::run_test_scripts;
#[path = "suite/host_steps.rs"]
pub mod host_steps;
#[path = "suite/hostbins.rs"]
mod hostbins;
#[path = "suite/hostjobs.rs"]
mod hostjobs;
#[path = "suite/hostphase.rs"]
mod hostphase;
#[path = "suite/part_a.rs"]
mod part_a;
pub use part_a::{cmd_precheck, cmd_test_host};
#[path = "suite/part_b.rs"]
mod part_b;
#[path = "suite/pool.rs"]
mod pool;
#[path = "suite/jobs.rs"]
pub mod jobs;
#[path = "suite/ktest_split.rs"]
pub mod ktest_split;
use crate::testreg::id::TestId;
use crate::testreg::marks::{Marks, marks};
use crate::testreg::record::{self as rec, Outcome, Run, RunKind, TestRec};

/// A scenario script's time, unless `--script-timeout` says otherwise.
// GX-9b CR-4: 600 s went red on time alone beside other runs (a scenario took 859 s at load 6-13, nothing wrong).
const DEFAULT_SCRIPT_TIMEOUT_S: u64 = 1200;
/// Scripts the gate runs though no test class names them: user space only, host-only scripts of seconds, and QEMU
/// boots of a machine shape no other gate boot has (Georg's list in plan/notes/skripte-142.md). The desktop has no
/// scenario: it draws only on the GPU, which neither QEMU nor this host lends it (Georg 18.11.); its logic is
/// bitscomp's host tests.
pub const ALWAYS_IN_GATE: &[&str] = &[
    "rb/20-reload",
    "ab/30-werhatwas",
    "ab/40-user-start",
    // Wave 62: the session bus and the portal as init starts them (user space only, no ktest class names it).
    "us/95-portal",
    "pk/50-apps-on-data",
    "cl/20-settingsd-qemu",
    "wn/10-launcher",
    "wn/05-stage",
    // Wave 63 (WF): Wine's Notepad against bitscomp with the rebuilt Wayland driver (the stage wn/05 checks).
    "wn/50-window",
    "ab/20-vdso-host",
    "br/10-registered",
    "br/20-launcher",
    "bt/00-host",
    "cp/20-acpi-tables",
    "cp/30-apic-xapic",
    "cp/40-apic-monitor",
    "fs/10-cases-linux",
    "fs/11-dev-cases-linux",
    "fs/12-mmap-linux",
    "fs/13-pipe-linux",
    "fs/14-epoll-linux",
    "fs/15-memfd-linux",
    "fs/16-mountflags-linux",
    "fs/17-memfd-lazy-linux",
    "fs/18-inotify-linux",
    "fs/19-data-linux",
    "fs/40-ext4",
    "gx/30-trace-kit",
    "mcp/05-desk-tools",
    "mcp/10-tools",
    "mcp/20-screen",
    "mm/30-abi-diff",
    "pc/05-remote-desk",
    "pc/07-empty-disk",
    "pc/30-bind",
    "rb/10-klog-config",
    "rb/15-reload-parser",
    "sc/10-threads-boot",
    "us/10-xhci",
    "us/20-enum",
    "wn/15-registered",
    // Wave 63: the winetest comparison's parser, comparer and loop (host only, seconds).
    "wt/10-compare",
    // Wave 68 (FP-1): the built test program of program windows against bitscomp's end (host only).
    "wy/10-progwin-demo",
    // Wave 68 (PK-F, Georg 08.12.: „Ja, immer im Gate“): a program file made by xtask pkgfile, installed by bitspkg
    // (host only, seconds once built).
    "pk/15-pkgfile",
];

/// Crates that may contain `unsafe` (V2-PLAN trusted base).
const TRUSTED: &[&str] = &["hal", "ksync", "mm-core", "kreg"];
/// INT-W19 (AB-14 CR 6): user-mode code built into a kernel crate (outside its src/ tree) that may use `unsafe`,
/// with a SAFETY comment per block (CONTRACTS section 2). Every other .rs file outside a crate's src/ must not.
/// L7-SYNC: the vDSO's getrandom module, and the host test that maps the built image and calls into it.
const USER_MODE_UNSAFE: &[&str] = &["crates/proc/vdso/vdso.rs", "crates/proc/vdso/getrandom.rs", "crates/proc/tests/vdso_image.rs"];

/// True when the inner attributes at the top of a lib.rs contain `#![forbid(unsafe_code)]`.
pub fn has_forbid_unsafe(src: &str) -> bool {
    const ITEMS: &[&str] = &["use ", "pub ", "mod ", "fn ", "extern ", "const ", "static ", "struct ", "enum ", "trait ", "impl", "type ", "macro_rules!", "unsafe ", "#["];
    for l in src.lines() {
        let t = l.trim();
        if t.starts_with("#![") && t.contains("forbid") && t.contains("unsafe_code") {
            return true;
        }
        if ITEMS.iter().any(|p| t.starts_with(p)) {
            return false;
        }
    }
    false
}

/// (crate name, dir) of every crate under crates/ and crates/drivers/. A folder the gate cannot read is an error: its
/// crates would go unchecked.
fn crate_dirs(root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut v = Vec::new();
    for base in ["crates", "crates/drivers"] {
        for e in list_dir(&root.join(base))? {
            let p = e.path();
            if p.join("Cargo.toml").is_file() {
                v.push((e.file_name().to_string_lossy().to_string(), p));
            }
        }
    }
    v.sort();
    Ok(v)
}

pub fn forbid_unsafe_gate(root: &Path) -> Result<(), String> {
    let mut bad = Vec::new();
    for (name, dir) in crate_dirs(root)? {
        if TRUSTED.contains(&name.as_str()) {
            continue;
        }
        let lib = dir.join("src/lib.rs");
        match read_or_absent(&lib) {
            Ok(Some(s)) if has_forbid_unsafe(&s) => {}
            Ok(Some(_)) => bad.push(format!("{} lacks #![forbid(unsafe_code)] at the top", lib.display())),
            Ok(None) => eprintln!("xtask: note: {} has no src/lib.rs, not checked", dir.display()),
            Err(e) => bad.push(format!("cannot read {e}")),
        }
        let mut extra = Vec::new();
        rs_outside_src(&dir, &dir, &mut extra)?;
        for f in extra {
            let rel = f.strip_prefix(root).unwrap_or(&f).to_string_lossy().to_string();
            match std::fs::read_to_string(&f) {
                Ok(s) if USER_MODE_UNSAFE.contains(&rel.as_str()) => {
                    let blocks = s.matches("unsafe {").count() + s.matches("unsafe fn").count();
                    let safety = s.matches("SAFETY").count();
                    if safety < blocks {
                        bad.push(format!("{rel}: {blocks} unsafe block(s) or fn(s) but {safety} SAFETY comment(s)"));
                    }
                }
                Ok(s) if crate::buildlint::source::mentions_unsafe(&s) => bad.push(format!("{rel} uses unsafe outside src/ (allowed only in {USER_MODE_UNSAFE:?})")),
                Ok(_) => {}
                Err(e) => bad.push(format!("{rel}: cannot read: {e}")),
            }
        }
    }
    if bad.is_empty() {
        println!("forbid-unsafe gate: ok");
        Ok(())
    } else {
        for b in &bad {
            println!("forbid-unsafe gate: OFFENDER {b}");
        }
        Err(format!("forbid-unsafe gate: {} offender(s)", bad.len()))
    }
}

/// Every .rs file below `dir` except the crate's own src/ tree and target/ dirs (build scripts' user-mode code).
fn rs_outside_src(krate: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    for e in list_dir(dir)? {
        let p = e.path();
        if p.is_dir() {
            let n = e.file_name();
            if (dir == krate && n == "src") || n == "target" || p.join("Cargo.toml").is_file() {
                continue;
            }
            rs_outside_src(krate, &p, out)?;
        } else if p.extension().is_some_and(|x| x == "rs") && !(dir == krate && e.file_name() == "build.rs") {
            out.push(p);
        }
    }
    Ok(())
}

/// W22/C1: no home value in the public tree. Every tracked file outside plan/ is searched for the absolute home
/// path of the user who runs the gate (`$HOME`, e.g. the desk's own): defaults name `$HOME/...` or an environment
/// variable instead (rb/30-mirror's BITSOS_LISTENER), sample data a neutral home (/home/user). Red when HOME is not
/// an absolute path of at least two components: then there is nothing to search for, and a skip is never green.
pub fn home_path_gate(root: &Path) -> Result<(), String> {
    home_gate(root, &env_var("HOME").unwrap_or_default())
}

fn home_gate(root: &Path, home: &str) -> Result<(), String> {
    let home = home.trim_end_matches('/');
    if !home.starts_with('/') || home.matches('/').count() < 2 {
        return Err(format!("home-path gate: HOME {home:?} is not an absolute home path, so the gate cannot search for it"));
    }
    let mut bad = Vec::new();
    for rel in crate::util::git_z_list(root, &["ls-files", "-z"]).map_err(|e| format!("home-path gate: {e}"))? {
        if rel.starts_with("plan/") {
            continue;
        }
        // A tracked file deleted in this worktree names no home.
        let Some(bytes) = absent(std::fs::read(root.join(&rel))).map_err(|e| format!("home-path gate: cannot read {rel}: {e}"))? else { continue };
        for line in home_lines(&bytes, home) {
            bad.push(format!("{rel}:{line}"));
        }
    }
    if bad.is_empty() {
        println!("home-path gate: ok");
        Ok(())
    } else {
        for b in &bad {
            println!("home-path gate: OFFENDER {b} names {home}");
        }
        Err(format!("home-path gate: {} line(s) name the home {home} (use $HOME/... or an environment variable)", bad.len()))
    }
}

/// The 1-based numbers of the lines of `text` that hold `home` as a path (followed by `/`, a quote, a space, the
/// end or another character that cannot continue a user name).
fn home_lines(text: &[u8], home: &str) -> Vec<usize> {
    let h = home.as_bytes();
    let mut v = Vec::new();
    for (n, line) in text.split(|&b| b == b'\n').enumerate() {
        let hit = line.windows(h.len()).enumerate().any(|(i, w)| {
            w == h && line.get(i + h.len()).is_none_or(|&c| !(c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c == b'.'))
        });
        if hit {
            v.push(n + 1);
        }
    }
    v
}

fn step(name: &str, r: Result<(), String>, results: &mut Vec<(String, bool)>) {
    if let Err(e) = &r {
        println!("xtask: {name}: {e}");
    }
    results.push((name.to_string(), r.is_ok()));
}

fn summary(results: &[(String, bool)]) -> Result<(), String> {
    summary_line(results, None)
}

/// An interim run's line starts with `INTERIM` and says how many tests it left out: it is not the full gate.
fn summary_line(results: &[(String, bool)], interim: Option<&str>) -> Result<(), String> {
    let parts: Vec<String> = results.iter().map(|(n, ok)| format!("{n} {}", if *ok { "green" } else { "RED" })).collect();
    let green = results.iter().all(|(_, ok)| *ok);
    let word = if green { "GREEN" } else { "RED" };
    match interim {
        None => println!("{word}: {}", parts.join(", ")),
        Some(left) => println!("INTERIM {word} (interim run, not the integrator's full run; {left}): {}", parts.join(", ")),
    }
    if green { Ok(()) } else { Err("red".into()) }
}

/// The script of a run name, `<folder>/<script>`.
fn script_of(root: &Path, run: &str) -> Option<Script> {
    let (lane, name) = run.split_once('/')?;
    let path = root.join("host/tests").join(lane).join(format!("{name}.sh"));
    path.is_file().then(|| Script::new(lane, name, path))
}

/// A boot of the gate's release run (its split by area: suite/ktest_split.rs): Safe and Display tests of a release
/// kernel, with the stack budget of MCP's thread.
fn release_ktest_opts(name: &str, filter: &str) -> ktest::KtestOpts {
    ktest::KtestOpts {
        name: name.into(),
        filters: vec![filter.into()],
        timeout: ktest::DEFAULT_TIMEOUT_S,
        build: BuildOpts { release: true, ..BuildOpts::default() },
        net: "virtio".into(),
        extra: vec![],
        config: vec!["ktest_hw=on".into(), "ktest_stack=48".into()],
        exclude: vec![],
        results: None,
    }
}

/// The `warning` lines of a build's output (rustc's and cargo's, the lint summaries included).
pub fn warning_lines(out: &str) -> Vec<String> {
    out.lines().map(str::trim_end).filter(|l| l.starts_with("warning")).map(String::from).collect()
}

/// CONTRACTS §4 (Georg 29.10., INT-W28 post-integration): not one compiler warning in any build the gate made. The
/// gate's builds again, mostly cached by now, so cargo only replays their diagnostics: the host crates with their
/// tests and the host tools' programs, the user workspace with its tests, bitscomp, ctxd and the Rust ABI programs
/// (own workspaces, with their tests), the measuring kernel, the ktest kernel, bitsboot and the user programs (part
/// B's builds: part A counts their warnings, `cargo xtask precheck` too). The lean kernels have their own check
/// (sc/30).
fn warnings_gate(root: &Path) -> Result<(), String> {
    let mut builds: Vec<(&str, Command)> = Vec::new();
    let mut c = cargo(root);
    c.args(["test", "--workspace", "--exclude", "kernel", "--no-run"]);
    builds.push(("host crates", c));
    // A `#[cfg(debug_assertions)]` on a test leaves its helpers unused in a release test build.
    let mut c = cargo(root);
    c.args(["test", "--workspace", "--exclude", "kernel", "--no-run", "--release"]);
    builds.push(("host crates release", c));
    // W59 IM: an unused import showed only in the xtask program's own build, never in a test build: the host tools'
    // programs (xtask, the installer, the desk tool, the generators) as `cargo xtask` and the desk build them.
    let mut c = cargo(root);
    c.args(["build", "--workspace", "--exclude", "kernel", "--exclude", "bitsboot", "--bins"]);
    builds.push(("host tools", c));
    // C1: every user crate's test cfg, not only the ones the gate runs (init, the tools and services too).
    let mut c = cargo(root);
    c.current_dir(root.join("user")).args(["check", "--tests", "--workspace"]);
    builds.push(("user workspace tests", c));
    // bitscomp and its tests as the gate's step builds them (its own workspace, the host's /usr as its Mesa tree).
    let comp = root.join("user/services/bitscomp");
    for (what, args) in [("bitscomp", &["build", "--release", "--offline", "--locked"][..]), ("bitscomp tests", &["test", "--no-run", "--release", "--offline", "--locked"][..])] {
        let mut c = cargo(root);
        c.current_dir(&comp).args(args).env("BITSCOMP_GPU_ROOT", "/usr").env("CARGO_TARGET_DIR", root.join("target/bitscomp"));
        builds.push((what, c));
    }
    // Own workspaces outside user/'s (C1): ctxd with its integration tests, and the ABI diff programs in Rust (built
    // for V2 by `abi-diff` with user/'s stable toolchain).
    let mut c = Command::new("cargo");
    c.current_dir(root.join("user/services/ctxd")).args(["check", "--tests", "--offline"]).env("CARGO_TARGET_DIR", root.join("target/ctxd-check"));
    builds.push(("ctxd tests", c));
    builds.push(("atspid tests", host_steps::own_workspace(root, "atspid", &["check", "--tests"])));
    builds.push(("portald tests", host_steps::own_workspace(root, "portald", &["check", "--tests"])));
    let mut c = Command::new("cargo");
    c.current_dir(root.join("user/abi-tests/rust"))
        .env_remove("RUSTUP_TOOLCHAIN")
        .args(["check", "--tests", "--offline"])
        .env("CARGO_TARGET_DIR", root.join("target/abi-rs-check"));
    builds.push(("abi-rs tests", c));
    let cfg = std::fs::read_to_string(root.join(".cargo/config.toml")).map_err(|e| format!(".cargo/config.toml: {e}"))?;
    let mut flags = kernel_rustflags(&cfg);
    flags.extend(["--cfg".into(), "bitsos_fd_measure".into()]);
    let mut c = cargo(root);
    c.args(["build", "-p", "kernel", "--target", "x86_64-unknown-none"])
        .env("CARGO_TARGET_DIR", root.join("target/measure-build"))
        .env("CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS", flags.join(" "));
    builds.push(("measure kernel", c));
    let mut c = cargo(root);
    c.args(["build", "-p", "kernel", "--target", "x86_64-unknown-none", "--features", "ktest"]);
    builds.push(("ktest kernel", c));
    let mut c = cargo(root);
    c.args(["build", "-p", "bitsboot", "--target", "x86_64-unknown-uefi"]);
    builds.push(("bitsboot", c));
    let mut c = Command::new("cargo");
    c.current_dir(root.join("user"))
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("RUSTUP_TOOLCHAIN")
        .env("BITSOS_BUILD_EPOCH", crate::image::build_epoch(root))
        .args(["build", "--manifest-path", "Cargo.toml", "--target", "x86_64-unknown-linux-musl", "--release", "--target-dir"])
        .arg(root.join("target/user"));
    builds.push(("user programs", c));
    let mut bad = Vec::new();
    for (what, mut c) in builds {
        let out = c.output().map_err(|e| format!("{what}: cannot start cargo: {e}"))?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if !out.status.success() {
            // The cause (a compiler error, a full disk) is in the build's last lines; without them the log says nothing.
            let lines: Vec<&str> = text.lines().collect();
            let tail = lines[lines.len().saturating_sub(20)..].join("\n");
            return Err(format!("{what}: the build failed ({}):\n{tail}", out.status));
        }
        let w = warning_lines(&text);
        eprintln!("xtask: warnings in {what}: {}", w.len());
        for l in w.iter().take(20) {
            eprintln!("  {l}");
        }
        if !w.is_empty() {
            bad.push(format!("{what}: {}", w.len()));
        }
    }
    if bad.is_empty() { Ok(()) } else { Err(format!("compiler warnings (CONTRACTS §4): {}", bad.join(", "))) }
}

/// The kernel target's rustflags from .cargo/config.toml (the quoted words of `[target.x86_64-unknown-none]`'s
/// `rustflags` array; comments skipped).
fn kernel_rustflags(config: &str) -> Vec<String> {
    let mut v = Vec::new();
    let (mut in_target, mut in_array) = (false, false);
    for l in config.lines() {
        let t = before(l, "#").trim();
        if t.starts_with('[') && !in_array {
            in_target = t == "[target.x86_64-unknown-none]";
            continue;
        }
        if in_target && t.starts_with("rustflags") {
            in_array = true;
        }
        if in_array {
            v.extend(t.split('"').skip(1).step_by(2).map(String::from));
            if t.contains(']') {
                in_array = false;
                in_target = false;
            }
        }
    }
    v
}

/// INT-W19 (AB-15 CR 7): the kernel with `--cfg bitsos_fd_measure` (FD-1's measuring build) still compiles
/// (hal::entry::steps, hal::prof, syscall's ab15 ktests). Build only, no run, in a target dir of its own so the
/// gate's kernel is not rebuilt.
fn measure_build(root: &Path) -> Result<(), String> {
    let cfg = std::fs::read_to_string(root.join(".cargo/config.toml")).map_err(|e| format!("measure build: .cargo/config.toml: {e}"))?;
    let mut flags = kernel_rustflags(&cfg);
    if flags.is_empty() {
        return Err("measure build: no kernel rustflags in .cargo/config.toml".into());
    }
    flags.extend(["--cfg".into(), "bitsos_fd_measure".into()]);
    let mut c = cargo(root);
    c.args(["build", "-q", "-p", "kernel", "--target", "x86_64-unknown-none"])
        .env("CARGO_TARGET_DIR", root.join("target/measure-build"))
        .env("CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS", flags.join(" "));
    run_status(&mut c, "cargo build (kernel, --cfg bitsos_fd_measure)")
}

/// `xtask test` is the full gate, part A then part B (`test-host` is part A alone); `--interim` leaves the stable
/// tests out (crate::interim).
pub fn cmd_test(root: &Path, mut a: Args) -> Result<(), String> {
    let interim = a.flag("--interim");
    crate::buildlint::take_base(&mut a)?;
    a.positionals()?;
    let interim = if interim { Some(Interim::load(root)?) } else { None };
    let kind = if interim.is_some() { RunKind::Interim } else { RunKind::Gate };
    run_test_scripts(root, interim, Run::open(root, kind), Instant::now()).0
}

/// `xtask test-qemu`: part B of the gate, the half with QEMU (the desk's run on a quiet host).
pub fn cmd_test_qemu(root: &Path, mut a: Args) -> Result<(), String> {
    let interim = a.flag("--interim");
    a.positionals()?;
    let interim = if interim { Some(Interim::load(root)?) } else { None };
    let kind = if interim.is_some() { RunKind::Interim } else { RunKind::Gate };
    part_b::test_qemu(root, interim, Run::open(root, kind), Instant::now())
}

/// What the scenarios of one run share: where their results go, the step that runs them, the run's start.
#[derive(Clone)]
struct ScenarioCtx {
    rec: Option<Run>,
    step: &'static str,
    t0: Instant,
}

pub(crate) struct Script {
    pub(crate) lane: String,
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    /// Read once, where the script is found (a bad mark is said once).
    pub(crate) marks: Marks,
}

impl Script {
    fn new(lane: &str, name: &str, path: PathBuf) -> Script {
        Script { lane: lane.to_string(), name: name.to_string(), marks: marks(&path), path }
    }
}

/// A script that needs longer than the default says `# time-limit: <seconds>` in its marks (the queue for
/// `cargo xtask image` counts against it: vs/30 lost 18.5 of its 20 minutes that way, VS-H CR 1). It can only lengthen
/// the limit, so a test's own short limit still counts.
fn script_limit(m: &Marks, timeout: Duration) -> Duration {
    match m.limit {
        Some(s) if timeout.as_secs() >= DEFAULT_SCRIPT_TIMEOUT_S => timeout.max(Duration::from_secs(s)),
        _ => timeout,
    }
}

/// VS-H CR 1: how long ago the newest `*serial*` file below `dir` last grew, the line that tells a guest that went
/// silent from a script that ran out of time. None: no such file.
/// A folder or file that cannot be read counts as not there; the error is reported (this only words a timeout).
fn newest_serial_age(dir: &Path, depth: u32) -> Option<Duration> {
    let mut best: Option<Duration> = None;
    for e in entries_reported(dir) {
        let p = e.path();
        let age = if p.is_dir() {
            if depth == 0 { None } else { newest_serial_age(&p, depth - 1) }
        } else if e.file_name().to_string_lossy().contains("serial") {
            let m = report_absent(e.metadata(), || format!("cannot stat {}", p.display()));
            // A file stamped after now (the clock went back) grew just now.
            m.map(|m| m.modified().expect("Linux keeps an mtime").elapsed().unwrap_or_default())
        } else {
            None
        };
        best = match (best, age) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
    best
}

/// Scenario scripts grouped by lane folder: `host/tests/<lane>/*.sh`. Not `host/tests/minipc/` (the desk's runs against
/// the real machine), no script marked `# minipc:` and no helper. A folder that cannot be read is an error: its scripts
/// would be missing from the run without a word.
pub(crate) fn find_scripts(root: &Path, quick: bool) -> Result<Vec<(String, Vec<Script>)>, String> {
    let mut out = Vec::new();
    let mut dirs: Vec<_> = list_dir(&root.join("host/tests"))?.into_iter().filter(|e| e.path().is_dir() && e.file_name() != "minipc").collect();
    dirs.sort_by_key(|e| e.file_name());
    for d in dirs {
        let lane = d.file_name().to_string_lossy().to_lowercase();
        let mut sc: Vec<Script> = list_dir(&d.path())?
            .into_iter()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "sh"))
            .map(|p| Script::new(&lane, &p.file_stem().unwrap().to_string_lossy(), p.clone()))
            .filter(|s| !(quick && s.marks.slow) && !s.marks.minipc && !s.marks.helper)
            .collect();
        sc.sort_by(|a, b| a.path.cmp(&b.path));
        if !sc.is_empty() {
            out.push((lane, sc));
        }
    }
    Ok(out)
}

/// One script with its run's environment; prints its times when it ends (image and guest as its child `xtask`
/// processes recorded them) and records its result.
fn run_script(root: &Path, s: &Script, timeout: Duration, ctx: &ScenarioCtx) -> (bool, String) {
    let name = format!("{}/{}", s.lane, s.name);
    let start = ctx.t0.elapsed();
    let t = Instant::now();
    let srec = ctx.rec.as_ref().map(|r| r.for_scenario(&name));
    let (ok, msg) = script_body(root, s, timeout, srec.as_ref());
    let secs = t.elapsed().as_secs_f64();
    let (image, guest) = srec.as_ref().map_or((None, None), |r| rec::phase_sums(r.path(), &name));
    let some = |v: Option<f64>| v.map_or("none".into(), |v| format!("{v:.0} s"));
    println!("scenario time: {name}: start +{} s, {secs:.0} s, image {}, guest {}", start.as_secs(), some(image), some(guest));
    if let Some(r) = &ctx.rec {
        let m = &s.marks;
        let mut t = TestRec::new(TestId::Scenario { folder: s.lane.clone(), script: s.name.clone() }, if ok { Outcome::Pass } else { Outcome::Fail });
        (t.secs, t.step, t.boot, t.vcpus, t.mem) = (Some(secs), Some(ctx.step.to_string()), Some(name.clone()), m.vcpus, m.mem.clone());
        t.message = (!ok).then(|| scenario_message(root, s, &msg));
        r.test(&t);
    }
    (ok, msg)
}

fn run_dir_of(root: &Path, s: &Script) -> PathBuf {
    xdir(root).join("runs").join(format!("{}-{}", s.lane, s.name))
}

/// A red script's message for its record: the last lines of its log that say RED or FAIL (where scripts name what
/// went wrong), then the run's own verdict.
fn scenario_message(root: &Path, s: &Script, verdict: &str) -> String {
    let log = run_dir_of(root, s).join("output.log");
    let text = report(std::fs::read(&log), || format!("results: the log of {}/{}", s.lane, s.name)).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let red: Vec<&str> = text.lines().map(str::trim_end).filter(|l| l.contains("RED") || l.contains("FAIL")).collect();
    let mut lines: Vec<&str> = red[red.len().saturating_sub(5)..].to_vec();
    lines.push(verdict);
    lines.join("\n")
}

fn script_body(root: &Path, s: &Script, timeout: Duration, srec: Option<&Run>) -> (bool, String) {
    let (code, lo, hi) = match scenario_ports(&s.lane) {
        Ok(p) => p,
        Err(e) => return (false, e),
    };
    let run_dir = run_dir_of(root, s);
    // An earlier run's logs would be read as this run's: its skip lines and ledger names.
    if let Err(e) = clear_dir(&run_dir) {
        return (false, e);
    }
    if let Err(e) = std::fs::create_dir_all(&run_dir) {
        return (false, format!("cannot create {}: {e}", run_dir.display()));
    }
    let log = run_dir.join("output.log");
    let lf = match std::fs::File::create(&log) {
        Ok(f) => f,
        Err(e) => return (false, format!("cannot create log {}: {e}", log.display())),
    };
    let lf2 = lf.try_clone().unwrap();
    // Read through a handle of our own: a script that empties its run dir (`rm -rf "$RUN_DIR"`, pk/20, pk/50, ul/31)
    // unlinks the log, and the skip check below would read nothing (INT-W38). The log is put back afterwards.
    let mut reader = match std::fs::File::open(&log) {
        Ok(f) => f,
        Err(e) => return (false, format!("cannot open log {}: {e}", log.display())),
    };
    let mut cmd = Command::new("bash");
    if let Some(r) = srec {
        r.pass_to(&mut cmd);
    }
    let child = cmd
        .arg(&s.path)
        .current_dir(root)
        .env("BITSOS_ROOT", root)
        .env("BITSOS_LANE", code)
        .env("BITSOS_PORT_LO", lo.to_string())
        .env("BITSOS_PORT_HI", hi.to_string())
        .env("BITSOS_RUN_DIR", &run_dir)
        .env("BITSOS_KTEST_RUN", format!("{}/{}", s.lane, s.name))
        .stdin(Stdio::null())
        .stdout(lf)
        .stderr(lf2)
        .process_group(0)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return (false, format!("cannot start bash: {e}")),
    };
    let start = Instant::now();
    let timeout = script_limit(&s.marks, timeout);
    let mut wait_failed = false;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return script_done(root, s, &run_dir, &log, &mut reader, st),
            Ok(None) => {}
            // As always the loop goes on to the timeout; reported once.
            Err(e) if !wait_failed => {
                wait_failed = true;
                warn(&format!("cannot wait for {}", s.path.display()), &e);
            }
            Err(_) => {}
        }
        if start.elapsed() >= timeout {
            // The script's own process group only (its pid is the group id).
            let group = Command::new("kill").args(["-KILL", "--", &format!("-{}", child.id())]).status();
            match group {
                Ok(st) if !st.success() => warn(&format!("kill of the process group of {}", s.path.display()), &st),
                Ok(_) => {}
                Err(e) => warn("cannot start kill", &e),
            }
            stop_child(&mut child, &format!("bash {}", s.path.display()));
            let serial = newest_serial_age(&run_dir, 3).map_or("no serial log".to_string(), |a| format!("newest serial log last grew {} s ago", a.as_secs()));
            return (false, format!("timeout after {} s, {serial} (log {})", timeout.as_secs(), log.display()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A script that ended: its ledger names, its log (put back if the script took its run dir away) and the verdict. A
/// log that cannot be read is red: the skip check would read nothing.
fn script_done(root: &Path, s: &Script, run_dir: &Path, log: &Path, reader: &mut std::fs::File, st: std::process::ExitStatus) -> (bool, String) {
    crate::ledger::scan_run_dir(root, &format!("{}/{}", s.lane, s.name), run_dir);
    let mut bytes = Vec::new();
    if let Err(e) = std::io::Read::read_to_end(reader, &mut bytes) {
        return (false, format!("{st} but its log cannot be read: {e} (log {})", log.display()));
    }
    if !log.exists() {
        report(std::fs::create_dir_all(run_dir).and_then(|()| std::fs::write(log, &bytes)), || format!("cannot put back {}", log.display()));
    }
    let out = String::from_utf8_lossy(&bytes).into_owned();
    if let Some(l) = crate::ledger::skip_line(&out).filter(|_| st.success()) {
        return (false, format!("{st} but it skipped, a skip is red: '{l}' (log {})", log.display()));
    }
    (st.success(), format!("{} (log {})", st, log.display()))
}

/// Fullrun's jobs after the gate: the scripts the gate did not run (those are green or red already), with the tests
/// of the open or regressed load rows of plan/KNOWN-REDS.md (`reds::open_load_tests`) in the quiet phase.
fn fullrun_plan(root: &Path, quick: bool, in_gate: &BTreeSet<String>) -> Result<jobs::Plan, String> {
    let chains: Vec<_> = find_scripts(root, quick)?
        .into_iter()
        .map(|(lane, sc)| {
            let sc: Vec<Script> = sc.into_iter().filter(|s| !in_gate.contains(&format!("{}/{}", s.lane, s.name))).collect();
            (lane, sc)
        })
        .filter(|(_, sc)| !sc.is_empty())
        .collect();
    let n: usize = chains.iter().map(|(_, s)| s.len()).sum();
    println!("fullrun: {n} scenario script(s) in {} chain(s){}", chains.len(), if quick { " (quick)" } else { "" });
    let alone = crate::reds::open_load_tests(root)?;
    Ok(jobs::Plan { groups: Vec::new(), scripts: chains.into_iter().flat_map(|(_, sc)| sc).collect(), alone, gate: false })
}

pub fn cmd_fullrun(root: &Path, mut a: Args) -> Result<(), String> {
    let quick = a.flag("--quick");
    let timeout = Duration::from_secs(a.num::<u64>("--script-timeout")?.unwrap_or(DEFAULT_SCRIPT_TIMEOUT_S));
    a.positionals()?;
    let mut res = Vec::new();
    let t0 = Instant::now();
    let run = Run::open(root, RunKind::Fullrun);
    let (r, in_gate) = run_test_scripts(root, None, run.clone(), t0);
    step("test", r, &mut res);
    step("deps", deps::run_deps(root), &mut res);
    let plan = fullrun_plan(root, quick, &in_gate)?;
    let ctx = ScenarioCtx { rec: run, step: "fullrun", t0 };
    for (name, (ok, msg)) in jobs::run(root, &plan, timeout, &ctx)?.scripts {
        println!("fullrun: {name}: {} {msg}", if ok { "ok" } else { "FAIL" });
        res.push((format!("scenario {name}"), ok));
    }
    summary(&res)
}

/// `xtask scenario <folder>/<script>`: one scenario script with the environment a run gives it (BITSOS_KTEST_RUN and
/// the rest), the way to repeat one by hand; it runs alone, so it needs no `# vcpus:` and `# mem:` marks. Several of
/// them, or a whole folder (`<folder>`: its scripts a QEMU run starts), run as the gate runs them: through the
/// scheduler, each folder one script after another, and a script without those marks is red there as in the gate.
pub fn cmd_scenario(root: &Path, mut a: Args) -> Result<(), String> {
    const USAGE: &str = "usage: xtask scenario <folder>/<script>|<folder>... [--script-timeout SECS] (one script alone needs no # vcpus:/# mem: marks; several or a folder run through the scheduler, which needs them)";
    let timeout = Duration::from_secs(a.num::<u64>("--script-timeout")?.unwrap_or(DEFAULT_SCRIPT_TIMEOUT_S));
    let pos: Vec<String> = a.positionals()?.iter().map(|p| p.strip_suffix(".sh").unwrap_or(p).to_string()).collect();
    let ctx = ScenarioCtx { rec: Run::join_or_open(root, RunKind::Scenario), step: "scenario", t0: Instant::now() };
    if let [run] = pos.as_slice()
        && run.contains('/')
    {
        let s = script_of(root, run).ok_or_else(|| format!("no script host/tests/{run}.sh"))?;
        if crate::sysroot_need::needs_sysroot(root, &s.path) {
            crate::abi_diff::sysroot(root)?;
        }
        let (ok, msg) = run_script(root, &s, timeout, &ctx);
        println!("scenario {run}: {} {msg}", if ok { "ok" } else { "FAIL" });
        return if ok { Ok(()) } else { Err("red".into()) };
    }
    if pos.is_empty() {
        return Err(USAGE.into());
    }
    // A folder's scripts as fullrun finds them (its chain); a folder named twice adds nothing more.
    let mut folders: std::collections::BTreeMap<String, Vec<Script>> = find_scripts(root, false)?.into_iter().collect();
    let (mut scripts, mut seen): (Vec<Script>, BTreeSet<&str>) = (Vec::new(), BTreeSet::new());
    for p in &pos {
        if p.contains('/') {
            scripts.push(script_of(root, p).ok_or_else(|| format!("no script host/tests/{p}.sh"))?);
        } else if seen.insert(p) {
            scripts.extend(folders.remove(p).ok_or_else(|| format!("no folder host/tests/{p} with a script a QEMU run starts"))?);
        }
    }
    scripts.sort_by(|x, y| (&x.lane, &x.path).cmp(&(&y.lane, &y.path)));
    scripts.dedup_by(|x, y| x.path == y.path);
    let plan = jobs::Plan { groups: Vec::new(), scripts, alone: BTreeSet::new(), gate: false };
    let mut red = 0;
    for (name, (ok, msg)) in jobs::run(root, &plan, timeout, &ctx)?.scripts {
        println!("scenario {name}: {} {msg}", if ok { "ok" } else { "FAIL" });
        red += usize::from(!ok);
    }
    if red == 0 { Ok(()) } else { Err(format!("red: {red} script(s)")) }
}

pub fn parse_rustc_date(v: &str) -> Option<String> {
    let open = v.rfind('(')?;
    v[open..].split_whitespace().nth(1).map(|d| d.trim_end_matches(')').to_string())
}

pub fn cmd_toolchain(root: &Path, a: Args) -> Result<(), String> {
    a.positionals()?;
    let o = Command::new("rustc").arg("-V").current_dir(root).output().map_err(|e| format!("rustc: {e}"))?;
    let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
    println!("{v}");
    match parse_rustc_date(&v) {
        Some(d) if d == crate::EXPECTED_RUSTC_DATE => println!("toolchain: ok (expected {})", crate::EXPECTED_RUSTC_DATE),
        Some(d) => println!("toolchain: WARNING: rustc date {d}, expected {} (the desk bumps EXPECTED_RUSTC_DATE in host/xtask/src/main.rs)", crate::EXPECTED_RUSTC_DATE),
        None => println!("toolchain: WARNING: cannot read the date from '{v}'"),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
