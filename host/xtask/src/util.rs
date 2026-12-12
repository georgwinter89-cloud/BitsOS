//! Shared helpers: repo root, lane identity, ports, argument parsing, running commands.
use std::fmt::Display;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

/// The repo root: `host/xtask/../..`, canonical.
pub fn root() -> PathBuf {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    report(p.canonicalize(), || format!("cannot resolve the repo root {}", p.display())).unwrap_or(p)
}

/// `<root>/target/xtask`, where every run artefact lives.
pub fn xdir(root: &Path) -> PathBuf {
    root.join("target").join("xtask")
}

/// Lane identity: env `BITSOS_LANE`, else the first line of `<root>/.lane`, else `desk`.
pub fn lane(root: &Path) -> String {
    if let Some(v) = env_var("BITSOS_LANE") {
        if !v.trim().is_empty() {
            return v.trim().to_lowercase();
        }
    }
    // No .lane file: the desk's checkout.
    let file = root.join(".lane");
    if let Some(s) = report_absent(std::fs::read_to_string(&file), || format!("the lane file {}", file.display())) {
        if let Some(l) = s.lines().next() {
            if !l.trim().is_empty() {
                return l.trim().to_lowercase();
            }
        }
    }
    "desk".to_string()
}

/// Port ranges per lane (V2-LANES.md section 6). Inclusive.
const LANE_PORTS: &[(&str, u16, u16)] = &[
    ("desk", 20000, 20499), ("bt", 20500, 20999), ("cp", 21000, 21499), ("mm", 21500, 21999),
    ("sc", 22000, 22499), ("pc", 22500, 22999), ("rb", 23000, 23499), ("ab", 23500, 23999),
    ("fs", 24000, 24499), ("nw", 24500, 24999), ("mc", 25000, 25499), ("us", 25500, 25999),
    ("in", 26000, 26499), ("dp", 26500, 26999), ("gx", 27000, 27499), ("sn", 27500, 27999),
    ("wl", 28000, 28499), ("ul", 28500, 28999), ("yt", 29000, 29499), ("nv", 19000, 19499),
    ("ks", 19500, 19999), ("cx", 29500, 29999), ("cl", 30000, 30499), ("wy", 30500, 30999),
    ("br", 31000, 31499), ("nd", 31500, 31999), ("gm", 32000, 32499), ("sx", 32500, 32767),
    ("vp", 16500, 16999), ("pm", 17000, 17499), ("ac", 17500, 17999), ("vs", 18000, 18499),
    ("pk", 18500, 18999), ("gr", 15500, 15999), ("dr", 16000, 16499), ("ds", 15000, 15499),
    ("lo", 14500, 14999), ("bl", 14000, 14499), ("ib", 13500, 13999), ("im", 13000, 13499),
    ("ip", 12500, 12999), ("iq", 12000, 12499), ("ig", 11500, 11999), ("pv", 11000, 11499),
    ("so", 10500, 10999), ("sp", 10000, 10499), ("wn", 9500, 9999), ("lw", 9000, 9499),
    ("ko", 8000, 8499),
];

pub fn lane_range(lane: &str) -> Option<(u16, u16)> {
    let l = lane.to_lowercase();
    LANE_PORTS.iter().find(|(n, _, _)| *n == l).map(|&(_, lo, hi)| (lo, hi))
}

/// A scenario folder's lane code (testreg::owner::folder_lane) and port range. A folder with no range is an error: it
/// must not borrow the desk's ports.
pub fn scenario_ports(folder: &str) -> Result<(&str, u16, u16), String> {
    let code = crate::testreg::owner::folder_lane(folder);
    let (lo, hi) = lane_range(code).ok_or_else(|| format!("host/tests/{folder}/ has no lane port range: add its lane to LANE_PORTS in host/xtask/src/util.rs"))?;
    Ok((code, lo, hi))
}

/// `xtask lane-range <lane>`: the lane's ports as `lo-hi`, for the wave scripts and agents.
pub fn cmd_lane_range(a: Args) -> Result<(), String> {
    let pos = a.positionals()?;
    let [lane] = pos.as_slice() else { return Err("usage: cargo xtask lane-range <lane>".into()) };
    println!("{}", lane_range_line(lane)?);
    Ok(())
}

