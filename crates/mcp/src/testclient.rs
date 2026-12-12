//! An in-process MCP client for ktests and host tests (MC's own and other lanes' tools, e.g. proc's `run`). Each
//! request goes the way bitsmcp sends a request of a paired client with full access (MC-10): JSON-RPC by
//! `mcp_wire::rpc` (the argument check, the call's deadline) over the gate's `list` for that client, each tool
//! call as the gate's `call` command into a `Gate` of the test's own (never the armed one) over the real catalog.
//! So a call passes what a bitsmcp call passes: `Gate::call` with the grant, `Gate::run` (`tool_for_run`: a
//! service's tool gets `_meta.access`; `policy::check`; a worker with the call's deadline, "Still running (call
//! n)", `output`/`stop` answered by the machinery; an action after the answer through `Shared::after`; the result
//! cap `RESULT_MAX`) and the result's way back (`encode_result`, `decode_result`).
//!
//! Not here: bitsmcp's HTTP, TLS and the token on the wire (its own tests), the narrow table of a client without
//! a grant (`gate/ktests.rs`, the gate's host tests), the installer's question (`gate/installer_tests.rs`). The
//! grant is the test's own: the test claims its gate's installer role (`with_check`), sets the grant through the
//! `grants` command on the kernel's wall clock (a host test sets one first), and its NVMe tick goes nowhere
//! (`with_nvme_sink`). The machinery's stop and its counters are reached through `Gate::machinery`, the ktests'
//! seam: the armed gate never stops (a Reload or reboot resets the machine).

use crate::gate::Gate;
use crate::kernel::{KernelEnv, SEC};
use crate::shared::{AFTER_THREAD, Config, Env, Shared, SpawnFailed, Urgency};
use crate::{Json, ToolEntry, ToolError};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use ksync::WaitQueue;
use ktest::{TestResult, kassert};
use mcp_wire::access::{self as acc, Grant};
use mcp_wire::gate::{self as wire, Listed, Request};
use mcp_wire::rpc::{self, Host, Info, ToolSet};

const TOKEN: &str = "testclient-token-mc";
/// The test client's key (a TLS certificate's SHA-256 as bitsmcp names it).
const KEY: &str = "7e57c11e7e57c11e7e57c11e7e57c11e7e57c11e7e57c11e7e57c11e7e57c11e";
/// The grant starts this long before now (s), so a test that sets the wall clock back a little (`ab14`'s ktests)
/// does not end it; its length is the longest allowed, which no test outlasts.
const GRANT_BACK_S: i64 = 60;
/// The seat that holds the test gate's installer role (any but 0, the seat of commands without a session).
const SEAT: u64 = 1;

fn is_installer() -> Result<u32, String> {
    Ok(1)
}

/// The machinery's threads, time and waiting, with the actions after an answer counted (`Answer::after`).
struct Counted {
    env: Arc<dyn Env>,
    afters: AtomicU64,
}

impl Env for Counted {
    fn now_ns(&self) -> u64 {
        self.env.now_ns()
    }
    fn sleep_ns(&self, ns: u64) {
        self.env.sleep_ns(ns)
    }
    fn spawn(&self, name: &str, urgency: Urgency, f: Box<dyn FnOnce() + Send + 'static>) -> Result<(), SpawnFailed> {
        if name == AFTER_THREAD {
            self.afters.fetch_add(1, Ordering::AcqRel);
        }
        self.env.spawn(name, urgency, f)
    }
    fn wait(&self, wq: &WaitQueue, cond: &mut dyn FnMut() -> bool, timeout_ns: u64) -> bool {
        self.env.wait(wq, cond, timeout_ns)
    }
}

/// The tools the gate lists for the client (bitsmcp's catalog has its own two tools and the dropped ones besides;
/// a client with full access is offered every kernel tool, so neither is needed here).
struct Listing(Vec<Listed>);

impl ToolSet for Listing {
    type Tool = Listed;
    fn find(&self, name: &str) -> Option<Listed> {
        self.0.iter().find(|t| t.name == name).cloned()
    }
    fn sorted(&self) -> Vec<Listed> {
        let mut v = self.0.clone();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }
}

/// Around a call: nothing (the gate checks the policy and says each call as an event, as for bitsmcp).
struct Quiet;
impl Host for Quiet {}

const INFO: Info<'static> = Info { version: env!("CARGO_PKG_VERSION"), instructions: wire::INSTRUCTIONS };

pub struct Client {
    gate: Arc<Gate>,
    env: Arc<Counted>,
    authed: AtomicBool,
    id: u64,
    peer: String,
}

/// What a tools/call answered: isError, every text item joined, whether the tool asked for an action after its
/// answer (a restart; the gate runs it after the answer had time to reach the client).
pub struct Reply {
    pub error: bool,
    pub text: String,
    pub after: bool,
    pub rpc_error: Option<i64>,
    /// base64 data of every image item (MC-3's `screen`).
    pub images: Vec<String>,
}

