//! Extraction in child processes (DESIGN §5): `ctxd extract-worker` reads one JSON request per line on
//! stdin and answers one JSON line on stdout. The worker limits its own address space (RLIMIT_AS), its CPU
//! time per file (RLIMIT_CPU, moved forward before each file because a worker serves many files), its open
//! files (RLIMIT_NOFILE) and forbids itself to write files (RLIMIT_FSIZE = 0); then it puts itself under a
//! seccomp filter without network, program start or file changes (`filter`, RV-8). The parent bounds the wall
//! time per file and kills a worker that overruns, so a hostile file ends one child, the document gets
//! `failed:<reason>`, and the service goes on.

use super::{Extracted, Limits, extract_bytes};
use rlimit::Resource;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Serialize, Deserialize)]
struct Request {
    path: PathBuf,
    max_text_bytes: usize,
}

#[derive(Serialize, Deserialize)]
struct Response {
    ok: Option<Extracted>,
    err: Option<String>,
}

/// Read and extract one file in this process, panics of the crates underneath turned into errors.
pub fn extract_path(path: &Path, limits: Limits) -> Result<Extracted, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(limits.max_text_bytes as u64 * 4).read_to_end(&mut bytes))
        .map_err(|e| format!("read: {}", e.kind()))?;
    match std::panic::catch_unwind(|| extract_bytes(path, &bytes, limits)) {
        Ok(r) => r,
        Err(_) => Err("extractor_panic".into()),
    }
}

/// The kernel calls through which the worker limits itself (rlimit's in the worker; a test makes them fail).
struct Kernel<'a> {
    set: &'a dyn Fn(Resource, u64, u64) -> std::io::Result<()>,
    get: &'a dyn Fn(Resource) -> std::io::Result<(u64, u64)>,
    /// This process's `stat` file.
    stat: &'a Path,
}

/// CPU seconds this process has used so far (utime + stime from `stat`, USER_HZ = 100).
fn cpu_seconds(stat: &Path) -> Result<u64, String> {
    let s = std::fs::read_to_string(stat).map_err(|e| format!("{}: {e}", stat.display()))?;
    let garbled = || format!("{}: not a stat line", stat.display());
    // The command name (field 2) is in parentheses and may contain spaces: count from after the last ')'.
    let mut f = s.get(s.rfind(')').ok_or_else(garbled)? + 2..).ok_or_else(garbled)?.split(' ');
    let mut field = |n: usize| f.nth(n).and_then(|v| v.parse::<u64>().ok()).ok_or_else(garbled);
    let utime = field(11)?;
    let stime = field(0)?;
    Ok((utime + stime).div_ceil(100))
}

/// Allow `secs` more CPU seconds from now (soft limit: SIGXCPU ends the worker, the parent sees it crash).
fn cpu_budget(k: &Kernel, secs: u64) -> Result<(), String> {
    if secs == 0 {
        return Ok(());
    }
    let used = cpu_seconds(k.stat)?;
    let (_, hard) = (k.get)(Resource::CPU).map_err(|e| format!("CPU: {e}"))?;
    (k.set)(Resource::CPU, (used + secs + 1).min(hard), hard).map_err(|e| format!("CPU: {e}"))
}

/// The limits of the whole worker (`mem_mb` 0: no address-space limit, as `extract_mem_mb = 0` says).
fn limit(k: &Kernel, mem_mb: u64) -> Result<(), String> {
    let set = |r: Resource, name: &str, v: u64| (k.set)(r, v, v).map_err(|e| format!("{name}: {e}"));
    if mem_mb > 0 {
        set(Resource::AS, "AS", mem_mb << 20)?;
    }
    // stdin, stdout, stderr, the file being read and /proc/self/stat: a parser has no use for more.
    set(Resource::NOFILE, "NOFILE", 16)?;
    set(Resource::FSIZE, "FSIZE", 0)
}