fn lane_range_line(lane: &str) -> Result<String, String> {
    let (lo, hi) = known_lane_range(lane)?;
    Ok(format!("{lo}-{hi}"))
}

/// A lane's port range, or the error that names the lane.
pub fn known_lane_range(lane: &str) -> Result<(u16, u16), String> {
    lane_range(lane).ok_or_else(|| format!("lane '{lane}' has no port range"))
}

/// `git <args>` in `root` with `-z` output: the listed paths. A path that is not UTF-8 is an error, not a lossy name
/// that would then read as a missing file.
pub fn git_z_list(root: &Path, args: &[&str]) -> Result<Vec<String>, String> {
    let o = Command::new("git").current_dir(root).args(args).output().map_err(|e| format!("git {}: cannot start: {e}", args[0]))?;
    if !o.status.success() {
        return Err(format!("git {} failed ({}): {}", args.join(" "), o.status, String::from_utf8_lossy(&o.stderr).trim()));
    }
    let s = String::from_utf8(o.stdout).map_err(|e| format!("git {}: a path that is not UTF-8: {e}", args[0]))?;
    Ok(s.split('\0').filter(|p| !p.is_empty()).map(String::from).collect())
}

/// `git merge-base HEAD main`: where this branch left main (the register's baseline and the build-rule lints compare
/// against it). No main, or no common commit, is an error that says so.
pub fn merge_base_main(root: &Path) -> Result<String, String> {
    let o = Command::new("git").arg("-C").arg(root).args(["merge-base", "HEAD", "main"]).output().map_err(|e| format!("git merge-base HEAD main: {e}"))?;
    if !o.status.success() {
        return Err(format!("no merge base of HEAD and main ({})", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Minimal option parser. `--name value` and `--name=value`; everything after a lone `--` is `extra`.
pub struct Args {
    pub args: Vec<String>,
    pub extra: Vec<String>,
}

impl Args {
    pub fn new(mut a: Vec<String>) -> Args {
        let extra = match a.iter().position(|x| x == "--") {
            Some(i) => {
                let e = a.split_off(i);
                e[1..].to_vec()
            }
            None => Vec::new(),
        };
        Args { args: a, extra }
    }

    pub fn flag(&mut self, name: &str) -> bool {
        match self.args.iter().position(|x| x == name) {
            Some(i) => {
                self.args.remove(i);
                true
            }
            None => false,
        }
    }

    /// All values of a repeatable option.
    pub fn values(&mut self, name: &str) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        let pre = format!("{name}=");
        let mut i = 0;
        while i < self.args.len() {
            if self.args[i] == name {
                if i + 1 >= self.args.len() {
                    return Err(format!("{name} needs a value"));
                }
                out.push(self.args[i + 1].clone());
                self.args.drain(i..i + 2);
            } else if let Some(v) = self.args[i].strip_prefix(&pre) {
                out.push(v.to_string());
                self.args.remove(i);
            } else {
                i += 1;
            }
        }
        Ok(out)
    }

    pub fn value(&mut self, name: &str) -> Result<Option<String>, String> {
        Ok(self.values(name)?.pop())
    }

    pub fn num<T: std::str::FromStr>(&mut self, name: &str) -> Result<Option<T>, String> {
        match self.value(name)? {
            None => Ok(None),
            Some(v) => v.parse().map(Some).map_err(|_| format!("{name}: bad number '{v}'")),
        }
    }

    /// What is left must be positional (no leading dash).
    pub fn positionals(&self) -> Result<Vec<String>, String> {
        if let Some(bad) = self.args.iter().find(|a| a.starts_with('-') && a.len() > 1) {
            return Err(format!("unknown option {bad}"));
        }
        Ok(self.args.clone())
    }
}

/// `cargo` as the one that started us (keeps the pinned toolchain), without any inherited target dir so the
/// artefacts land under `<root>/target` where the rest of xtask looks for them.
pub fn cargo(root: &Path) -> Command {
    let mut c = Command::new(env_var("CARGO").unwrap_or_else(|| "cargo".into()));
    c.current_dir(root).env_remove("CARGO_TARGET_DIR");
    c
}

pub fn run_status(c: &mut Command, what: &str) -> Result<(), String> {
    eprintln!("xtask: {what}");
    let st = c.status().map_err(|e| format!("{what}: cannot start: {e}"))?;
    if st.success() { Ok(()) } else { Err(format!("{what}: failed ({st})")) }
}

/// An error xtask goes on after, the way it always did (build rule 6: reported): one line on stderr. Host tools have
/// no klog and no counter; the line is the report.
pub fn warn(what: &str, e: &dyn Display) {
    let line = format!("xtask: warning: {what}: {e}");
    #[cfg(test)]
    WARNED.with(|w| w.borrow_mut().push(line.clone()));
    WARNINGS.with(|n| n.set(n.get() + 1));
    eprintln!("{line}");
}

thread_local! {
    static WARNINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many warnings this thread has printed, those of its `par_map` workers included: the image cache keeps no
/// initramfs whose build warned, so a hit never hides one.
pub fn warnings_printed() -> usize {
    WARNINGS.with(|n| n.get())
}

/// Threads that `par_map` runs at once.
const THREADS: usize = 4;

/// `f` over `items` on a few threads, the results in the items' order. A worker's warnings count for the thread
/// that asked (`warnings_printed`): a counter of every thread would count other runs' warnings in the same process.
pub fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let n = items.len().div_ceil(THREADS).max(1);
    let (out, warned) = std::thread::scope(|s| {
        let hs: Vec<_> = items.chunks(n).map(|c| s.spawn(|| (c.iter().map(&f).collect::<Vec<R>>(), warnings_printed()))).collect();
        let (mut out, mut warned) = (Vec::with_capacity(items.len()), 0);
        for h in hs {
            let (r, w) = h.join().expect("a par_map thread panicked");
            out.extend(r);
            warned += w;
        }
        (out, warned)
    });
    WARNINGS.with(|n| n.set(n.get() + warned));
    out
}

/// A panic's message (`catch_unwind`'s payload): `panic!`'s text, else that it had none.
pub fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    match (p.downcast_ref::<&str>(), p.downcast_ref::<String>()) {
        (Some(s), _) => s.to_string(),
        (_, Some(s)) => s.clone(),
        _ => "a panic without a message".into(),
    }
}

/// std's SipHash-1-3 with its fixed key: the same bytes give the same number in every run of this binary (the image
/// cache's and the compile stamps' file hash: about 5 GB/s against SHA-256's 0.35).
pub fn h64(data: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut h = std::hash::DefaultHasher::new();
    h.write(data);
    h.finish()
}

/// Writes `data` beside `at` (`<name>.tmp<pid>`) and renames it: a reader sees the old file or the whole new one.
pub fn write_whole(at: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = at.with_file_name(format!("{}.tmp{}", at.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), std::process::id()));
    std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, at)).map_err(|e| format!("{}: {e}", at.display()))
}

