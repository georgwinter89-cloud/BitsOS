//! The kernel's side of `mcp_wire::rpc` (JSON-RPC 2.0 and the MCP methods, shared with the user-space service
//! bitsmcp, MC-8a): a kernel tool as `tools/list` describes it (the local door, `local::serve`), and B3 before a
//! call (`policy_check`, the gate's `Gate::run`). Remote JSON-RPC is bitsmcp's since wave 65; the kernel answers
//! JSON-RPC only at the local door.

use crate::catalog::Tool;
use crate::Safety;
use alloc::string::String;
use mcp_wire::rpc as wire;

pub use mcp_wire::rpc::{ANSWER_MAX, Answer, DEFAULT_TIMEOUT_MS, MAX_TIMEOUT_MS, PROTOCOL, escaped_len, id_ok, safety_name};
#[cfg(test)]
use crate::{Json, ToolContext, ToolEntry, ToolError, ToolOutput, catalog::Catalog, json};
#[cfg(test)]
use alloc::format;
#[cfg(test)]
use mcp_wire::rpc::TOO_BIG;

impl wire::ToolMeta for Tool {
    fn name(&self) -> &str {
        Tool::name(self)
    }
    fn description(&self) -> &str {
        Tool::description(self)
    }
    fn input_schema(&self) -> &str {
        Tool::input_schema(self)
    }
    fn owner(&self) -> &str {
        Tool::owner(self)
    }
    fn safety(&self) -> Safety {
        Tool::safety(self)
    }
    fn service_pid(&self) -> Option<u32> {
        Tool::service_pid(self)
    }
    fn safety_verified(&self) -> bool {
        Tool::safety_verified(self)
    }
    fn is_service(&self) -> bool {
        Tool::is_service(self)
    }
}

/// B3 before a call runs (MCP clients act as BitsOS itself for now; per-client identity comes with PM).
pub(crate) fn policy_check(tool: &str) -> Result<(), String> {
    policy::check(&policy::Subject::KERNEL, &policy::Access::McpAction { tool }).map_err(|d| {
        klog::event!(Info, "mcp", "tool.refused", tool = tool, reason = d.reason.as_str());
        d.reason
    })
}

/// Unit tests: the tool set of a request is the static catalog.
#[cfg(test)]
impl wire::ToolSet for Catalog<'_> {
    type Tool = Tool;
    fn find(&self, name: &str) -> Option<Tool> {
        Catalog::find(self, name)
    }
    fn sorted(&self) -> alloc::vec::Vec<Tool> {
        Catalog::sorted(self)
    }
}

/// Unit tests: B3 around a call.
#[cfg(test)]
struct Policy;
#[cfg(test)]
impl wire::Host for Policy {
    fn check(&self, tool: &str) -> Result<(), String> {
        policy_check(tool)
    }
}

/// Unit tests of the tools' JSON-RPC answers: one request body over `tools`, each tool run right here in the
/// calling thread (no worker, no gate: `testclient` takes the gate's way).
#[cfg(test)]
pub(crate) fn handle(body: &[u8], now_ns: u64, tools: &'static [ToolEntry]) -> Answer {
    let info = wire::Info { version: env!("CARGO_PKG_VERSION"), instructions: mcp_wire::gate::INSTRUCTIONS };
    wire::handle_with(body, now_ns, &Catalog::of(tools), &Policy, &info, &mut |tool, deadline_ns, args| Ok(tool.invoke(&ToolContext { caller: policy::Subject::KERNEL, deadline_ns }, args)))
}

#[cfg(test)]
mod tests;
