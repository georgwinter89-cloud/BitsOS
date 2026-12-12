//! The kernel's MCP call machinery (V2-PLAN §6, spec/net.md §5.1), behind the gate (`/dev/bitsos/mcp`, the way
//! of the user-space MCP service bitsmcp) and the local door (`/run/bitsos/tools.sock`): tool handlers run in
//! worker threads (`worker.rs`, class Normal, `reboot` Interactive: `Urgency`) because a tool may block, every
//! wait is bounded, and `output`/`stop`
//! reach the calls kept here. It knows threads, waiting and time only through `Env`, so the same code runs in the
//! kernel (`kernel::KernelEnv`) and in host tests (`host::StdEnv`). Since wave 65 the kernel has no network
//! listener of its own: bitsmcp is the one remote way (TLS, pairing, the full-access grant MC-10).

use crate::ToolEntry;
use crate::calls::{AfterAnswer, Call};
use crate::worker::Pool;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use ksync::{SpinLock, WaitQueue};

/// Threads, waiting and time for the call machinery.
pub trait Env: Send + Sync {
    fn now_ns(&self) -> u64;
    fn sleep_ns(&self, ns: u64);
    /// Runs `f` in a new thread of class `urgency` (in the kernel: Normal or Interactive).
    fn spawn(&self, name: &str, urgency: Urgency, f: Box<dyn FnOnce() + Send + 'static>) -> Result<(), SpawnFailed>;
    /// Sleeps until `cond()` is true (woken through `wq`) or `timeout_ns` passed; returns `cond()`.
    fn wait(&self, wq: &WaitQueue, cond: &mut dyn FnMut() -> bool, timeout_ns: u64) -> bool;
}

/// The class of a thread of the call machinery. `Normal` for the workers: a tool may wait for a disk or a program
/// without a deadline, which B4 forbids the upper classes. `Urgent` (Interactive) only for the work of the tools
/// in `URGENT_TOOLS`, whose every wait has a deadline (W67-1: bitsmcp runs Interactive, so its reboot gets through
/// under a game; `stop` and `output` run in the caller's own thread anyway).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    Normal,
    Urgent,
}

/// `reboot`: its handler, the stick look behind "next start" (2 s), the journal drain, the write-back (10 s) and
/// the driver stops are all bounded (tools/reboot.rs); the write-back itself stays in a Normal helper.
pub(crate) const URGENT_TOOLS: &[&str] = &["reboot"];

/// The class a call of `tool` and its action after the answer run in.
pub(crate) fn urgency_of(tool: &str) -> Urgency {
    if URGENT_TOOLS.contains(&tool) { Urgency::Urgent } else { Urgency::Normal }
}

/// No thread could be started (no memory for its stack).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnFailed;

/// What CONFIG.TXT says about MCP: bitsmcp's port and its connections, the token the gate checks.
#[derive(Clone)]
pub struct Config {
    /// `mcp_port=`: where bitsmcp listens (the gate names it in `hello` and `/proc/bitsos/mcp`).
    pub port: u16,
    /// `token=`; never logged (R8i). bitsmcp hands each request's token to the gate, which compares it.
    pub token: String,
    /// `mcp_conns=`, at least 3 (Georg's K3b decision): the connections bitsmcp serves at once (one gate session
    /// each); two fewer calls may wait for a user-space service at once (`svc_places`). A bound against hostile
    /// peers, not a table size (R1).
    pub conns: usize,
    /// A confirmed tool's action after its answer (a reboot, a Reload) starts this long after the answer, so the
    /// answer has left the machine first: kernel -> bitsmcp -> TLS -> the client (`chk-restart.mjs`).
    pub after_grace_ns: u64,
}

impl core::fmt::Debug for Config {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // Never the token (R8i), not even in a debug print.
        f.debug_struct("Config").field("port", &self.port).field("token", &"***").field("conns", &self.conns).field("after_grace_ns", &self.after_grace_ns).finish()
    }
}

