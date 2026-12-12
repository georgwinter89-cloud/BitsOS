//! The MCP kernel service (owner: MC; registry contract `mcp_tool!` from G0, V2-PLAN §6, B5).
//!
//! Tools are registered by the lane that owns their back end, in its own crate, with an owner and a safety
//! class (B5): `read` (looks only), `change` (changes state), `delete_overwrite` (destroys or replaces data;
//! the policy hook asks Georg by default once PM-1 lands). Every call passes `policy::check` (B3) first.
//!
//! MC-1: the JSON-RPC methods over the kernel's tools (`rpc`); since wave 65 the kernel has no network listener:
//! the user-space MCP service bitsmcp (TLS, pairing, MC-10's full-access grant) is the one remote way, and it
//! reaches the tools through the gate. `start_kernel` (kernel.rs) starts the kernel's side from CONFIG.TXT.
//! MC-2: the tool framework (`shared`, `calls`, `worker`): handlers run in worker threads (class Normal; `reboot`
//! Interactive, `shared::Urgency`),
//! waited for until the call's deadline; after it the caller gets "Still running ... (call n)" and the call's
//! progress text and result wait for `output`, `stop` asks it to end (both answered by the machinery itself);
//! `ToolContext::after_answer` runs an action only after the answer is out (reboot, reload). The generic tools
//! live in `tools` (`hw_info`, `net_info`, `ktest`, `cpus`, `reboot`, `msr_read`, `read_phys`); `boot` keeps
//! what BootInfo says about the running generation (`set_boot_info`). There is no power-off tool (R8f).
//! MC-3: `screen` (PNG from the display's RAM frame through `png` + `deflate`, scale/region; the console's text
//! grid) and `send_keys`/`send_mouse` (events into `console::evdev`, always flagged `injected`, R8c) in `tools`.
//! MC-6: tools registered by user-space services through `/run/bitsos/mcp.sock` (`svc`), listed and called next
//! to the built-in ones (`catalog`).
//! MC-8a: the protocol code (HTTP head, JSON, JSON-RPC answers, the argument check) lives in `mcp_wire`, shared
//! with the user-space MCP service bitsmcp; the kernel's narrow interface for that service is the gate
//! (`gate`, `/dev/bitsos/mcp`), armed only under CONFIG.TXT `mcp=service` (W65-8; without it nothing listens).
//! MC-L: `/run/bitsos/tools.sock` (`local`): a local program (the assistant) lists and calls the tools marked
//! `local` (`ToolEntry::local`, `mcp_tool!(... local: true ...)`), judged by the kernel (SO_PEERCRED and the
//! peer's executable); everything else stays behind the gate.
#![cfg_attr(target_os = "none", no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub use mcp_wire::b64;
/// Wave 65: the pinned certificates' DER (the Gaming-PC's report counts bitsmcp's paired desks).
pub use mcp_wire::der;
mod boot;
pub mod bounded;
mod calls;
pub mod catalog;
/// MC-8a: `/dev/bitsos/mcp`, the narrow interface of the user-space MCP service.
pub mod gate;
#[cfg(not(target_os = "none"))]
pub mod host;
pub use mcp_wire::{http, json};
mod kernel;
/// MC-L: `/run/bitsos/tools.sock`, the local door to the tools marked `local`.
pub mod local;
pub mod rpc;
/// MC-push: SHA-256 for `manifest`.
pub mod sha256;
pub mod shared;
pub mod svc;
pub mod testclient;
pub mod tools;
mod worker;

pub use boot::{BootFacts, facts as boot_facts, reason_name, running_reason_with, set_boot_info, set_report_source, set_running_kernel_id};
pub use calls::{AfterAnswer, DEFAULT_GRACE_MS, KEEP_NS, MAX_GRACE_MS, OUTPUT_KEEP, ProcessTools, StopTarget, set_process_tools};
pub use kernel::{KernelEnv, start_kernel};
pub use shared::{Config, Env, SpawnFailed, StartError};
pub use svc::Registry;

use alloc::string::String;
use alloc::vec::Vec;
pub use json::Json;

pub use mcp_wire::Safety;

/// What a tool call knows about itself. Its methods (`calls.rs`) reach the call behind it: `output` (progress
/// text for the `output` tool), `stop_requested`, `expired`, `remaining_ns`, `after_answer`, `call_id`.
pub struct ToolContext {
    /// Who calls: always `Subject::KERNEL` today (a client is only its token, Georg's), so the tools' B3 checks
    /// cannot refuse; MC-7's per-call policy passes the caller's own subject (CONTRACTS §7a).
    pub caller: policy::Subject,
    /// Absolute monotonic deadline (ns). The handler runs in a worker thread; past the deadline (+ 0.25 s) the
    /// caller gets "Still running (call n)" and the result waits for `output`; a tool that loops should look at
    /// `stop_requested` (B4).
    pub deadline_ns: u64,
}

pub use mcp_wire::{ToolError, ToolOutput, ToolResult};

pub struct ToolEntry {
    pub name: &'static str,
    pub description: &'static str,
    /// JSON schema of the arguments, as text (sent unchanged in tools/list).
    pub input_schema: &'static str,
    /// Lane or service that owns the back end (B5), e.g. "RB", "PC", "kernel".
    pub owner: &'static str,
    pub safety: Safety,
    /// MC-L: offered on the local tools socket (`local`, `/run/bitsos/tools.sock`) too. Only for tools that tell
    /// what a program of uid 1000 can read from /proc, /sys or the settings anyway; the network side ignores it.
    pub local: bool,
    pub handler: fn(&ToolContext, &Json) -> ToolResult,
}

kreg::declare!(pub TOOLS: ToolEntry = "mcptool");