fn errno(what: &str) -> impl Fn(vfs::Errno) -> String + '_ {
    move |e| format!("the test gate refused {what}: errno {e}")
}

fn peer() -> String {
    static N: AtomicU64 = AtomicU64::new(1);
    format!("testclient#{}", N.fetch_add(1, Ordering::Relaxed))
}

impl Client {
    /// A client with full access to a gate of its own over `tools` (and the services' registry); `tweak` changes
    /// its CONFIG values (`conns`, `after_grace_ns`).
    pub fn new(env: Arc<dyn Env>, tools: &'static [ToolEntry], services: Option<Arc<crate::svc::Registry>>, tweak: impl FnOnce(&mut Config)) -> Result<Client, String> {
        let mut cfg = Config::new(TOKEN);
        cfg.after_grace_ns = SEC / 5;
        tweak(&mut cfg);
        let env = Arc::new(Counted { env, afters: AtomicU64::new(0) });
        let nowhere = crate::gate::NvmeSink { open: |_, _| {}, close: |_| {} };
        let Some(wall) = time::wall::realtime_ns().map(|ns| (ns / 1_000_000_000) as i64) else {
            return Err(String::from("no wall clock (RTC) in this boot: no grant is taken without one"));
        };
        let gate = Gate::new(cfg, env.clone(), tools, services).with_check(is_installer).with_nvme_sink(nowhere);
        let role = AtomicBool::new(false);
        gate.command_as(SEAT, &role, &mcp_wire::installer::encode_claim()).map_err(errno("the installer's claim"))?;
        let set_at = wall - GRANT_BACK_S;
        let g = Grant { client: String::from(KEY), until: set_at + acc::MAX_S, set_at, nvme: false };
        let taken = gate.command_as(SEAT, &role, &acc::encode_table(&[g])).map_err(errno("the grant"))?;
        if !taken.starts_with("{\"taken\":1,") {
            return Err(format!("the test gate did not take the grant: {taken}"));
        }
        Client::of(Arc::new(gate), env, 0)
    }

    fn of(gate: Arc<Gate>, env: Arc<Counted>, id: u64) -> Result<Client, String> {
        let c = Client { gate, env, authed: AtomicBool::new(false), id, peer: peer() };
        c.gate.command(&c.authed, &wire::encode_auth(&c.peer, TOKEN.as_bytes())).map_err(errno("the token"))?;
        Ok(c)
    }

    fn machinery(&self) -> &Shared {
        self.gate.machinery()
    }

    /// One JSON-RPC request body.
    pub fn request(&mut self, body: &str) -> Answer {
        let listed = self.gate.command(&self.authed, &wire::encode_list_for(KEY)).ok().and_then(|t| wire::decode_list_answer(&t));
        let Some(listed) = listed else {
            return Answer { status: 500, body: String::from("the test gate did not answer list"), after: false };
        };
        let before = self.env.afters.load(Ordering::Acquire);
        let (gate, authed, peer, env) = (&self.gate, &self.authed, &self.peer, &self.env);
        let a = rpc::handle_with(body.as_bytes(), env.now_ns(), &Listing(listed), &Quiet, &INFO, &mut |t, deadline_ns, args| {
            let left_ms = deadline_ns.saturating_sub(env.now_ns()).div_ceil(1_000_000).clamp(1, rpc::MAX_TIMEOUT_MS);
            let r = Request { tool: t.name.clone(), args: args.clone(), timeout_ms: left_ms, peer: peer.clone(), client: String::from(KEY) };
            let line = if t.installer { wire::encode_install(&r) } else { wire::encode_call(&r) };
            match gate.command(authed, &line) {
                Ok(text) => wire::decode_result(&text).unwrap_or_else(|| Ok(Err(ToolError::Failed(String::from("the gate's answer was not understood"))))),
                Err(e) => Ok(Err(ToolError::Failed(format!("the test gate answered errno {e}")))),
            }
        });
        // Counted per machinery: a second client's call at the same moment could count here too.
        let after = self.env.afters.load(Ordering::Acquire) > before;
        Answer { status: a.status, body: a.body, after }
    }