/// `Ok` passes through; an error is [`warn`]ed and becomes `None`. `what` is only made when there is an error.
pub fn report<T, E: Display>(r: Result<T, E>, what: impl FnOnce() -> String) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            warn(&what(), &e);
            None
        }
    }
}

/// A file or folder that may really not be there: NotFound is `Ok(None)`, every other error stays one.
pub fn absent<T>(r: io::Result<T>) -> io::Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Something that may really not be there, read where xtask goes on without it: NotFound is a quiet `None`, any other
/// error is reported ([`warn`]) and `None` too.
pub fn report_absent<T>(r: io::Result<T>, what: impl FnOnce() -> String) -> Option<T> {
    report(absent(r), what).flatten()
}

/// The entries of a folder xtask goes on without, as `read_dir(..).flatten()` took them: not there is none; the
/// folder or an entry that cannot be read is reported and left out.
pub fn entries_reported(p: &Path) -> Vec<std::fs::DirEntry> {
    let what = || format!("cannot list {}", p.display());
    let Some(rd) = report_absent(std::fs::read_dir(p), what) else { return Vec::new() };
    rd.filter_map(|e| report(e, what)).collect()
}

/// The text of a file that may not exist (`None`); any other error names the file.
pub fn read_or_absent(p: &Path) -> Result<Option<String>, String> {
    absent(std::fs::read_to_string(p)).map_err(|e| format!("{}: {e}", p.display()))
}

