//! Shared pieces of the host tests: the kernel's call machinery with its real catalog (`mcp::testclient`, the
//! way a gate call runs a tool), callers that send a request and take its answer later, and test tools. Since
//! wave 65 there is no kernel listener: the HTTP side is bitsmcp's (its own tests) and mcp-wire's.
#![allow(dead_code, reason = "every test binary includes this module and uses only a part of it")]

use mcp::host::StdEnv;
use mcp::testclient::Client;
use mcp::{Json, ToolContext, ToolOutput, ToolResult};
use std::sync::{Arc, Mutex, Once};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const PING: &str = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

pub fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        klog::heap_ready();
        klog::set_serial(false);
    });
}

/// A call machinery of the test's own over every registered tool (and `services`, MC-6).
pub struct Srv(Client);

impl Srv {
    /// The same machinery, for another thread.
    pub fn share(&self) -> Srv {
        Srv(self.0.second().expect("a second caller of the test gate"))
    }
    pub fn tools_running(&self) -> usize {
        self.0.tools_running()
    }
    pub fn workers(&self) -> usize {
        self.0.workers()
    }
    pub fn calls(&self) -> usize {
        self.0.calls()
    }
    pub fn stop(&self) {
        self.0.stop()
    }
    pub fn wait_stopped(&self, ns: u64) -> bool {
        self.0.wait_stopped(ns)
    }
}

pub fn serve(tweak: impl FnOnce(&mut mcp::Config)) -> Srv {
    serve_with(None, tweak)
}

pub fn serve_with(services: Option<Arc<mcp::Registry>>, tweak: impl FnOnce(&mut mcp::Config)) -> Srv {
    init();
    // The test gate's grant is judged by the kernel's wall clock, which a host test has to set (once: a clock
    // set again under a live grant would be a jump).
    static WALL: Once = Once::new();
    WALL.call_once(|| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("the host's clock is after 1970");
        time::wall::set_realtime(u64::try_from(now.as_nanos()).expect("the host's clock fits 64 bits of ns"));
    });
    Srv(Client::new(Arc::new(StdEnv), mcp::TOOLS.entries(), services, tweak).expect("a client of the test gate"))
}

pub fn stop(s: Srv) {
    s.stop();
    assert!(s.wait_stopped(5_000_000_000), "worker threads did not end");
}

#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub body: String,
    /// The tool asked for an action after its answer.
    pub after: bool,
    pub at: Instant,
}

impl Answer {
    pub fn json(&self) -> Json {
        Json::parse(&self.body).unwrap_or_else(|_| panic!("no JSON: {}", self.body))
    }
}

/// A caller of the machinery: `write` hands it a request (run in a thread of its own, as a client's request
/// runs in bitsmcp's connection thread), `answer` takes the answers in order.
pub struct Caller {
    c: Arc<Mutex<Client>>,
    sent: Vec<JoinHandle<Answer>>,
}