/// A worker stuck in a file must not outlive a killed ctxd: once reparented, it ends itself.
fn watch_parent() -> Result<(), String> {
    let ppid = std::os::unix::process::parent_id();
    let watch = move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if std::os::unix::process::parent_id() != ppid {
                std::process::exit(3);
            }
        }
    };
    std::thread::Builder::new().name("ctxd-extract-watch".into()).spawn(watch).map(drop).map_err(|e| format!("parent watch: {e}"))
}

/// Entry of `ctxd extract-worker <mem_mb> <cpu_seconds_per_file>`.
pub fn worker_main(mem_mb: u64, cpu_secs: u64) -> i32 {
    let k = Kernel { set: &rlimit::setrlimit, get: &rlimit::getrlimit, stat: Path::new("/proc/self/stat") };
    // Panics are answered as errors; their default message would only clutter the parent's stderr.
    std::panic::set_hook(Box::new(|_| {}));
    // The filter before the watch thread: the thread starts under it.
    let unbound = limit(&k, mem_mb).and_then(|()| super::filter::install()).and_then(|()| watch_parent()).err();
    answer(&k, unbound, cpu_secs, std::io::stdin().lock(), std::io::stdout().lock())
}

/// One answer per request line. A worker without its limits stays up but extracts nothing: its stderr is
/// closed, so the answers are its only voice, and an exit would read as a crash on that file.
fn answer(k: &Kernel, unbound: Option<String>, cpu_secs: u64, input: impl BufRead, mut out: impl Write) -> i32 {
    for line in input.lines() {
        let Ok(line) = line else { break };
        let limited = match &unbound {
            Some(why) => Err(why.clone()),
            None => cpu_budget(k, cpu_secs),
        };
        let resp = match (limited, serde_json::from_str::<Request>(&line)) {
            (Err(why), _) => Response { ok: None, err: Some(format!("no_limits: {why}")) },
            (Ok(()), Ok(r)) => match extract_path(&r.path, Limits { max_text_bytes: r.max_text_bytes }) {
                Ok(e) => Response { ok: Some(e), err: None },
                Err(e) => Response { ok: None, err: Some(e) },
            },
            (Ok(()), Err(_)) => Response { ok: None, err: Some("bad_request".into()) },
        };
        let s = crate::util::json_line(&resp);
        // The parent went: nothing left to answer.
        if writeln!(out, "{s}").and_then(|_| out.flush()).is_err() {
            break;
        }
    }
    0
}

struct Worker {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<String>,
}

impl Worker {
    fn spawn(exe: &Path, mem_mb: u64, cpu_secs: u64) -> std::io::Result<Worker> {
        // B4: extraction is Background work. On CachyOS that is `nice 10` (no unsafe setpriority call in
        // ctxd); on V2 (CX-5) the worker gets the Background class at spawn.
        let nice = Path::new("/usr/bin/nice");
        let mut cmd = if nice.is_file() {
            let mut c = Command::new(nice);
            c.args(["-n", "10"]).arg(exe);
            c
        } else {
            Command::new(exe)
        };
        let mut child = cmd
            .arg("extract-worker")
            .arg(mem_mb.to_string())
            .arg(cpu_secs.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| std::io::Error::other("no stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| std::io::Error::other("no stdout"))?;
        let (tx, rx) = channel();
        std::thread::Builder::new().name("ctxd-extract-rd".into()).spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(l) = line else { break };
                if tx.send(l).is_err() {
                    break;
                }
            }
        })?;
        Ok(Worker { child, stdin, rx })
    }

    fn kill(mut self) {
        if let Err(e) = self.child.kill() {
            crate::event!("warn", "extract.worker_kill_failed", error = e.to_string());
        }
        if let Err(e) = self.child.wait() {
            crate::event!("warn", "extract.worker_wait_failed", error = e.to_string());
        }
    }
}