/// Takes away what an earlier run left at `p`, if anything. What stays would count for this run, so that is an error.
pub fn clear_dir(p: &Path) -> Result<(), String> {
    absent(std::fs::remove_dir_all(p)).map(drop).map_err(|e| format!("cannot clear {}: {e}", p.display()))
}

/// Every entry of a folder that must be readable: the folder or an entry that cannot be read is an error with its path.
pub fn list_dir(p: &Path) -> Result<Vec<std::fs::DirEntry>, String> {
    list_dir_if_there(p)?.ok_or_else(|| format!("cannot list {}: not found", p.display()))
}

/// [`list_dir`] of a folder that may not exist (`None`).
pub fn list_dir_if_there(p: &Path) -> Result<Option<Vec<std::fs::DirEntry>>, String> {
    let err = |e: io::Error| format!("cannot list {}: {e}", p.display());
    let Some(rd) = absent(std::fs::read_dir(p)).map_err(err)? else { return Ok(None) };
    rd.map(|e| e.map_err(err)).collect::<Result<_, _>>().map(Some)
}

/// An exclusive lock on the file `p` (made when missing), held until the returned file is dropped: one build at a
/// time among the parallel xtask runs of a worktree.
pub fn lock_file(p: &Path) -> Result<std::fs::File, String> {
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    f.lock().map_err(|e| format!("lock {}: {e}", p.display()))?;
    Ok(f)
}

/// [`clear_dir`] for one file.
pub fn clear_file(p: &Path) -> Result<(), String> {
    absent(std::fs::remove_file(p)).map(drop).map_err(|e| format!("cannot remove {}: {e}", p.display()))
}

/// The variables `cargo run` gives the program it starts (its package's: CARGO_MANIFEST_DIR, CARGO_PKG_*, ...), by
/// name among `names`. CARGO (the cargo that started it) stays: nested builds use the same one (`cargo`).
pub fn cargo_run_vars(names: impl Iterator<Item = String>) -> Vec<String> {
    const RUN: [&str; 6] = ["CARGO_MANIFEST_DIR", "CARGO_MANIFEST_PATH", "CARGO_MANIFEST_LINKS", "CARGO_CRATE_NAME", "CARGO_BIN_NAME", "CARGO_PRIMARY_PACKAGE"];
    names.filter(|n| n.starts_with("CARGO_PKG_") || RUN.contains(&n.as_str())).collect()
}

/// `cargo xtask` is `cargo run`: without this its children (every cargo build, a scenario's script with its own
/// `cargo xtask`, `reds`' trials) inherit xtask's package variables, and a build script that watches one (ring's,
/// through the cc crate: CARGO_MANIFEST_DIR, CARGO_PKG_NAME) sees it change between a `cargo xtask` from a shell and one
/// from a scenario: cargo rebuilds ring, rustls and the xtask binary itself, under the running scenario chain or
/// `reds`. Called first in `main`, before any thread starts.
pub fn forget_cargo_run_vars() {
    for n in cargo_run_vars(std::env::vars_os().filter_map(|(k, _)| k.into_string().ok())) {
        // SAFETY: std::env::remove_var races with other threads that read the environment; main calls this before
        // xtask starts any thread.
        unsafe { std::env::remove_var(n) };
    }
}

/// An environment variable that may not be set. A value that is not UTF-8 is reported and counts as not set, as
/// `std::env::var(..).ok()` always took it.
pub fn env_var(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(v) => Some(v),
        Err(std::env::VarError::NotPresent) => None,
        Err(e) => {
            warn(&format!("environment variable {name}"), &e);
            None
        }
    }
}

/// The part of `s` before the first `sep`, all of it without one: a line without its comment.
pub fn before<'a>(s: &'a str, sep: &str) -> &'a str {
    s.split_once(sep).map_or(s, |(a, _)| a)
}

/// Ends a child xtask started and reaps it; a failure is reported (the child may still run).
pub fn stop_child(c: &mut Child, what: &str) {
    report(c.kill(), || format!("cannot kill {what}"));
    report(c.wait(), || format!("cannot reap {what}"));
}

