//! Tool workers (V2-PLAN §6, spec/net.md §5.1 "tool work that may block runs in worker threads"): a tool's
//! handler never runs in its caller's thread. The caller (a gate session's write) hands the call to a worker
//! (class Normal; a call of an urgent tool, `reboot`, gets a thread of class Interactive of its own, W67-1) and
//! waits for it, bounded by the call's deadline (`run_tool`); a tool that does not return in
//! time leaves its worker behind and the client gets "Still running"; its result then waits for `output`/`stop`
//! (`calls.rs`).
//!
//! Workers stay for the next call instead of ending when idle: the scheduler does not free a finished thread's
//! stack yet (G0), so ending and respawning would cost a stack per call. The pool grows to the most calls
//! running at once (R1: no fixed count) and ends with the machinery (`Shared::stop`).

use crate::calls::{self, Active, AfterAnswer, Call};
use crate::catalog::Tool;
use crate::shared::{Shared, SpawnFailed, Urgency, urgency_of};
use crate::{Json, ToolContext, ToolError, ToolResult};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicUsize, Ordering};
use ksync::{SpinLock, WaitQueue};

/// The thread of an urgent call (`Urgency::Urgent`), named apart from the pool's.
pub(crate) const URGENT_WORKER: &str = "mcp-urgent";
/// An idle worker looks at `stop` this often.
const IDLE_SLICE_NS: u64 = 100_000_000;

struct Job {
    tool: Tool,
    ctx: ToolContext,
    args: Json,
    call: Arc<Call>,
}

pub(crate) struct Pool {
    queue: SpinLock<VecDeque<Job>>,
    /// Workers waiting for a job that no call has claimed yet.
    unclaimed: AtomicUsize,
    alive: AtomicUsize,
    in_tool: AtomicUsize,
    wq: WaitQueue,
}

impl Pool {
    pub fn new() -> Self {
        Pool { queue: SpinLock::named("mcp.jobs", VecDeque::new()), unclaimed: AtomicUsize::new(0), alive: AtomicUsize::new(0), in_tool: AtomicUsize::new(0), wq: WaitQueue::new() }
    }
    pub fn alive(&self) -> usize {
        self.alive.load(Ordering::Acquire)
    }
    pub fn in_tool(&self) -> usize {
        self.in_tool.load(Ordering::Acquire)
    }
    /// Workers alive and not inside a tool.
    pub fn waiting_workers(&self) -> usize {
        self.alive().saturating_sub(self.in_tool())
    }
    pub fn wake_all(&self) {
        self.wq.wake_all();
    }
    fn claim(&self) -> bool {
        self.unclaimed.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1)).is_ok()
    }
}

klog::counter!(WORKERS_STARTED, "mcp.workers_started");

/// Makes a call of it (in the machinery's table, for `output`/`stop`) and hands it to a waiting worker, or to a
/// new one.
pub(crate) fn submit(sh: &Arc<Shared>, tool: &Tool, ctx: ToolContext, args: &Json) -> Result<Arc<Call>, SpawnFailed> {
    crate::calls::prune(sh);
    let id = sh.next_call.fetch_add(1, Ordering::AcqRel);
    let call = Arc::new(Call::new(id, String::from(tool.name()), ctx.deadline_ns, sh.env.clone()));
    sh.calls.lock().push(call.clone());
    let job = Job { tool: tool.clone(), ctx, args: args.clone(), call: call.clone() };
    let urgency = urgency_of(tool.name());
    if urgency == Urgency::Normal && sh.pool.claim() {
        sh.pool.queue.lock().push_back(job);
        sh.pool.wq.wake_all();
        return Ok(call);
    }
    sh.pool.alive.fetch_add(1, Ordering::AcqRel);
    let wsh = sh.clone();
    let spawned = match urgency {
        // An urgent call's worker serves this call alone and ends: as a pooled worker it would run the next
        // Normal tool at Interactive.
        Urgency::Urgent => sh.env.spawn(URGENT_WORKER, Urgency::Urgent, Box::new(move || {
            let _alive = Alive(&wsh);
            run(&wsh, job);
        })),
        Urgency::Normal => sh.env.spawn("mcp-worker", Urgency::Normal, Box::new(move || worker(wsh, job))),
    };
    if spawned.is_err() {
        sh.pool.alive.fetch_sub(1, Ordering::AcqRel);
        crate::calls::forget(sh, &call);
        klog::event!(Error, "mcp", "worker.spawn_failed", tool = tool.name(); "no thread for the tool");
        return Err(SpawnFailed);
    }
    WORKERS_STARTED.inc();
    klog::event!(Debug, "mcp", "worker.start", workers = sh.pool.alive());
    Ok(call)
}

/// Counts the worker out even if a handler panics (host tests unwind; the kernel's panic stops everything).
struct Alive<'a>(&'a Shared);
impl Drop for Alive<'_> {
    fn drop(&mut self) {
        self.0.pool.alive.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Gives the caller an answer even if the handler panics, and counts the worker out of `in_tool`.
struct InTool<'a> {
    sh: &'a Shared,
    call: &'a Call,
}
impl Drop for InTool<'_> {
    fn drop(&mut self) {
        self.sh.pool.in_tool.fetch_sub(1, Ordering::AcqRel);
        if !self.call.done() {
            self.call.finish(Err(ToolError::Failed(String::from("the tool broke off (panic)"))));
        }
    }
}

