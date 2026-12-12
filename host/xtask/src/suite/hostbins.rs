//! A `cargo test` step taken apart so its binaries can run side by side (cargo-nextest is not on the host and nothing
//! is downloaded): the build (`cargo test --no-run --message-format=json-render-diagnostics`, the step's own command
//! and target selection), then a record pass (`cargo test --tests --no-fail-fast` with a runner that notes what cargo
//! would start and starts nothing: each binary's `Running` line, folder, arguments and environment exactly as cargo
//! gives them), then each binary's `--list`. The two passes must name the same binaries, or the step is red.
use super::host_steps::HostStep;
use crate::abi_diff::Json;
use crate::util::*;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// One test binary as cargo would start it.
#[derive(Clone, Debug, PartialEq)]
pub struct Bin {
    /// Cargo's `Running` line for it, as cargo printed it.
    pub header: String,
    pub exe: PathBuf,
    pub cwd: PathBuf,
    /// What cargo passed after the binary (nothing: the record pass passes no libtest arguments).
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    /// `<crate>::<target source>`, the first two parts of its tests' identities.
    pub key: String,
}

impl Bin {
    /// The binary with cargo's folder and environment, and `args` for libtest.
    pub fn command(&self, args: &[String]) -> Command {
        let mut c = Command::new(&self.exe);
        c.current_dir(&self.cwd).env_clear().envs(self.env.iter().map(|(k, v)| (k, v))).args(&self.args).args(args);
        c
    }

    /// How many tests libtest may run at once in it: `RUST_TEST_THREADS` of its environment, else the host's
    /// threads (libtest's own default).
    pub fn threads(&self) -> usize {
        let set = self.env.iter().find(|(k, _)| k == "RUST_TEST_THREADS").and_then(|(_, v)| v.to_str()?.parse().ok());
        set.unwrap_or_else(host_threads)
    }
}

pub fn host_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// What the build pass says: the test binaries (absolute paths), how many of the step's libraries have doc tests,
/// and the packages whose library turns them off (`doctest = false`: `cargo test` leaves their doc tests out, an
/// explicit `cargo test --doc` would not).
#[derive(Debug, Default, PartialEq)]
pub struct Built {
    pub exes: Vec<PathBuf>,
    pub doc_libs: usize,
    pub doc_off: Vec<String>,
}

/// Reads cargo's JSON messages: a `compiler-artifact` built as a test with an executable is a test binary; a test
/// build of a library whose target has doc tests is one `Doc-tests` block of `cargo test --doc`. Every other line
/// (build scripts, plain builds of dependencies and examples, `build-finished`) is no test binary.
pub fn parse_artifacts(json: &str) -> Result<Built, String> {
    let mut b = Built::default();
    for l in json.lines().filter(|l| l.starts_with('{')) {
        let j = Json::parse(l).map_err(|e| format!("a line of cargo's JSON does not read ({e}): {l}"))?;
        if j.get("reason").and_then(Json::as_str) != Some("compiler-artifact") {
            continue;
        }
        if !matches!(j.get("profile").and_then(|p| p.get("test")), Some(Json::Bool(true))) {
            continue;
        }
        let Some(exe) = j.get("executable").and_then(Json::as_str) else { continue };
        b.exes.push(PathBuf::from(exe));
        let t = j.get("target");
        let lib = match t.and_then(|t| t.get("kind")) {
            Some(Json::Arr(k)) => k.iter().filter_map(Json::as_str).any(|k| matches!(k, "lib" | "rlib" | "dylib" | "proc-macro")),
            _ => false,
        };
        match (lib, t.and_then(|t| t.get("doctest"))) {
            (true, Some(Json::Bool(true))) => b.doc_libs += 1,
            (true, _) => b.doc_off.push(package_name(j.get("package_id").and_then(Json::as_str).unwrap_or(""))?),
            _ => {}
        }
    }
    Ok(b)
}

/// A package's name from cargo's id: `path+file:///r/boot/bitsboot#0.1.0` (the folder's name) or
/// `path+file:///r/user/x#name@0.1.0`.
pub fn package_name(id: &str) -> Result<String, String> {
    let (url, frag) = id.rsplit_once('#').ok_or_else(|| format!("a package id without '#': {id:?}"))?;
    let name = match frag.split_once('@') {
        Some((n, _)) => n,
        None => url.rsplit('/').next().unwrap_or(""),
    };
    if name.is_empty() { Err(format!("a package id without a name: {id:?}")) } else { Ok(name.to_string()) }
}