#[cfg(test)]
thread_local! {
    static WARNED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The warnings this test's thread printed since the last call.
#[cfg(test)]
pub fn take_warnings() -> Vec<String> {
    WARNED.with(|w| std::mem::take(&mut *w.borrow_mut()))
}

/// A test folder `p` whose contents cannot be taken away (as a user, not root): a file in a subfolder of mode 0500.
/// `unstick` gives it back.
#[cfg(test)]
pub fn stuck_dir(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let l = p.join("locked");
    std::fs::create_dir_all(&l).unwrap();
    std::fs::write(l.join("old.log"), "KTEST ok old.test (1 ms)\n").unwrap();
    std::fs::set_permissions(&l, std::fs::Permissions::from_mode(0o500)).unwrap();
    assert!(std::fs::File::create(l.join("probe")).is_err(), "{}: still writable at mode 0500: the host tests do not run as root", l.display());
}

#[cfg(test)]
pub fn unstick(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    for d in [p.join("locked"), p.to_path_buf()] {
        if d.exists() {
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    clear_dir(p).unwrap();
}

/// A test folder that cannot be read (mode 0); `unstick` gives it back.
#[cfg(test)]
pub fn unreadable_dir(p: &Path) {
    std::fs::create_dir_all(p).unwrap();
    unreadable(p);
}

/// Mode 0 on a test file or folder, which then cannot be read (as a user, not root).
#[cfg(test)]
pub fn unreadable(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0)).unwrap();
    let still = if p.is_dir() { std::fs::read_dir(p).is_ok() } else { std::fs::File::open(p).is_ok() };
    assert!(!still, "{}: still readable at mode 0: the host tests do not run as root", p.display());
}

#[cfg(test)]
pub fn have_tool(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
        .unwrap_or(false)
}

/// A host test's tools: a missing one is a failure with its name and package, never a skip.
#[cfg(test)]
#[track_caller]
pub fn need_tools(test: &str, tools: &[(&str, &str)]) {
    for (t, pkg) in tools {
        assert!(have_tool(t), "{test}: {t} is not on PATH (install {pkg})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Args {
        Args::new(v.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn options_and_extra() {
        let mut x = a(&["--name", "t", "--hostfwd=1:2", "--hostfwd", "3:4", "--release", "--", "-s"]);
        assert!(x.flag("--release"));
        assert_eq!(x.value("--name").unwrap().as_deref(), Some("t"));
        assert_eq!(x.values("--hostfwd").unwrap(), vec!["1:2", "3:4"]);
        assert_eq!(x.extra, vec!["-s"]);
        assert!(x.positionals().unwrap().is_empty());
    }

    /// Build rule 6, outcome 3: the value passes, the error is one warning line, and nothing is made on the good path.
    #[test]
    fn a_reported_error_is_one_warning_and_the_run_goes_on() {
        take_warnings();
        assert_eq!(report(Ok::<u8, String>(7), || unreachable!("made only for an error")), Some(7));
        assert_eq!(report(Err::<u8, _>("gone"), || "reading x".into()), None);
        assert_eq!(take_warnings(), ["xtask: warning: reading x: gone"]);
    }

    #[test]
    fn absence_is_not_an_error_and_other_errors_stay() {
        let d = std::env::temp_dir().join(format!("xt-util-{}", std::process::id()));
        unstick(&d);
        assert_eq!(read_or_absent(&d.join("none")), Ok(None));
        assert!(clear_dir(&d.join("none")).is_ok() && clear_file(&d.join("none")).is_ok());
        assert_eq!(list_dir_if_there(&d.join("none")).map(|v| v.is_none()), Ok(true));
        assert!(list_dir(&d.join("none")).is_err(), "a folder that must be there");
        stuck_dir(&d);
        assert!(clear_dir(&d).unwrap_err().starts_with("cannot clear"));
        let shut = d.join("shut");
        unreadable_dir(&shut);
        assert!(list_dir(&shut).unwrap_err().contains("cannot list"));
        assert!(list_dir_if_there(&shut).is_err());
        std::fs::set_permissions(&shut, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        unstick(&d);
        assert_eq!(before("a # b # c", "#"), "a ");
        assert_eq!(before("abc", "//"), "abc");
    }

    /// The variables `cargo run` adds go (ring's build script watches CARGO_MANIFEST_DIR and the CARGO_PKG_ ones: kept,
    /// a nested `cargo xtask` rebuilt xtask), the caller's own cargo settings and the cargo binary's path stay.
    #[test]
    fn only_the_variables_of_cargo_run_go() {
        let names = [
            "CARGO_MANIFEST_DIR", "CARGO_MANIFEST_PATH", "CARGO_PKG_NAME", "CARGO_PKG_VERSION_MAJOR", "CARGO_PKG_VERSION_PRE",
            "CARGO_CRATE_NAME", "CARGO_BIN_NAME", "CARGO", "CARGO_TARGET_DIR", "CARGO_BUILD_JOBS", "CARGO_INCREMENTAL", "CARGO_HOME",
            "RUSTC_WRAPPER", "PATH",
        ];
        let gone = cargo_run_vars(names.iter().map(|s| s.to_string()));
        assert_eq!(gone, names[..7].to_vec());
    }

    /// The parallel map keeps the order of its items, with fewer items than threads too; a worker's warning counts
    /// for the thread that asked.
    #[test]
    fn par_map_keeps_the_order_and_counts_the_workers_warnings() {
        let v: Vec<u32> = (0..103).collect();
        assert_eq!(par_map(&v, |x| x * 2), v.iter().map(|x| x * 2).collect::<Vec<_>>());
        assert_eq!(par_map(&[1u8], |x| *x), [1]);
        assert!(par_map(&[] as &[u8], |x| *x).is_empty());
        let before = warnings_printed();
        par_map(&v, |x| if x % 10 == 0 { warn("a worker", &x) });
        assert_eq!(warnings_printed() - before, 11);
    }

    #[test]
    fn lane_table() {
        assert_eq!(lane_range("desk"), Some((20000, 20499)));
        assert_eq!(lane_range("MM"), Some((21500, 21999)));
        assert_eq!(lane_range("nope"), None);
        // W59 AF: wn and lw shared bl's and ib's ranges; they have their own now, bl and ib keep theirs.
        assert_eq!(lane_range("wn"), Some((9500, 9999)));
        assert_eq!(lane_range("LW"), Some((9000, 9499)));
        assert_eq!(lane_range("bl"), Some((14000, 14499)));
        assert_eq!(lane_range("ib"), Some((13500, 13999)));
        assert_eq!(lane_range("ko"), Some((8000, 8499)));
    }

    /// No two lanes share a port or a name, and no range holds a port refuse.rs never allows.
    #[test]
    fn lane_ports_do_not_overlap() {
        let mut names: Vec<&str> = LANE_PORTS.iter().map(|(n, _, _)| *n).collect();
        assert!(names.iter().all(|n| *n == n.to_lowercase()), "lane names are lower case: {names:?}");
        names.sort();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "a lane name twice in LANE_PORTS");
        let mut r: Vec<(u16, u16, &str)> = LANE_PORTS.iter().map(|&(n, lo, hi)| (lo, hi, n)).collect();
        r.sort();
        for &(lo, hi, n) in &r {
            assert!(1024 <= lo && lo <= hi, "{n}: {lo}-{hi}");
            assert!(u32::from(hi) < crate::refuse::EPHEMERAL.0, "{n}: {lo}-{hi} reaches the ephemeral range");
            let bad = crate::refuse::ALWAYS_REFUSED.iter().find(|&&p| (u32::from(lo)..=u32::from(hi)).contains(&p));
            assert!(bad.is_none(), "{n}: {lo}-{hi} holds the refused port {bad:?}");
        }
        for w in r.windows(2) {
            assert!(w[0].1 < w[1].0, "{} {}-{} overlaps {} {}-{}", w[0].2, w[0].0, w[0].1, w[1].2, w[1].0, w[1].1);
        }
    }

    /// `lane-range` prints a lane's ports as lo-hi and names a lane without a range; a scenario folder maps to its lane.
    #[test]
    fn lane_range_prints_lo_hi_and_names_an_unknown_lane() {
        assert_eq!(lane_range_line("ab").as_deref(), Ok("23500-23999"));
        assert_eq!(lane_range_line("WN").as_deref(), Ok("9500-9999"));
        assert_eq!(lane_range_line("zz"), Err("lane 'zz' has no port range".to_string()));
        assert_eq!(scenario_ports("mcp"), Ok(("mc", 25000, 25499)));
        assert_eq!(scenario_ports("freeze"), Ok(("sc", 22000, 22499)));
        assert!(scenario_ports("zz").unwrap_err().contains("host/tests/zz/ has no lane port range"));
    }
}
