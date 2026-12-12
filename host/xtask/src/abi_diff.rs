//! `cargo xtask abi-diff`: the ABI differential test (AB-3; `spec/rust-ecosystem.md` §4.3 "Linux is the
//! oracle"). Every program under `user/abi-tests` is built once for x86_64-unknown-linux-musl (static), run
//! on this CachyOS host and inside V2 (a QEMU boot with the programs in its initramfs, started through the
//! `run` MCP tool over a QEMU host forward in the lane's port range), and the two transcripts (how it ended,
//! stdout, stderr) are compared. The same binary runs on both sides, so every difference is the kernel's.
//!
//! Programs: `user/abi-tests/c/*.c` (one program each, `abi-<stem>`, built with clang and the musl that ships
//! with Rust's musl target) and the binaries of the Cargo package `user/abi-tests/rust` (built with the
//! stable toolchain of `user/`). How each runs: `user/abi-tests/cases.txt` (argv and stdin per case); a
//! program without a line there runs once with no arguments and empty stdin. Format: see that file.
//!
//! Output: one line per case (`same`, `DIFF` or `KNOWN`), the first differing lines, and both transcripts in
//! `target/xtask/abi-diff/<case>.{linux,v2}.txt`; afterwards V2's `syscall enosys` events (numbers V2 did not
//! implement that the programs called). A case listed in `user/abi-tests/expected/*.known` as
//! `<program> [args]: <owner>: <why>` that differs prints `KNOWN` and does not count (SC-5 CR7b, INT-A2a); a
//! listed case that is the same says so (the line can go). Exit status 0 only when every other case is the same.
//!
//! AB-8: dynamic glibc programs (`user/abi-tests/dyn`, CachyOS's `ls` and `cat`) and their library set, see
//! `abi_dyn.rs`; the libraries never run as cases.
//!
//! WZ (wave 61): both sides are proved to run as uid 1000, and the corpus runs a second time in the normal user's
//! own home (`<case>@user`); see `abi_diff/uid.rs`.

#[path = "abi_dyn.rs"]
mod abi_dyn;
mod json;
mod mcp;
mod tls;
mod uid;

pub use json::{Json, jstr};
use json::jarr;
use mcp::{Mcp, Target};
use uid::Room;

use crate::image::{self, BuildOpts, ImageOpts};
use crate::qemu::{self, QemuOpts};
use crate::util::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const USAGE: &str = "usage: cargo xtask abi-diff [FILTER] [--host-only] [--port P] [--timeout S] [--smp N]
  FILTER       run only cases whose name starts with it
  --host-only  build and run on CachyOS only, print the transcripts (for writing programs)
  --port P     host port for the QEMU forward to V2's MCP port (default: lane range start + 110)
  --timeout S  QEMU lifetime limit in seconds (default 900)
  --smp N      CPUs of the V2 guest (default 2)
  --remote HOST:PORT --token T [--tls DIR|auto]
               no QEMU: diff against a running V2 whose image holds the programs in /bin, over mutual TLS with the
               key store pair.mjs made (default auto: BITSOS_MCP_STORE, else ~/.config/bitsos-mcp)";

const GUEST_MCP_PORT: u16 = 8765;
const TOKEN: &str = "abi-diff-token-7f3a91";
const NAME: &str = "abi-diff";
/// One program's limit on either side.
const RUN_LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Case {
    /// Unique name (program, `#n` when it has several lines).
    pub name: String,
    pub program: String,
    pub argv: Vec<String>,
    pub stdin: Vec<u8>,
}

/// How a run ended plus what it wrote: the thing that is compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transcript {
    pub end: String,
    pub stdout: String,
    pub stderr: String,
}

impl Transcript {
    pub fn text(&self) -> String {
        format!("end: {}\n--- stdout ---\n{}--- stderr ---\n{}", self.end, ensure_nl(&self.stdout), ensure_nl(&self.stderr))
    }
}

fn ensure_nl(s: &str) -> String {
    if s.is_empty() || s.ends_with('\n') { s.to_string() } else { format!("{s}\n") }
}

// ------------------------------------------------------------------------------------------------- cases