impl Caller {
    pub fn new(s: &Srv) -> Caller {
        Caller { c: Arc::new(Mutex::new(s.0.second().expect("a caller of the test gate"))), sent: Vec::new() }
    }
    pub fn write(&mut self, body: impl Into<String>) {
        let (c, body) = (self.c.clone(), body.into());
        self.sent.push(std::thread::spawn(move || {
            let a = c.lock().unwrap().request(&body);
            Answer { status: a.status, body: a.body, after: a.after, at: Instant::now() }
        }));
    }
    /// The next answer, or None after `ms`.
    pub fn answer(&mut self, ms: u64) -> Option<Answer> {
        let end = Instant::now() + Duration::from_millis(ms);
        while !self.sent.first()?.is_finished() {
            if Instant::now() >= end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Some(self.sent.remove(0).join().expect("the request's thread panicked"))
    }
}

/// One request through a caller of its own: the answer.
pub fn ask(s: &Srv, body: &str, ms: u64) -> Option<Answer> {
    let mut c = Caller::new(s);
    c.write(body);
    c.answer(ms)
}

pub fn until(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

// Test tools (registered only in the test binaries).
fn t_echo(_: &ToolContext, a: &Json) -> ToolResult {
    Ok(vec![ToolOutput::Text(a.get("text").and_then(Json::as_str).unwrap_or("").to_string())])
}
mcp::mcp_tool!(name: "t_echo", owner: "MC", safety: Read, description: "Test: echoes text.", schema: r#"{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}"#, handler: t_echo);

fn t_sleep(ctx: &ToolContext, a: &Json) -> ToolResult {
    let ms = a.get("ms").and_then(Json::as_u64).unwrap_or(1000);
    std::thread::sleep(Duration::from_millis(ms));
    Ok(vec![ToolOutput::Text(format!("slept {ms} ms, deadline {}", ctx.deadline_ns))])
}
mcp::mcp_tool!(name: "t_sleep", owner: "MC", safety: Read, description: "Test: sleeps.", schema: r#"{"type":"object","properties":{"ms":{"type":"integer"}}}"#, handler: t_sleep);

fn t_panic(_: &ToolContext, _: &Json) -> ToolResult {
    panic!("t_panic panics on purpose");
}
mcp::mcp_tool!(name: "t_panic", owner: "MC", safety: Read, description: "Test: panics.", schema: r#"{"type":"object","properties":{}}"#, handler: t_panic);

/// The PNG bytes `t_png` answers with: `n` bytes of a fixed pattern.
pub fn png_bytes(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i ^ (i >> 8) ^ (i >> 16)) as u8).collect()
}
fn t_png(_: &ToolContext, a: &Json) -> ToolResult {
    let n = a.get("bytes").and_then(Json::as_u64).unwrap_or(16) as usize;
    Ok(vec![ToolOutput::Text("picture".into()), ToolOutput::Png(png_bytes(n))])
}
mcp::mcp_tool!(name: "t_png", owner: "DP", safety: Read, description: "Test: a PNG of n bytes.", schema: r#"{"type":"object","properties":{"bytes":{"type":"integer"}}}"#, handler: t_png);

/// Standard base64 decoder for checking image content.
pub fn b64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("not base64: {c}"),
    } as u32;
    let mut out = Vec::new();
    for ch in s.as_bytes().chunks(4) {
        let pad = ch.iter().filter(|&&c| c == b'=').count();
        let n = ch.iter().filter(|&&c| c != b'=').fold(0u32, |acc, &c| acc << 6 | val(c)) << (6 * pad);
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    out
}

pub fn events(name: &str) -> Vec<String> {
    klog::tail(100_000).into_iter().filter(|r| r.subsystem == "mcp" && r.name == name).map(|r| r.text).collect()
}

/// Loops for `ms` (default 10 s), writing "tick n" to its output every 50 ms; ends at the next look once stop is
/// asked, unless `ignore_stop`.
fn t_spin(ctx: &ToolContext, a: &Json) -> ToolResult {
    let ms = a.get("ms").and_then(Json::as_u64).unwrap_or(10_000);
    let ignore = a.get("ignore_stop").and_then(Json::as_bool).unwrap_or(false);
    // MC-5b: as if it ran program `pid` (output/stop by pid; the grace it was given shows in the result).
    let job = a.get("pid").and_then(Json::as_u64);
    if let Some(pid) = job {
        ctx.set_job_pid(pid as u32);
    }
    let t0 = Instant::now();
    let mut n = 0;
    while t0.elapsed() < Duration::from_millis(ms) {
        if !ignore && ctx.stop_requested() {
            let grace = if job.is_some() { format!(", grace {} ms", ctx.stop_grace_ns() / 1_000_000) } else { String::new() };
            return Ok(vec![ToolOutput::Text(format!("spun {n}, stopped{grace}"))]);
        }
        ctx.output(&format!("tick {n}\n"));
        n += 1;
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(vec![ToolOutput::Text(format!("spun {n}, done"))])
}
mcp::mcp_tool!(name: "t_spin", owner: "MC", safety: Read, description: "Test: loops, writes output, stops when asked.", schema: r#"{"type":"object","properties":{"ms":{"type":"integer"},"ignore_stop":{"type":"boolean"},"pid":{"type":"integer"}}}"#, handler: t_spin);

/// When the action after an answer ran (tag, instant).
pub static AFTER_RAN: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

/// Registers an action after its answer (tagged), then sleeps `ms` (default 0) before returning.
fn t_after(ctx: &ToolContext, a: &Json) -> ToolResult {
    let tag = a.get("tag").and_then(Json::as_str).unwrap_or("").to_string();
    let t2 = tag.clone();
    let ok = ctx.after_answer(Box::new(move || AFTER_RAN.lock().unwrap().push((t2, Instant::now()))));
    std::thread::sleep(Duration::from_millis(a.get("ms").and_then(Json::as_u64).unwrap_or(0)));
    Ok(vec![ToolOutput::Text(format!("after {tag} registered={ok}"))])
}
mcp::mcp_tool!(name: "t_after", owner: "MC", safety: Change, description: "Test: an action after the answer.", schema: r#"{"type":"object","properties":{"tag":{"type":"string"},"ms":{"type":"integer"}}}"#, handler: t_after);

pub fn after_ran(tag: &str) -> Option<Instant> {
    AFTER_RAN.lock().unwrap().iter().find(|(t, _)| t == tag).map(|(_, i)| *i)
}

/// A tools/call request body.
pub fn tool_call(id: u64, name: &str, args: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#)
}

/// The tools/call result object of an answer.
pub fn result_of(a: &Answer) -> Json {
    assert_eq!(a.status, 200, "{a:?}");
    a.json().get("result").cloned().unwrap_or_else(|| panic!("no result: {}", a.body))
}

/// Every text content item of a result, joined by newlines.
pub fn texts(a: &Answer) -> String {
    let r = result_of(a);
    let items = r.get("content").and_then(Json::as_array).map(|c| c.to_vec()).unwrap_or_default();
    items.iter().filter_map(|c| c.get("text").and_then(Json::as_str)).collect::<Vec<_>>().join("\n")
}

pub fn is_error(a: &Answer) -> bool {
    result_of(a).get("isError").and_then(Json::as_bool) == Some(true)
}

/// The call number in a "Still running: ... (call n)" answer.
pub fn call_number(a: &Answer) -> u64 {
    let t = texts(a);
    let i = t.find("(call ").unwrap_or_else(|| panic!("no call number: {t}"));
    t[i + 6..].split(')').next().unwrap().parse().unwrap()
}

/// `bytes` bytes of text (`unit` repeated, default "x").
fn t_text(_: &ToolContext, a: &Json) -> ToolResult {
    let n = a.get("bytes").and_then(Json::as_u64).unwrap_or(16) as usize;
    let unit = a.get("unit").and_then(Json::as_str).unwrap_or("x");
    Ok(vec![ToolOutput::Text(unit.repeat(n / unit.len().max(1)))])
}
mcp::mcp_tool!(name: "t_text", owner: "MC", safety: Read, description: "Test: n bytes of text.", schema: r#"{"type":"object","properties":{"bytes":{"type":"integer"},"unit":{"type":"string"}}}"#, handler: t_text);