/// The thread of an action after an answer (`Shared::after`).
pub(crate) const AFTER_THREAD: &str = "mcp-after";
pub const DEFAULT_PORT: u16 = 8765;
pub const DEFAULT_CONNS: usize = 8;
pub const MIN_CONNS: usize = 3;
const MS: u64 = 1_000_000;

impl Config {
    pub fn new(token: &str) -> Self {
        Config { port: DEFAULT_PORT, token: String::from(token), conns: DEFAULT_CONNS, after_grace_ns: 1_000 * MS }
    }

    /// Remote access from CONFIG.TXT (W65-8): only under `mcp=service`, a guarded line only Georg writes; then
    /// `from_config`. Without the line, or with another value (`kernel` and `both` named the kernel's own plain
    /// server, gone in wave 65), nothing listens remotely, and it is said (`mcp remote.off`): never a silent
    /// fallback.
    pub fn remote(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, StartError> {
        match get("mcp").as_deref().map(str::trim) {
            Some("service") => Config::from_config(get),
            None => {
                klog::event!(Warn, "mcp", "remote.off", reason = "no_line"; "no mcp=service in CONFIG.TXT: no remote access this boot (Georg writes the line at the machine)");
                Err(StartError::NoServiceLine)
            }
            Some(v) => {
                klog::event!(Warn, "mcp", "remote.off", reason = "other_value", value = v.chars().take(32).collect::<String>(); "mcp= takes only service since wave 65 (the kernel's own server is gone): no remote access this boot");
                Err(StartError::OtherValue)
            }
        }
    }

    /// From CONFIG.TXT: `token=` (required, 8 to 127 characters from '!' to '~'), `mcp_port=` (default 8765),
    /// `mcp_conns=` (default 8, at least 3).
    pub fn from_config(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, StartError> {
        let token = get("token").ok_or(StartError::NoToken)?;
        if !token_ok(&token) {
            return Err(StartError::BadToken);
        }
        let mut c = Config::new(&token);
        if let Some(p) = get("mcp_port") {
            c.port = p.trim().parse::<u16>().ok().filter(|&p| p != 0).ok_or(StartError::BadPort)?;
        }
        if let Some(n) = get("mcp_conns") {
            match n.trim().parse::<usize>() {
                Ok(n) => c.conns = n,
                // B6: a setting that is not applied is said so.
                Err(_) => klog::event!(Warn, "mcp", "config.bad_value", key = "mcp_conns", value = n.chars().take(32).collect::<String>(), used = c.conns; "not a number; the default is used"),
            }
        }
        if c.conns < MIN_CONNS {
            klog::event!(Info, "mcp", "config.raised", key = "mcp_conns", asked = c.conns, used = MIN_CONNS; "at least 3 connections are served");
            c.conns = MIN_CONNS;
        }
        Ok(c)
    }
}

/// Why the gate for bitsmcp is not armed this boot (`kernel::start_kernel`): nothing listens remotely then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartError {
    /// CONFIG.TXT has no `mcp=service` line (W65-8: Georg's guarded line is the only way to switch it on).
    NoServiceLine,
    /// `mcp=` says something else than `service` (`kernel` and `both` named the kernel's own server, gone in wave
    /// 65): said on the screen and in the log, nothing remote starts.
    OtherValue,
    /// No `token=` in CONFIG.TXT.
    NoToken,
    /// The token must be 8 to 127 characters from '!' to '~' (V1).
    BadToken,
    BadPort,
}

pub fn token_ok(t: &str) -> bool {
    (8..=127).contains(&t.len()) && t.bytes().all(|b| (b'!'..=b'~').contains(&b))
}

pub(crate) struct Shared {
    pub cfg: Config,
    pub env: Arc<dyn Env>,
    pub tools: &'static [ToolEntry],
    pub stop: AtomicBool,
    pub pool: Pool,
    /// Calls in a worker, and finished ones whose caller got "Still running" (until read).
    pub calls: SpinLock<Vec<Arc<Call>>>,
    pub next_call: AtomicU64,
    /// MC-6: the tools user-space services registered (None: built-in tools only).
    pub services: Option<Arc<crate::svc::Registry>>,
    /// MC-6: callers waiting for a service's answer now (at most `svc_places`).
    pub svc_waiting: AtomicUsize,
}

impl Shared {
    pub(crate) fn new(mut cfg: Config, env: Arc<dyn Env>, tools: &'static [ToolEntry], services: Option<Arc<crate::svc::Registry>>) -> Arc<Shared> {
        cfg.conns = cfg.conns.max(MIN_CONNS);
        Arc::new(Shared { cfg, env, tools, stop: AtomicBool::new(false), pool: Pool::new(), calls: SpinLock::named("mcp.calls", Vec::new()), next_call: AtomicU64::new(1), services, svc_waiting: AtomicUsize::new(0) })
    }
    pub fn now(&self) -> u64 {
        self.env.now_ns()
    }
    pub fn catalog(&self) -> crate::catalog::Catalog<'_> {
        crate::catalog::Catalog { statics: self.tools, services: self.services.as_deref() }
    }
    /// How many callers may wait on user-space services at once: two fewer than bitsmcp's connections. A waiting
    /// call holds its bitsmcp connection busy (a busy one never gives way), so these two always stay for the
    /// kernel's own tools (`stop`, `reboot`, `version`) whatever services do. `new` keeps `conns` at least
    /// `MIN_CONNS` (3), so one service call may always wait.
    pub fn svc_places(&self) -> usize {
        self.cfg.conns - 2
    }
    /// Takes one of the `svc_places` places for callers waiting on a service; false when all are taken.
    pub fn enter_service(&self) -> bool {
        let places = self.svc_places();
        self.svc_waiting.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < places).then_some(n + 1)).is_ok()
    }
    pub fn leave_service(&self) {
        self.svc_waiting.fetch_sub(1, Ordering::AcqRel);
    }

    /// Asks every running call to stop and idle workers to end (within 0.1 s); a worker inside a tool ends when
    /// the tool returns.
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        // A program a call runs is killed at once (no SIGINT grace). Only tests stop a machinery (their own gate's,
        // `testclient`); a Reload or reboot ends the calls by resetting the machine.
        for c in self.calls.lock().iter() {
            c.ask_stop_with(0);
        }
        self.pool.wake_all();
    }
    /// Waits (bounded) until every worker not inside a tool ended; false if some still run after `timeout_ns`.
    pub(crate) fn wait_stopped(&self, timeout_ns: u64) -> bool {
        let end = self.now().saturating_add(timeout_ns);
        while self.pool.waiting_workers() > 0 {
            if self.now() >= end {
                return false;
            }
            self.env.sleep_ns(10 * MS);
        }
        true
    }
    /// Worker threads inside a tool right now (including tools whose caller already got "Still running").
    pub(crate) fn tools_running(&self) -> usize {
        self.pool.in_tool()
    }
    /// Worker threads alive (inside a tool or waiting for one).
    pub(crate) fn workers(&self) -> usize {
        self.pool.alive()
    }
    /// Calls kept: running ones and finished ones whose result was not read yet.
    pub(crate) fn calls_kept(&self) -> usize {
        self.calls.lock().len()
    }

    /// A confirmed tool's action after its answer (reload, reboot): in its own thread once the answer had
    /// `cfg.after_grace_ns` to reach the client. A lost answer does not cancel it: the client asked, the request
    /// was valid. Without a thread the action is dropped rather than taken without the answer ever being sent.
    pub fn after(&self, f: AfterAnswer, tool: &str, peer: &str) {
        let grace = self.cfg.after_grace_ns;
        klog::event!(Info, "mcp", "svc.after_answer", tool = tool, peer = peer, grace_ms = grace / MS);
        let env = self.env.clone();
        let slot = Arc::new(SpinLock::named("mcp.after", Some(f)));
        let theirs = slot.clone();
        let run = Box::new(move || {
            env.sleep_ns(grace);
            let f = theirs.lock().take();
            if let Some(f) = f {
                f();
            }
        });
        if self.env.spawn(AFTER_THREAD, urgency_of(tool), run).is_err() {
            klog::event!(Warn, "mcp", "svc.after_no_thread", tool = tool; "no thread for the action after the answer; not done");
            drop(slot.lock().take());
        }
    }
}