/// Splits a line into words: spaces separate, double quotes group, `\"`, `\\`, `\n`, `\t` inside quotes.
pub fn words(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut have = false;
    let mut quoted = false;
    let mut it = line.chars();
    while let Some(ch) = it.next() {
        match ch {
            '"' => {
                quoted = !quoted;
                have = true;
            }
            '\\' if quoted => match it.next() {
                Some('n') => cur.push('\n'),
                Some('t') => cur.push('\t'),
                Some(c @ ('"' | '\\')) => cur.push(c),
                Some(c) => return Err(format!("unknown escape \\{c}")),
                None => return Err("line ends in an escape".into()),
            },
            c if c.is_whitespace() && !quoted => {
                if have {
                    out.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            c => {
                cur.push(c);
                have = true;
            }
        }
    }
    if quoted {
        return Err("unterminated quote".into());
    }
    if have {
        out.push(cur);
    }
    Ok(out)
}

/// `cases.txt`: `<program> [args...] [stdin=<word>]`, `#` comments. Programs without a line get one default
/// case.
pub fn parse_cases(text: &str, programs: &[String]) -> Result<Vec<Case>, String> {
    let mut v: Vec<Case> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut w = words(line).map_err(|e| format!("cases.txt:{}: {e}", i + 1))?;
        let program = w.remove(0);
        if uid::is_guard(&program) {
            return Err(format!("cases.txt:{}: {program} is the uid guard, not a case", i + 1));
        }
        if !programs.contains(&program) {
            if program.starts_with("dyn-") {
                // AB-8: the dynamic programs need the host's gcc; without them their lines are left out.
                continue;
            }
            return Err(format!("cases.txt:{}: no program '{program}' in user/abi-tests", i + 1));
        }
        let mut stdin = Vec::new();
        let mut args = Vec::new();
        for x in w {
            match x.strip_prefix("stdin=") {
                Some(s) => stdin = s.as_bytes().to_vec(),
                None => args.push(x),
            }
        }
        let n = v.iter().filter(|c| c.program == program).count();
        let name = if n == 0 { program.clone() } else { format!("{program}#{}", n + 1) };
        let mut argv = vec![program.clone()];
        argv.extend(args);
        v.push(Case { name, program, argv, stdin });
    }
    for p in programs {
        if !abi_dyn::is_lib(p) && !uid::is_guard(p) && !v.iter().any(|c| &c.program == p) {
            v.push(Case { name: p.clone(), program: p.clone(), argv: vec![p.clone()], stdin: Vec::new() });
        }
    }
    v.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(v)
}

/// The known differences of whole cases: `<program> [args]: <owner>: <why>` lines of
/// `user/abi-tests/expected/*.known` (other lines there are line prefixes the ktests use; they name no case). No
/// folder lists nothing; what cannot be read is reported and lists nothing, so its cases show as DIFF (red).
fn known_cases(root: &Path) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let dir = root.join("user/abi-tests/expected");
    for e in entries_reported(&dir) {
        if e.path().extension().is_none_or(|x| x != "known") {
            continue;
        }
        let text = report(std::fs::read_to_string(e.path()), || format!("cannot read {}", e.path().display()));
        for line in text.unwrap_or_default().lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || !(line.starts_with("abi-") || line.starts_with("dyn-")) {
                continue;
            }
            if let Some((case, why)) = line.split_once(": ") {
                v.push((case.trim().to_string(), why.trim().to_string()));
            }
        }
    }
    v
}

// ------------------------------------------------------------------------------------------------- build

/// UL-1's musl sysroot for `v2-cc`: `$V2_SYSROOT`, else `user/sysroot/out/sysroot`, built with
/// `user/sysroot/build.sh` when it is missing (log in target/xtask/abi-diff/sysroot-build.log).
pub(crate) fn sysroot(root: &Path) -> Result<PathBuf, String> {
    let s = std::env::var_os("V2_SYSROOT").map(PathBuf::from).unwrap_or_else(|| root.join("user/sysroot/out/sysroot"));
    if s.join("usr/lib/libc.a").is_file() {
        return Ok(s);
    }
    let log = xdir(root).join("abi-diff/sysroot-build.log");
    eprintln!("xtask: building UL-1's musl sysroot (user/sysroot/build.sh, log {})", log.display());
    if let Some(d) = log.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let f = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
    let st = Command::new(root.join("user/sysroot/build.sh"))
        .current_dir(root)
        .stdout(f.try_clone().map_err(|e| e.to_string())?)
        .stderr(f)
        .status()
        .map_err(|e| format!("user/sysroot/build.sh: {e}"))?;
    if !st.success() || !s.join("usr/lib/libc.a").is_file() {
        return Err(format!("no musl sysroot at {} (build.sh: {st}; see {}; or set V2_SYSROOT)", s.display(), log.display()));
    }
    Ok(s)
}