fn run(sh: &Shared, job: Job) {
    sh.pool.in_tool.fetch_add(1, Ordering::AcqRel);
    let guard = InTool { sh, call: &job.call };
    let r = {
        let _linked = Active::link(&job.ctx, &job.call);
        job.tool.invoke(&job.ctx, &job.args)
    };
    job.call.finish(r);
    drop(guard);
    if job.call.abandoned() {
        let ms = sh.now().saturating_sub(job.call.started_ns) / 1_000_000;
        klog::event!(Info, "mcp", "tool.late", tool = job.tool.name(), call = job.call.id, ms = ms; "returned after its caller got Still running; the result waits for output");
    }
}

fn worker(sh: Arc<Shared>, first: Job) {
    let _alive = Alive(&sh);
    run(&sh, first);
    loop {
        sh.pool.unclaimed.fetch_add(1, Ordering::AcqRel);
        loop {
            let pool = &sh.pool;
            sh.env.wait(&pool.wq, &mut || !pool.queue.lock().is_empty() || sh.stop.load(Ordering::Acquire), IDLE_SLICE_NS);
            // Take the job in its own statement: in `if let` the lock guard would live through the whole
            // tool run, and the next `submit` or idle worker would spin on the queue lock forever (a frozen
            // kernel on the cooperative scheduler, found by ktest `mcp.tool.ktest` with two workers).
            let job = pool.queue.lock().pop_front();
            if let Some(job) = job {
                // The call that queued it claimed one waiting worker; this one is it.
                run(&sh, job);
                break;
            }
            // End with the machinery, unless a call claimed this worker a moment ago (its job is on the way).
            if sh.stop.load(Ordering::Acquire) && pool.claim() {
                return;
            }
        }
    }
}

/// Waits for a call at most this long at a time, so `abort` is seen promptly.
const SLICE_NS: u64 = 100_000_000;
/// A tool that watches its own deadline gets this long past it to say so before its caller gives up.
const TOOL_GRACE_NS: u64 = 250_000_000;

/// Runs a tool in a worker and waits for it until its deadline (+ grace), `abort` (the machinery stopping, the
/// gate's caller killed), or the answer. `output` and `stop` are answered right here (they must work while every
/// worker is stuck). The result's Err is the text of an `isError` result; the second value is an action the tool
/// asked to run after its answer.
pub(crate) fn run_tool(sh: &Arc<Shared>, tool: &Tool, ctx: ToolContext, args: &Json, peer: &str, abort: &dyn Fn() -> bool) -> (Result<ToolResult, String>, Option<AfterAnswer>) {
    if let Some(f) = calls::server_tool(tool.name()) {
        return (Ok(f(sh, args)), None);
    }
    if !tool.is_service() {
        return run_in_worker(sh, tool, ctx, args, peer, abort);
    }
    // MC-6: at most `svc_places` callers wait for user-space services at once (a hung service holds no more).
    if !sh.enter_service() {
        let places = sh.svc_places();
        klog::event!(Warn, "mcp", "svc.busy", tool = tool.name(), waiting = places);
        let text = format!("ERROR: {places} calls to user-space services are waiting already (mcp_conns less the two connections kept for the kernel's own tools); try again when one ended. The kernel's own tools answer meanwhile");
        return (Err(text), None);
    }
    let r = run_in_worker(sh, tool, ctx, args, peer, abort);
    sh.leave_service();
    r
}

fn run_in_worker(sh: &Arc<Shared>, tool: &Tool, ctx: ToolContext, args: &Json, peer: &str, abort: &dyn Fn() -> bool) -> (Result<ToolResult, String>, Option<AfterAnswer>) {
    let deadline = ctx.deadline_ns;
    let Ok(call) = submit(sh, tool, ctx, args) else {
        return (Err(String::from("ERROR: no thread for the tool (out of memory)")), None);
    };
    let end = deadline.saturating_add(TOOL_GRACE_NS);
    loop {
        let now = sh.now();
        let stopping = abort();
        if !call.done() && (now >= end || stopping) && call.abandon() {
            let why = if stopping { "the server stops" } else { "its deadline passed" };
            klog::event!(Warn, "mcp", "tool.still_running", tool = tool.name(), call = call.id, peer = peer, reason = why);
            let mut text = format!(
                "Still running: {} (call {id}) did not return before {why}. output {{\"call\":{id}}} shows its progress and, once it ends, its result; stop {{\"call\":{id}}} asks it to stop",
                tool.name(),
                id = call.id
            );
            // What the tool reported so far goes with this answer (V1's run: the output so far, then
            // "Still running"); `output` then shows only what comes after it.
            let (out, lost) = call.take_output();
            if lost > 0 {
                text.push_str(&format!("\n[... {lost} bytes of output lost]"));
            }
            if !out.is_empty() {
                text.push_str("\n--- progress so far ---\n");
                text.push_str(out.trim_end_matches('\n'));
            }
            return (Err(text), None);
        }
        if call.done() {
            calls::forget(sh, &call);
            // `abandon` failed above or was never tried, so the call is ours: `output`/`stop` never take it.
            let (result, after) = call.take_own();
            return (Ok(result.unwrap_or_else(|| Err(ToolError::Failed(String::from("no result"))))), after);
        }
        sh.env.wait(&call.wq, &mut || call.done(), end.saturating_sub(now).clamp(1, SLICE_NS));
    }
}