    pub fn call(&mut self, name: &str, args: &str) -> Result<Reply, String> {
        self.id += 1;
        let body = format!(r#"{{"jsonrpc":"2.0","id":{},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#, self.id);
        let a = self.request(&body);
        if a.status != 200 {
            return Err(format!("{name}: status {}", a.status));
        }
        let j = Json::parse(&a.body).map_err(|_| format!("answer is no JSON: {}", a.body))?;
        let rpc_error = j.get("error").and_then(|e| e.get("code")).and_then(Json::as_i64);
        let r = j.get("result");
        let items = r.and_then(|r| r.get("content")).and_then(Json::as_array).unwrap_or(&[]);
        let text = items.iter().filter_map(|i| i.get("text").and_then(Json::as_str)).collect::<Vec<_>>().join("\n");
        let images = items
            .iter()
            .filter(|i| i.get("type").and_then(Json::as_str) == Some("image"))
            .filter_map(|i| i.get("data").and_then(Json::as_str).map(String::from))
            .collect();
        Ok(Reply { error: r.and_then(|r| r.get("isError")).and_then(Json::as_bool) == Some(true), text, after: a.after, rpc_error, images })
    }
    /// The text of a call that must succeed.
    pub fn ok(&mut self, name: &str, args: &str) -> Result<String, String> {
        let r = self.call(name, args)?;
        if r.error || r.rpc_error.is_some() {
            return Err(format!("{name} {args}: error {:?} {}", r.rpc_error, r.text));
        }
        Ok(r.text)
    }
    /// `tools/list`: every tool as listed (name, description, schema, annotations).
    pub fn tools_list(&mut self) -> Result<Vec<Json>, String> {
        let text = self.request(r#"{"jsonrpc":"2.0","id":"list","method":"tools/list"}"#).body;
        let j = Json::parse(&text).map_err(|_| format!("tools/list is no JSON: {text}"))?;
        Ok(j.get("result").and_then(|r| r.get("tools")).and_then(Json::as_array).ok_or_else(|| format!("tools/list: {text}"))?.to_vec())
    }
    /// A second caller of the same gate (its calls run beside this one's; `output`/`stop` see both), as a second
    /// connection of the same desk through bitsmcp.
    pub fn second(&self) -> Result<Client, String> {
        Client::of(self.gate.clone(), self.env.clone(), 1000)
    }
    /// Asks every running call to stop (grace 0) and the idle workers to end. Only tests stop the machinery: a
    /// Reload or reboot ends the calls by resetting the machine.
    pub fn stop(&self) {
        self.machinery().stop();
    }
    /// Waits (bounded) until every worker not inside a tool ended.
    pub fn wait_stopped(&self, timeout_ns: u64) -> bool {
        self.machinery().wait_stopped(timeout_ns)
    }
    /// Worker threads inside a tool now.
    pub fn tools_running(&self) -> usize {
        self.machinery().tools_running()
    }
    /// Worker threads alive.
    pub fn workers(&self) -> usize {
        self.machinery().workers()
    }
    /// Calls kept (running, or finished and not read yet).
    pub fn calls(&self) -> usize {
        self.machinery().calls_kept()
    }
}

/// One answer: the status bitsmcp would put in its HTTP head, the JSON-RPC body (empty for a notification),
/// whether the tool asked for an action after its answer (the gate started one).
pub struct Answer {
    pub status: u16,
    pub body: String,
    pub after: bool,
}

/// The call number in a "Still running: ... (call n)" answer.
pub fn call_number(text: &str) -> Result<u64, String> {
    text.split("(call ").nth(1).and_then(|s| s.split(')').next()).and_then(|s| s.parse().ok()).ok_or_else(|| format!("no call number in {text}"))
}

/// Runs `f` with a client over `tools` in the kernel; stops the machinery (bounded) after, on every way out of
/// `f`.
pub fn with_tools(tools: &'static [ToolEntry], f: impl FnOnce(&mut Client) -> TestResult) -> TestResult {
    with_tools_cfg(tools, None, |_| {}, f)
}

/// MC-6: `with_tools` with a registry of user-space services on `/run/bitsos/ktest-<name>.sock` (its path is
/// `Services::path`); the registry is stopped after the machinery.
pub fn with_services(name: &str, tools: &'static [ToolEntry], tweak: impl FnOnce(&mut Config), f: impl FnOnce(&mut Client, &Services) -> TestResult) -> TestResult {
    let path = format!("/run/bitsos/ktest-{name}.sock");
    let reg = crate::svc::Registry::new(Arc::new(KernelEnv), tools);
    let l = crate::svc::link::bind_kernel(&path).map_err(|e| format!("bind {path}: errno {e}"))?;
    reg.listen(Arc::new(l)).map_err(|_| "no thread for the listener")?;
    let svcs = Services { path, reg: reg.clone() };
    let r = with_tools_cfg(tools, Some(reg.clone()), tweak, |c| f(c, &svcs));
    reg.stop();
    let stopped = reg.wait_stopped(5 * SEC);
    sched::reap();
    r?;
    kassert!(stopped, "registry threads did not end");
    Ok(())
}

/// What `with_services` hands its test.
pub struct Services {
    pub path: String,
    pub reg: Arc<crate::svc::Registry>,
}

fn with_tools_cfg(tools: &'static [ToolEntry], services: Option<Arc<crate::svc::Registry>>, tweak: impl FnOnce(&mut Config), f: impl FnOnce(&mut Client) -> TestResult) -> TestResult {
    let mut c = Client::new(Arc::new(KernelEnv), tools, services, tweak)?;
    let r = f(&mut c);
    c.stop();
    let stopped = c.wait_stopped(5 * SEC);
    sched::reap();
    r?;
    kassert!(stopped, "worker threads did not end");
    Ok(())
}