/// Builds every program; returns (name, file). (pub: the desk may put them into every image.)
pub fn build_programs(root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let dir = root.join("user/abi-tests");
    let out = xdir(root).join("abi-diff/bin");
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut progs = Vec::new();
    let cdir = dir.join("c");
    // No C folder: only the Rust half (no programs at all is an error below). One that cannot be read would leave
    // its cases out of the diff without a word.
    let mut srcs: Vec<PathBuf> = list_dir_if_there(&cdir)?.unwrap_or_default().into_iter().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "c")).collect();
    srcs.sort();
    if !srcs.is_empty() {
        let sysroot = sysroot(root)?;
        for s in srcs {
            let name = format!("abi-{}", s.file_stem().expect("a listed .c file has a name").to_string_lossy());
            let exe = out.join(&name);
            // By a rename (stamp::compile): another xtask of a parallel scenario may be reading the last build
            // (TS-1: the gate's scenario boots build images side by side; "abi-unixwake: No such file").
            let mut c = Command::new(root.join("user/sysroot/bin/v2-cc"));
            c.env("V2_SYSROOT", &sysroot).args(["-O2", "-Wall", "-Werror", "-std=gnu11"]).arg(format!("-I{}", cdir.display())).arg(&s);
            crate::image::stamp::compile(&mut c, &exe, &format!("building {name}"))?;
            progs.push((name, exe));
        }
    }
    let rdir = dir.join("rust");
    if rdir.join("Cargo.toml").is_file() {
        let tdir = root.join("target/abi-tests");
        // From inside user/ so its stable toolchain file applies; the package is a workspace of its own.
        let mut c = Command::new("cargo");
        c.current_dir(&rdir)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("RUSTUP_TOOLCHAIN")
            .args(["build", "--release", "--target", "x86_64-unknown-linux-musl", "--target-dir"])
            .arg(&tdir);
        run_status(&mut c, "building user/abi-tests/rust")?;
        let rel = tdir.join("x86_64-unknown-linux-musl/release");
        // The package's programs: no src/bin has none; one that cannot be read would build none of them without a word.
        let mut names: Vec<String> = list_dir_if_there(&rdir.join("src/bin"))?.unwrap_or_default().into_iter().filter_map(|e| e.path().file_stem().map(|s| s.to_string_lossy().to_string())).collect();
        names.sort();
        for n in names {
            let p = rel.join(&n);
            if !p.is_file() {
                return Err(format!("{} was not built", p.display()));
            }
            progs.push((n, p));
        }
    }
    if progs.is_empty() {
        return Err(format!("no programs in {}", dir.display()));
    }
    progs.extend(abi_dyn::build(root, &out));
    Ok(progs)
}

// ------------------------------------------------------------------------------------------------- host

fn describe(st: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (st.code(), st.signal()) {
        (Some(c), _) => format!("exit {c}"),
        (None, Some(s)) => format!("signal {s}"),
        _ => "unknown".into(),
    }
}

/// Reads all of a child's pipe on a thread of its own. A transcript cut by a failed read would be compared as if
/// whole: the read's error is the answer.
fn drain(mut r: impl Read + Send + 'static, which: &'static str) -> std::thread::JoinHandle<Result<Vec<u8>, String>> {
    std::thread::spawn(move || {
        let mut v = Vec::new();
        r.read_to_end(&mut v).map(|_| v).map_err(|e| format!("{which}: {e}"))
    })
}

/// What [`drain`] read for case `name`; its error, or a reader that panicked, is an error of the case.
fn drained(h: std::thread::JoinHandle<Result<Vec<u8>, String>>, name: &str) -> Result<Vec<u8>, String> {
    h.join().map_err(|_| "its reader panicked".to_string())?.map_err(|e| format!("{name}: {e}"))
}