#[doc(hidden)]
pub use kreg as __kreg;

/// `mcp::mcp_tool!(name: "log", owner: "RB", safety: Read, description: "...", schema: "{...}", handler: f);`
/// `local: true` after `safety` also offers the tool on the local tools socket (MC-L; default false).
#[macro_export]
macro_rules! mcp_tool {
    (name: $name:literal, owner: $owner:literal, safety: $safety:ident, description: $desc:literal, schema: $schema:literal, handler: $h:path $(,)?) => {
        $crate::mcp_tool!(name: $name, owner: $owner, safety: $safety, local: false, description: $desc, schema: $schema, handler: $h);
    };
    (name: $name:literal, owner: $owner:literal, safety: $safety:ident, local: $local:literal, description: $desc:literal, schema: $schema:literal, handler: $h:path $(,)?) => {
        $crate::__kreg::register!("mcptool", $crate::ToolEntry, $crate::ToolEntry {
            name: $name, description: $desc, input_schema: $schema, owner: $owner, safety: $crate::Safety::$safety, local: $local, handler: $h,
        });
    };
}

pub fn find(name: &str) -> Option<&'static ToolEntry> {
    TOOLS.entries().iter().find(|t| t.name == name)
}

/// Every tool name unique, every schema valid JSON (the registry contract).
fn registry_ok() -> ktest::TestResult {
    let mut names: Vec<&str> = TOOLS.entries().iter().map(|t| t.name).collect();
    names.sort();
    for w in names.windows(2) {
        ktest::kassert!(w[0] != w[1], "duplicate MCP tool {}", w[0]);
    }
    for t in TOOLS.entries() {
        ktest::kassert!(Json::parse(t.input_schema).is_ok(), "tool {}: schema is not JSON", t.name);
        ktest::kassert!(!t.owner.is_empty(), "tool {} has no owner", t.name);
    }
    Ok(())
}
ktest::ktest!("kreg.mcp_tools_unique", Safe, registry_ok);

/// A built-in tool so the registry is never empty: answers with the kernel's name and version, and on a second
/// line which start this is (Reload counter, generation, boot id), so a host tool sees that a Reload took
/// (`host/mcp/reload.mjs` compares the answer before and after).
fn version(_ctx: &ToolContext, _args: &Json) -> ToolResult {
    let mut t = String::from(concat!("BitsOS V2 kernel ", env!("CARGO_PKG_VERSION")));
    t.push_str(&version_start_line(boot_facts()));
    Ok(alloc::vec![ToolOutput::Text(t)])
}

fn version_start_line(f: Option<BootFacts>) -> String {
    use core::fmt::Write;
    let mut t = String::from("\nstart:");
    let Some(f) = f else {
        t.push_str(" unknown (no BootInfo handed over)");
        return t;
    };
    match f.reload {
        Some(n) => {
            let _ = write!(t, " reload {n}");
        }
        None => t.push_str(" reload unknown"),
    }
    match f.generation {
        Some(g) => {
            let _ = write!(t, ", generation {}", g.number);
        }
        None => t.push_str(", generation unknown"),
    }
    if let Some(id) = f.boot_id {
        t.push_str(", boot id ");
        for b in id {
            let _ = write!(t, "{b:02x}");
        }
    }
    t
}
mcp_tool!(
    name: "version",
    owner: "MC",
    safety: Read,
    local: true,
    description: "Kernel name and version; the second line names this start (Reload counter, generation, boot id).",
    schema: r#"{"type":"object","properties":{}}"#,
    handler: version,
);

/// `output` and `stop` are answered by the call machinery itself (`calls.rs`); these handlers only run when a
/// handler is called outside it.
pub(crate) fn server_only(_ctx: &ToolContext, _args: &Json) -> ToolResult {
    Err(ToolError::Failed(String::from("answered by the MCP call machinery itself; nothing is handling this call")))
}
mcp_tool!(
    name: "output",
    owner: "MC",
    safety: Read,
    description: "Progress and state of a tool call that is still running (its caller got 'Still running ... (call n)'), and its result once it ended. call: its number; or pid: the program a run call started (its new stdout/stderr); a pid no call runs (a console job) is described with its state (its output goes to its terminal, not here). Without call or pid: the newest one. Answered by the call machinery itself, also while every worker is busy.",
    schema: r#"{"type":"object","properties":{"call":{"type":"integer","minimum":1,"description":"the call number from the Still running answer"},"pid":{"type":"integer","minimum":1,"description":"a program's pid (from run or ps)"}}}"#,
    handler: server_only,
);
mcp_tool!(
    name: "stop",
    owner: "MC",
    safety: Change,
    description: "Stops a running tool call (call: its number; without call or pid: the newest running one) and answers with its result if it ended. A program named by pid (a run call's, or a console job's) gets SIGINT, then SIGKILL after grace_ms (default 1000; 0 = SIGKILL at once); pgid stops a whole process group the same way; a run call named by call (or none) gets SIGKILL at once unless grace_ms is given. PID 1 only with confirm: true; kernel threads never. Kernel tools end at their next look at the stop flag; one that never looks runs on, and the answer says so.",
    schema: r#"{"type":"object","properties":{"call":{"type":"integer","minimum":1,"description":"the call number from the Still running answer"},"pid":{"type":"integer","minimum":1,"description":"a program's pid (from run or ps)"},"pgid":{"type":"integer","minimum":1,"description":"a process group (a console job)"},"grace_ms":{"type":"integer","minimum":0,"maximum":10000,"description":"between SIGINT and SIGKILL (default 1000 with pid or pgid, 0 with call)"},"confirm":{"type":"boolean","description":"needed to stop PID 1 (init)"}}}"#,
    handler: server_only,
);