pub enum Isolation {
    /// Child processes (the service).
    Process { exe: PathBuf, mem_mb: u64 },
    /// In this process, without limits: only in the test build (`ctxd extract` calls `extract_path` itself).
    #[cfg(any(test, feature = "test-knobs"))]
    InProcess,
    /// No worker with its limits can start (why): every file is answered as a worker without limits answers.
    Unbound(String),
}

pub struct Pool {
    iso: Isolation,
    idle: Mutex<Vec<Worker>>,
    cv: Condvar,
    spawned: Mutex<usize>,
    size: usize,
    timeout: Duration,
    limits: Limits,
}

impl Pool {
    pub fn new(iso: Isolation, size: usize, timeout: Duration, limits: Limits) -> Pool {
        Pool {
            iso,
            idle: Mutex::new(Vec::new()),
            cv: Condvar::new(),
            spawned: Mutex::new(0),
            size: size.max(1),
            timeout,
            limits,
        }
    }

    fn take(&self, exe: &Path, mem_mb: u64) -> Result<Worker, String> {
        let mut idle = self.idle.lock().map_err(|_| "pool_poisoned")?;
        loop {
            if let Some(w) = idle.pop() {
                return Ok(w);
            }
            {
                let mut n = self.spawned.lock().map_err(|_| "pool_poisoned")?;
                if *n < self.size {
                    *n += 1;
                    drop(n);
                    drop(idle);
                    return Worker::spawn(exe, mem_mb, self.timeout.as_secs().max(1)).map_err(|e| {
                        if let Ok(mut n) = self.spawned.lock() {
                            *n -= 1;
                        }
                        format!("worker_spawn: {}", e.kind())
                    });
                }
            }
            idle = self.cv.wait(idle).map_err(|_| "pool_poisoned")?;
        }
    }

    fn give_back(&self, w: Option<Worker>) {
        match w {
            Some(w) => {
                if let Ok(mut idle) = self.idle.lock() {
                    idle.push(w);
                }
            }
            None => {
                if let Ok(mut n) = self.spawned.lock() {
                    *n -= 1;
                }
            }
        }
        self.cv.notify_one();
    }

    pub fn extract(&self, path: &Path) -> Result<Extracted, String> {
        let (exe, mem_mb) = match &self.iso {
            #[cfg(any(test, feature = "test-knobs"))]
            Isolation::InProcess => return extract_path(path, self.limits),
            Isolation::Unbound(why) => return Err(format!("no_limits: {why}")),
            Isolation::Process { exe, mem_mb } => (exe, *mem_mb),
        };
        let mut w = self.take(exe, mem_mb)?;
        let req =
            serde_json::to_string(&Request { path: path.to_path_buf(), max_text_bytes: self.limits.max_text_bytes })
                .map_err(|_| "bad_path")?;
        if writeln!(w.stdin, "{req}").and_then(|_| w.stdin.flush()).is_err() {
            w.kill();
            self.give_back(None);
            return Err("worker_died".into());
        }
        match w.rx.recv_timeout(self.timeout) {
            Ok(line) => {
                let r = serde_json::from_str::<Response>(&line).map_err(|_| "worker_garbled".to_string());
                self.give_back(Some(w));
                match r? {
                    Response { ok: Some(e), .. } => Ok(e),
                    Response { err, .. } => Err(err.unwrap_or_else(|| "unknown".into())),
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                w.kill();
                self.give_back(None);
                crate::event!("warn", "extract.timeout", seconds = self.timeout.as_secs());
                Err("timeout".into())
            }
            Err(RecvTimeoutError::Disconnected) => {
                // The worker died on this file (memory limit, abort in a crate): only this file fails.
                w.kill();
                self.give_back(None);
                Err("worker_crashed".into())
            }
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        if let Ok(mut idle) = self.idle.lock() {
            for w in idle.drain(..) {
                w.kill();
            }
        }
    }
}

#[cfg(test)]
#[path = "pool_tests.rs"]
mod tests;