/// `cargo test --doc` from the step's command: what `cargo test` ran of doc tests, so without the packages in
/// `off` (excluded from a `--workspace` command, their `-p` taken out of a package list), and libtest's `args`.
pub fn doc_command(step: &Command, off: &[String], args: &[String]) -> Command {
    let mut c = Command::new(step.get_program());
    if let Some(d) = step.get_current_dir() {
        c.current_dir(d);
    }
    for (k, v) in step.get_envs() {
        match v {
            Some(v) => c.env(k, v),
            None => c.env_remove(k),
        };
    }
    let old: Vec<&OsStr> = step.get_args().collect();
    let mut i = 0;
    while i < old.len() {
        if old[i] == "-p" && old.get(i + 1).is_some_and(|p| off.iter().any(|o| p == &OsStr::new(o))) {
            i += 2;
            continue;
        }
        c.arg(old[i]);
        i += 1;
    }
    if old.contains(&OsStr::new("--workspace")) {
        for o in off {
            c.args(["--exclude", o]);
        }
    }
    c.arg("--doc");
    if !args.is_empty() {
        c.arg("--").args(args);
    }
    c
}

/// The build pass: the step's command with `--no-run`; cargo's messages to the person stay on stderr (the log).
pub fn build(root: &Path, hs: &HostStep) -> Result<Built, String> {
    let mut c = (hs.mk)(root);
    c.args(["--no-run", "--message-format=json-render-diagnostics"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    eprintln!("xtask: {}: building its tests", hs.what);
    let out = c.output().map_err(|e| format!("{}: cannot start the build: {e}", hs.what))?;
    if !out.status.success() {
        return Err(format!("{}: the build failed ({})", hs.what, out.status));
    }
    parse_artifacts(&String::from_utf8_lossy(&out.stdout)).map_err(|e| format!("{}: {e}", hs.what))
}

/// The runners the record pass sets (host and musl targets; the steps build no others). They are no part of what
/// cargo gives a test, so they leave the recorded environment again.
const RUNNERS: [&str; 2] = ["CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER", "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUNNER"];

/// The runner: the environment the shell was started with (/proc keeps it as cargo gave it, before the shell's own
/// PWD and SHLVL), its folder and its arguments, one pair of files per binary; the arguments are written last.
const RECORDER: &str = "# The record pass's runner (host/xtask/src/suite/hostbins.rs): notes what cargo starts, starts nothing.
d=$1; shift
f=\"$d/$(date +%s%N)-$$\"
cat /proc/$$/environ > \"$f.env\"
printf '%s\\0' \"$(readlink /proc/$$/cwd)\" \"$@\" > \"$f.args\"
";

/// The folder of a step's recorded starts.
fn starts_dir(root: &Path, hs: &HostStep) -> PathBuf {
    xdir(root).join("hostbins").join(hs.name.replace(|c: char| !c.is_ascii_alphanumeric(), "-"))
}

/// The record pass: every test binary as cargo starts it. Its files go once read: they hold the whole environment of
/// whoever runs the gate, a token in it too.
pub fn record(root: &Path, hs: &HostStep) -> Result<Vec<Bin>, String> {
    let dir = starts_dir(root, hs);
    clear_dir(&dir)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let r = record_into(root, hs, &dir);
    match (r, clear_dir(&dir).map_err(|e| format!("{}: {e}", hs.what))) {
        (Ok(b), Ok(())) => Ok(b),
        (Err(e), Ok(())) | (Ok(_), Err(e)) => Err(e),
        (Err(e), Err(g)) => Err(format!("{e}; {g}")),
    }
}

fn record_into(root: &Path, hs: &HostStep, dir: &Path) -> Result<Vec<Bin>, String> {
    let script = xdir(root).join("hostbins/record.sh");
    std::fs::write(&script, RECORDER).map_err(|e| format!("{}: {e}", script.display()))?;
    let runner = format!("sh {} {}", script.display(), dir.display());
    if runner.split_whitespace().count() != 3 {
        return Err(format!("{}: the record pass needs a folder without spaces (cargo splits its runner at them): {runner}", hs.what));
    }
    let mut c = (hs.mk)(root);
    c.args(["--tests", "--no-fail-fast"]).stdin(Stdio::null());
    for r in RUNNERS {
        // The record leaves these out of what the binaries get: one set from outside would be lost without a word.
        if std::env::var_os(r).is_some() {
            return Err(format!("{}: {r} is set; the record pass sets its own runner and the tests would not get that one", hs.what));
        }
        c.env(r, &runner);
    }
    let cwd = c.get_current_dir().map(Path::to_path_buf).unwrap_or_else(|| root.to_path_buf());
    let out = c.output().map_err(|e| format!("{}: cannot start the record pass: {e}", hs.what))?;
    let err = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        eprint!("{err}");
        return Err(format!("{}: the record pass failed ({})", hs.what, out.status));
    }
    let headers: Vec<&str> = err.lines().filter(|l| crate::stable::running_binary(l).is_some()).collect();
    let mut bins = Vec::new();
    for e in list_dir(dir)? {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "args") {
            let args = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let env = std::fs::read(p.with_extension("env")).map_err(|e| format!("{}: {e}", p.with_extension("env").display()))?;
            bins.push(bin_of(&args, &env, &headers, &cwd, hs.one_crate).map_err(|e| format!("{}: {e}", hs.what))?);
        }
    }
    if bins.len() != headers.len() {
        return Err(format!("{}: cargo printed {} `Running` lines and started {} binaries", hs.what, headers.len(), bins.len()));
    }
    bins.sort_by(|a, b| a.key.cmp(&b.key).then(a.exe.cmp(&b.exe)));
    Ok(bins)
}