fn run_host(exe: &Path, c: &Case, room: &Room) -> Result<Transcript, String> {
    use std::os::unix::process::CommandExt;
    // stdin as V2's `run` gives it: a pipe that already holds every byte and whose writer has closed (written
    // before the start, so the program never sees a half-written pipe; cases keep their input small).
    if c.stdin.len() > 32 * 1024 {
        return Err(format!("{}: stdin above 32 KiB does not fit a pipe written before the start", c.name));
    }
    let (rd, mut wr) = std::io::pipe().map_err(|e| format!("pipe: {e}"))?;
    wr.write_all(&c.stdin).map_err(|e| format!("stdin pipe: {e}"))?;
    drop(wr);
    let mut cmd = Command::new(exe);
    cmd.arg0(&c.argv[0]).args(&c.argv[1..]).env_clear().current_dir(&room.cwd).stdin(rd).stdout(Stdio::piped()).stderr(Stdio::piped());
    for e in &room.env {
        let (k, v) = e.split_once('=').unwrap_or((e, ""));
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", exe.display()))?;
    let so = child.stdout.take().ok_or("no stdout pipe")?;
    let se = child.stderr.take().ok_or("no stderr pipe")?;
    let ro = drain(so, "its stdout");
    let re = drain(se, "its stderr");
    let start = Instant::now();
    let st = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if start.elapsed() > RUN_LIMIT {
            stop_child(&mut child, &c.name);
            return Err(format!("{} did not end within {} s on the host", c.name, RUN_LIMIT.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let out = drained(ro, &c.name)?;
    let err = drained(re, &c.name)?;
    Ok(Transcript { end: describe(st), stdout: String::from_utf8_lossy(&out).into_owned(), stderr: String::from_utf8_lossy(&err).into_owned() })
}

// ------------------------------------------------------------------------------------------------- MCP

/// The `run` tool's answer: "pid N ended: exit 0" / "... signal 6 (SIGABRT), code 134", an optional message
/// line, then "--- stdout (<n> bytes...) ---" and "--- stderr (...) ---" sections.
pub fn parse_run_answer(text: &str) -> Result<Transcript, String> {
    let head = text.lines().next().unwrap_or("");
    let end = head.split_once(" ended: ").map(|(_, r)| r).ok_or_else(|| format!("no end in: {head}"))?;
    let end = end.split(',').next().unwrap_or(end).split(" (").next().unwrap_or(end).trim().to_string();
    let section = |name: &str, from: usize| -> Result<(String, usize), String> {
        let marker = format!("--- {name} (");
        let at = text[from..].find(&marker).map(|p| p + from).ok_or_else(|| format!("no {name} section"))?;
        let rest = &text[at + marker.len()..];
        let n: usize = rest.split(' ').next().and_then(|x| x.parse().ok()).ok_or_else(|| format!("no {name} length"))?;
        let body_at = at + marker.len() + rest.find(") ---\n").ok_or_else(|| format!("bad {name} marker"))? + 6;
        let body = text.get(body_at..).unwrap_or("");
        // The tool adds a newline when the output had none: the byte count says where it really ends.
        let take = n.min(body.len());
        let cut = (0..=take).rev().find(|&k| body.is_char_boundary(k)).unwrap_or(0);
        Ok((body[..cut].to_string(), body_at + cut))
    };
    let (stdout, after) = section("stdout", 0)?;
    let (stderr, _) = section("stderr", after)?;
    Ok(Transcript { end, stdout, stderr })
}

fn run_v2(m: &mut Mcp, c: &Case, room: &Room) -> Result<Transcript, String> {
    let stdin = String::from_utf8_lossy(&c.stdin).into_owned();
    let args = format!(r#"{{"path":{},"argv":{},"env":{},"cwd":{},"stdin":{},"timeout_ms":{}}}"#, jstr(&format!("/bin/{}", c.program)), jarr(&c.argv), jarr(&room.env), jstr(&room.cwd), jstr(&stdin), RUN_LIMIT.as_millis());
    let (err, text) = m.tool("run", &args)?;
    if err {
        return Err(format!("run {}: {text}", c.name));
    }
    parse_run_answer(&text)
}

// ------------------------------------------------------------------------------------------------- diff

/// The first differing line of two texts with two lines of context on each side, or None when equal.
pub fn first_diff(a: &str, b: &str) -> Option<String> {
    if a == b {
        return None;
    }
    let la: Vec<&str> = a.lines().collect();
    let lb: Vec<&str> = b.lines().collect();
    let i = (0..la.len().max(lb.len())).find(|&i| la.get(i) != lb.get(i)).unwrap_or(0);
    let from = i.saturating_sub(2);
    let mut s = String::new();
    for (tag, l) in [("linux", &la), ("v2   ", &lb)] {
        for (k, line) in l.iter().enumerate().skip(from).take(5) {
            s.push_str(&format!("    {tag} {}{:>4}: {line}\n", if k == i { '>' } else { ' ' }, k + 1));
        }
        if l.len() <= i {
            s.push_str(&format!("    {tag} >{:>4}: (no line)\n", i + 1));
        }
    }
    Some(s)
}

// ------------------------------------------------------------------------------------------------- V2 boot

struct Vm {
    root: PathBuf,
    lane: String,
    thread: Option<std::thread::JoinHandle<Result<qemu::RunResult, String>>>,
}

impl Vm {
    /// Stops only the QEMU this run started (its pid file and its `-name`). No pid file, or no such process, is a
    /// QEMU that ended already; anything else that goes wrong is reported (that VM may still run).
    fn stop(&mut self) {
        let pidfile = xdir(&self.root).join(format!("qemu-{NAME}.pid"));
        if let Some(p) = report_absent(std::fs::read_to_string(&pidfile), || format!("abi-diff: stopping the VM: {}", pidfile.display())) {
            let pid = p.trim().to_string();
            let proc = PathBuf::from(format!("/proc/{pid}/cmdline"));
            let cmdline = report_absent(std::fs::read(&proc), || format!("abi-diff: cannot read {}", proc.display())).unwrap_or_default();
            let ours = String::from_utf8_lossy(&cmdline).replace('\0', " ").contains(&format!("-name v2-{}-{NAME} ", self.lane));
            if ours {
                match Command::new("kill").arg(&pid).status() {
                    Ok(st) if !st.success() => warn(&format!("abi-diff: kill {pid}"), &st),
                    Ok(_) => {}
                    Err(e) => warn("abi-diff: cannot start kill", &e),
                }
            }
        }
        if let Some(t) = self.thread.take() {
            match t.join() {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => warn("abi-diff: QEMU", &e),
                Err(_) => warn("abi-diff: QEMU", &"its thread panicked"),
            }
        }
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        self.stop();
    }
}

fn boot(root: &Path, progs: &[(String, PathBuf)], port: u16, timeout: u64, smp: u32) -> Result<(Vm, PathBuf), String> {
    let mut art = image::build(root, BuildOpts::default())?;
    for (n, p) in progs {
        // INT-A1: images carry the abi programs themselves once the sysroot exists (AB-3 CR3); the same file is
        // fine, another program of that name is not.
        match art.programs.iter().find(|(m, _)| m == n) {
            Some((_, q)) if q == p => continue,
            Some(_) => return Err(format!("/bin/{n} exists in the image already; rename the abi test")),
            None => art.programs.push((n.clone(), p.clone())),
        }
    }
    let io = ImageOpts {
        name: NAME.into(),
        generation: 1,
        config_extra: vec![format!("token={TOKEN}"), format!("mcp_port={GUEST_MCP_PORT}"), "loglevel=info".into(), "drm=fake".into(), "data_img_mb=256".into()],
        build: BuildOpts::default(),
        // Wave 65: abi-diff reaches its VM through bitsmcp over TLS with the build tree's test key.
        test_pairing: true,
    };
    image::make_image_from(root, &io, &art)?;
    let log = xdir(root).join("abi-diff/serial.log");
    let mut q = QemuOpts::new(NAME);
    q.net = "virtio".into();
    q.hostfwd = vec![(port, GUEST_MCP_PORT)];
    q.timeout = timeout;
    q.smp = smp;
    q.echo = false;
    q.serial_log = Some(log.clone());
    let r = root.to_path_buf();
    let thread = std::thread::spawn(move || qemu::run(&r, &q));
    Ok((Vm { root: root.to_path_buf(), lane: lane(root), thread: Some(thread) }, log))
}

/// Waits for V2's MCP server (`initialize` answered); stops early when this run's QEMU ended.
fn connect(t: &Target, mut vm: Option<&mut Vm>, wait: Duration) -> Result<Mcp, String> {
    let start = Instant::now();
    let mut last = String::new();
    loop {
        if let Some(vm) = vm.as_deref_mut()
            && vm.thread.as_ref().is_some_and(|t| t.is_finished())
        {
            let r = vm.thread.take().map(|t| t.join());
            return Err(format!("QEMU ended before MCP answered ({:?}); last error: {last}", r.map(|x| x.map(|y| y.map(|z| (z.exit, z.timed_out))))));
        }
        let mut m = Mcp { t: t.clone(), conn: None, id: 0 };
        // Wave 65: after a start bitsmcp answers before the installer handed the kernel the grants; the programs
        // need full access (`run`), so the wait ends once access_status says anything else.
        match m.rpc("initialize", r#"{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"xtask-abi-diff","version":"1"}}"#).and_then(|_| m.tool("access_status", "{}")) {
            Ok((false, s)) if !s.starts_with(mcp_wire::access::NOT_LOADED) => return Ok(m),
            Ok((_, s)) => last = s,
            Err(e) => last = e,
        }
        if start.elapsed() > wait {
            return Err(format!("no MCP answer on {}:{} within {} s: {last}", t.host, t.port, wait.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

// ------------------------------------------------------------------------------------------------- command

/// What `abi-diff` was asked for.
struct AbiOpts {
    host_only: bool,
    /// An already running V2 (the desk's Mini-PC round; its image must hold the programs in /bin).
    remote: Option<Target>,
    port: u16,
    timeout: u64,
    smp: u32,
    filter: String,
}

impl AbiOpts {
    fn parse(root: &Path, a: &mut Args) -> Result<AbiOpts, String> {
        let host_only = a.flag("--host-only");
        let remote = a.value("--remote")?;
        let token = a.value("--token")?;
        let store = a.value("--tls")?;
        let remote = match remote {
            None => None,
            Some(r) => {
                let (h, p) = r.rsplit_once(':').ok_or("--remote wants HOST:PORT")?;
                let port: u16 = p.parse().map_err(|_| format!("--remote {r}: bad port"))?;
                let token = token.ok_or("--remote needs --token (the MCP token of that V2)")?;
                let tls = tls::config(&tls::store_of(store.as_deref().unwrap_or("auto"))?, h)?;
                Some(Target { host: h.to_string(), port, token, tls })
            }
        };
        let lane = lane(root);
        let (lo, hi) = known_lane_range(&lane)?;
        let port = a.num::<u16>("--port")?.unwrap_or(lo + 110);
        if !(lo..=hi).contains(&port) {
            return Err(format!("--port {port} is outside lane {lane}'s range {lo}-{hi}"));
        }
        let timeout = a.num::<u64>("--timeout")?.unwrap_or(900);
        let smp = a.num::<u32>("--smp")?.unwrap_or(2);
        let filter = a.positionals()?.first().cloned().unwrap_or_default();
        Ok(AbiOpts { host_only, remote, port, timeout, smp, filter })
    }
}

pub fn cmd_abi_diff(root: &Path, mut a: Args) -> Result<(), String> {
    if a.flag("--help") || a.flag("-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let o = AbiOpts::parse(root, &mut a)?;
    let progs = build_programs(root)?;
    let names: Vec<String> = progs.iter().map(|(n, _)| n.clone()).collect();
    let file = root.join("user/abi-tests/cases.txt");
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let cases: Vec<Case> = parse_cases(&text, &names)?.into_iter().filter(|c| c.name.starts_with(&o.filter)).collect();
    if cases.is_empty() {
        return Err(format!("no case matches '{}'", o.filter));
    }
    let outdir = xdir(root).join("abi-diff");
    std::fs::create_dir_all(&outdir).map_err(|e| e.to_string())?;
    let home = uid::host(&exe_of(&progs, uid::GUARD)?, &outdir)?;
    let rooms = [Room::plain(), Room::user(&home.to_string_lossy())];
    let host: Vec<Vec<Transcript>> = rooms.iter().map(|r| run_host_cases(&progs, &cases, &outdir, o.host_only, r)).collect::<Result<_, _>>()?;
    if o.host_only {
        println!("abi-diff: {} cases run twice on the host only", cases.len());
        return Ok(());
    }
    let (mut vm, log, mut m) = reach_v2(root, &o, &progs)?;
    if cases.iter().any(|c| c.program.starts_with("dyn-")) {
        abi_dyn::install_libs(&mut m, &progs)?;
    }
    uid::v2(&mut m)?;
    let (mut diffs, mut known_diffs) = compare_cases(root, &mut m, &cases, &host[0], &outdir, &rooms[0])?;
    let (d, k) = compare_cases(root, &mut m, &cases, &host[1], &outdir, &Room::user(uid::V2_HOME))?;
    (diffs, known_diffs) = ([diffs, d].concat(), known_diffs + k);
    print_enosys(&mut m);
    if let Some(vm) = vm.as_mut() {
        vm.stop();
    }
    println!("transcripts: {}{}", outdir.display(), log.map(|l| format!("  serial log: {}", l.display())).unwrap_or_default());
    if diffs.is_empty() {
        println!("abi-diff: green ({} runs the same on CachyOS and V2, {known_diffs} known differences)", 2 * cases.len() - known_diffs);
        Ok(())
    } else {
        Err(format!("abi-diff: {} of {} runs differ: {}", diffs.len(), 2 * cases.len(), diffs.join(", ")))
    }
}

fn exe_of(progs: &[(String, PathBuf)], p: &str) -> Result<PathBuf, String> {
    progs.iter().find(|(n, _)| n == p).map(|(_, f)| f.clone()).ok_or_else(|| format!("no program {p}"))
}

/// Every case on the host in `room`, its transcript written beside the V2 one (and shown with `--host-only`).
fn run_host_cases(progs: &[(String, PathBuf)], cases: &[Case], outdir: &Path, host_only: bool, room: &Room) -> Result<Vec<Transcript>, String> {
    let mut host = Vec::new();
    for c in cases {
        let t = run_host(&exe_of(progs, &c.program)?, c, room)?;
        std::fs::write(outdir.join(format!("{}.linux.txt", room.name(c))), t.text()).map_err(|e| e.to_string())?;
        if host_only {
            println!("=== {} ({})\n{}", room.name(c), c.argv.join(" "), t.text());
        }
        host.push(t);
    }
    Ok(host)
}

/// The V2 to compare with: `--remote`, or this lane's own VM booted with the programs (and its serial log).
fn reach_v2(root: &Path, o: &AbiOpts, progs: &[(String, PathBuf)]) -> Result<(Option<Vm>, Option<PathBuf>, Mcp), String> {
    Ok(match &o.remote {
        Some(t) => {
            println!("abi-diff: V2 at {}:{} (the programs must be in its /bin)", t.host, t.port);
            (None, None, connect(t, None, Duration::from_secs(30))?)
        }
        None => {
            let port = o.port;
            if TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(300)).is_ok() {
                return Err(format!("port {port} already has a listener (a VM left from an earlier run?); stop it by its pid first"));
            }
            let (mut vm, log) = boot(root, progs, port, o.timeout, o.smp)?;
            let tls = tls::config(&crate::test_pairing::store(root), "127.0.0.1")?;
            let t = Target { host: "127.0.0.1".into(), port, token: TOKEN.into(), tls };
            let m = connect(&t, Some(&mut vm), Duration::from_secs(240))?;
            (Some(vm), Some(log), m)
        }
    })
}

/// Each case on V2 against its host transcript: same, KNOWN (listed in `*.known`) or DIFF. The DIFF names and the
/// count of known differences.
fn compare_cases(root: &Path, m: &mut Mcp, cases: &[Case], host: &[Transcript], outdir: &Path, room: &Room) -> Result<(Vec<String>, usize), String> {
    let known = known_cases(root);
    let mut diffs = Vec::new();
    let mut known_diffs = 0;
    for (c, h) in cases.iter().zip(host) {
        let name = room.name(c);
        let v = match run_v2(m, c, room) {
            Ok(v) => v,
            Err(e) => Transcript { end: format!("run failed: {e}"), stdout: String::new(), stderr: String::new() },
        };
        std::fs::write(outdir.join(format!("{name}.v2.txt")), v.text()).map_err(|e| e.to_string())?;
        let listed = known.iter().find(|(k, _)| room.known_key(k, c));
        match (first_diff(&h.text(), &v.text()), listed) {
            (None, None) => println!("same  {name} ({})", h.end),
            (None, Some((k, _))) => println!("same  {name} ({}; listed as known '{k}': the line can go)", h.end),
            (Some(d), Some((_, why))) => {
                println!("KNOWN {name} ({why})\n{d}");
                known_diffs += 1;
            }
            (Some(d), None) => {
                println!("DIFF  {name} (linux: {}, v2: {})\n{d}", h.end, v.end);
                diffs.push(name);
            }
        }
    }
    Ok((diffs, known_diffs))
}

/// What V2 did not implement that the programs called (the to-do list of R6).
fn print_enosys(m: &mut Mcp) {
    if let Some((_, t)) = report(m.tool("log", r#"{"subsystem":"syscall","name":"enosys","max":500}"#), || "abi-diff: the ENOSYS list".into()) {
        let lines: Vec<&str> = t.lines().filter(|l| l.contains("enosys")).collect();
        if lines.is_empty() {
            println!("v2: no syscall answered ENOSYS");
        } else {
            println!("v2: ENOSYS answers (each number once):");
            for l in lines {
                println!("  {l}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_cases() {
        assert_eq!(words(r#"a "b c" "" d\e"#).unwrap(), ["a", "b c", "", r"d\e"]);
        assert_eq!(words(r#"stdin="x\ny""#).unwrap(), ["stdin=x\ny"]);
        assert!(words(r#""open"#).is_err());
        let progs = vec!["abi-a".to_string(), "abi-b".to_string()];
        let c = parse_cases("# c\nabi-a one \"two words\" stdin=\"in\\n\"\nabi-a\n", &progs).unwrap();
        assert_eq!(c.len(), 3);
        assert_eq!(c[0], Case { name: "abi-a".into(), program: "abi-a".into(), argv: vec!["abi-a".into(), "one".into(), "two words".into()], stdin: b"in\n".to_vec() });
        assert_eq!(c[1].name, "abi-a#2");
        assert_eq!(c[2], Case { name: "abi-b".into(), program: "abi-b".into(), argv: vec!["abi-b".into()], stdin: vec![] });
        assert!(parse_cases("abi-x\n", &progs).is_err());
    }

    #[test]
    fn json_round_trip() {
        let j = Json::parse(r#"{"a":[1,-2.5e1,true,false,null],"s":"x\"\\\né😀","o":{}}"#).unwrap();
        assert_eq!(j.get("s").and_then(Json::as_str), Some("x\"\\\né😀"));
        assert_eq!(j.get("a"), Some(&Json::Arr(vec![Json::Num(1.0), Json::Num(-25.0), Json::Bool(true), Json::Bool(false), Json::Null])));
        assert_eq!(Json::parse(&jstr("q\"\u{1}\t")).unwrap(), Json::Str("q\"\u{1}\t".into()));
        for bad in ["", "{", "[1,", r#"{"a" 1}"#, r#""\x""#, "1 2", &"[".repeat(100)] {
            assert!(Json::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn run_answers() {
        let t = parse_run_answer("pid 7 ended: exit 3\n--- stdout (3 bytes) ---\nhi\n--- stderr (0 bytes) ---\n").unwrap();
        assert_eq!(t, Transcript { end: "exit 3".into(), stdout: "hi\n".into(), stderr: String::new() });
        // No newline at the end of the output: the tool adds one, the count removes it again.
        let t = parse_run_answer("pid 8 ended: signal 6 (SIGABRT), code 134\n--- stdout (2 bytes) ---\nab\n--- stderr (4 bytes) ---\nerr!\n").unwrap();
        assert_eq!(t, Transcript { end: "signal 6".into(), stdout: "ab".into(), stderr: "err!".into() });
        let t = parse_run_answer("pid 9 ended: signal 11 (SIGSEGV), code 139\nProgram x (pid 9, thread 3) ended: ERROR: Page fault\n--- stdout (0 bytes) ---\n--- stderr (0 bytes) ---\n").unwrap();
        assert_eq!(t.end, "signal 11");
        assert!(parse_run_answer("Still running (call 3)").is_err());
    }

    #[test]
    fn diffs() {
        assert_eq!(first_diff("a\nb\n", "a\nb\n"), None);
        let d = first_diff("a\nb\nc\n", "a\nX\nc\n").unwrap();
        assert!(d.contains("linux >   2: b") && d.contains("v2    >   2: X"), "{d}");
        let d = first_diff("a\n", "a\nb\n").unwrap();
        assert!(d.contains("(no line)"), "{d}");
    }

    /// Made honest: a program folder that cannot be read is an error, not fewer cases; one that is not there has none.
    #[test]
    fn an_unreadable_program_folder_is_an_error() {
        let root = std::env::temp_dir().join(format!("xt-abi-honest-{}", std::process::id()));
        crate::util::unstick(&root);
        let c = root.join("user/abi-tests/c");
        crate::util::unreadable_dir(&c);
        assert!(build_programs(&root).unwrap_err().contains("user/abi-tests/c"));
        std::fs::set_permissions(&c, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // Readable and empty: the plain "no programs", not the folder's error.
        assert!(build_programs(&root).unwrap_err().starts_with("no programs in"));
        crate::util::unstick(&root);
    }

    /// Made honest: a transcript whose read failed, or whose reader panicked, is an error of the case.
    #[test]
    fn a_cut_transcript_is_an_error() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("pipe broke"))
            }
        }
        assert_eq!(drained(drain(&b"out"[..], "its stdout"), "abi-x"), Ok(b"out".to_vec()));
        assert_eq!(drained(drain(Broken, "its stdout"), "abi-x"), Err("abi-x: its stdout: pipe broke".into()));
        let h = std::thread::spawn(|| -> Result<Vec<u8>, String> { panic!("reader") });
        assert_eq!(drained(h, "abi-x"), Err("its reader panicked".into()));
    }
}