fn split0(b: &[u8]) -> Vec<OsString> {
    b.split(|&c| c == 0).filter(|f| !f.is_empty()).map(|f| OsString::from_vec(f.to_vec())).collect()
}

/// One recorded start: its files' contents, matched to its `Running` line by the path in the line's brackets (cargo
/// prints it from its own folder `cwd`).
pub fn bin_of(args: &[u8], env: &[u8], headers: &[&str], cwd: &Path, one_crate: Option<&str>) -> Result<Bin, String> {
    let mut a = split0(args).into_iter();
    let (Some(dir), Some(exe)) = (a.next(), a.next()) else { return Err("a recorded start without folder and binary".into()) };
    let exe = PathBuf::from(exe);
    let header = headers
        .iter()
        .find(|h| h.trim_end().rsplit_once(" (").and_then(|(_, p)| p.strip_suffix(')')).is_some_and(|p| cwd.join(p) == exe))
        .ok_or_else(|| format!("{}: cargo started it without a `Running` line", exe.display()))?;
    let (krate, _, target) = crate::stable::running_binary(header).expect("a header is a Running line");
    let krate = krate.or(one_crate.map(String::from)).ok_or_else(|| format!("{header}: the path names no crate"))?;
    let env = split0(env)
        .into_iter()
        .filter_map(|kv| {
            let b = kv.as_bytes();
            let at = b.iter().position(|&c| c == b'=')?;
            Some((OsStr::from_bytes(&b[..at]).to_os_string(), OsStr::from_bytes(&b[at + 1..]).to_os_string()))
        })
        .filter(|(k, _)| !RUNNERS.iter().any(|r| k == r))
        .collect();
    Ok(Bin { header: header.to_string(), exe, cwd: PathBuf::from(dir), args: a.collect(), env, key: format!("{krate}::{target}") })
}

/// A binary's `--list` (with the libtest filters the run gets): the listing as cargo's `-- --list` prints it (the
/// `Running` line first, for `stable::host_skips`) and how many tests and benchmarks it names.
pub fn list(b: &Bin, filters: &[String]) -> Result<(String, usize), String> {
    let mut c = b.command(filters);
    c.arg("--list").stdin(Stdio::null());
    let out = c.output().map_err(|e| format!("{}: cannot list: {e}", b.key))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        return Err(format!("{}: its --list failed ({}): {}", b.key, out.status, String::from_utf8_lossy(&out.stderr).trim()));
    }
    let n = listed_count(&text).ok_or_else(|| format!("{}: its --list ends without \"N tests, M benchmarks\"", b.key))?;
    Ok((format!("{}\n{text}", b.header), n))
}

/// libtest's last listing line, `5 tests, 0 benchmarks`: tests and benchmarks together.
pub fn listed_count(text: &str) -> Option<usize> {
    let last = text.lines().rev().find(|l| !l.trim().is_empty())?;
    let (t, b) = last.trim().split_once(", ")?;
    let num = |s: &str, word: &str| s.strip_suffix(word).or_else(|| s.strip_suffix(word.trim_end_matches('s')))?.trim().parse::<usize>().ok();
    Some(num(t, " tests")? + num(b, " benchmarks")?)
}

#[cfg(test)]
#[path = "hostbins_tests.rs"]
mod tests;
