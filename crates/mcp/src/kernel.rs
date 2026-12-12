//! The call machinery in the kernel: threads from `sched` (class Normal: a tool may block, B4; Interactive for
//! `Urgency::Urgent`), waiting through
//! `ksync::WaitQueue`, time from `time`. `start_kernel` is what the kernel calls once the network stack is up.

use crate::TOOLS;
use crate::shared::{Config, Env, SpawnFailed, StartError, Urgency};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;

pub struct KernelEnv;

impl Env for KernelEnv {
    fn now_ns(&self) -> u64 {
        time::now_ns()
    }
    fn sleep_ns(&self, ns: u64) {
        sched::sleep_ns(ns)
    }
    fn spawn(&self, name: &str, urgency: Urgency, f: Box<dyn FnOnce() + Send + 'static>) -> Result<(), SpawnFailed> {
        sched::spawn(name, class_of(urgency), f).map(|_| ()).map_err(|_| SpawnFailed)
    }
    fn wait(&self, wq: &ksync::WaitQueue, cond: &mut dyn FnMut() -> bool, timeout_ns: u64) -> bool {
        wq.wait_until_timeout(cond, timeout_ns)
    }
}

/// The scheduler's class for a thread of the call machinery.
pub(crate) fn class_of(u: Urgency) -> sched::Class {
    match u {
        Urgency::Normal => sched::Class::Normal,
        Urgency::Urgent => sched::Class::Interactive,
    }
}

/// Starts the kernel's MCP side from CONFIG.TXT. Always: the registry of user-space services' tools (MC-6,
/// `/run/bitsos/mcp.sock`) and the local tools socket (MC-L, `/run/bitsos/tools.sock`). Remote access only under
/// `mcp=service` (`Config::remote`, W65-8): the gate for bitsmcp is armed (`/dev/bitsos/mcp`, `/proc/bitsos/mcp`
/// says `mode=service`), and init starts bitsmcp and bitsinstall. Ok is bitsmcp's port. Otherwise nothing
/// listens remotely, and the reason is an event the boot screen shows (`mcp remote.off`, or the kernel's
/// `mcp.not_started` for a bad `token=`/`mcp_port=`): never a silent fallback. Call `crate::set_boot_info`
/// before, so `hw_info` and `reboot` can name the running generation.
pub fn start_kernel(config: &dyn Fn(&str) -> Option<String>) -> Result<u16, StartError> {
    crate::boot::set_profile(config);
    // MC-6: user-space services' tools; without the socket the gate still serves the kernel's own tools.
    let services = crate::svc::start_kernel(TOOLS.entries());
    // MC-L: the local door works without remote access (it never goes through the network).
    let _ = crate::local::start_kernel(TOOLS.entries(), services.clone());
    let cfg = Config::remote(config)?;
    let port = cfg.port;
    // MC-9a, W67-1: the installer's and bitsmcp's executables are measured now, before init or any program runs.
    let g = crate::gate::Gate::new(cfg, Arc::new(KernelEnv), TOOLS.entries(), services).measure_boot_programs();
    crate::gate::arm(g, confirmer_from(config));
    Ok(port)
}

/// MC-9a: CONFIG.TXT `mcp_confirmer=test` lets `bitsinstall test-confirmer` answer the installer's dialogs
/// (QEMU scenarios); anything else, or nothing, is the session's bitscomp. `/proc/bitsos/mcp` names it.
fn confirmer_from(config: &dyn Fn(&str) -> Option<String>) -> bool {
    match config("mcp_confirmer").as_deref().map(str::trim) {
        None | Some("bitscomp") => false,
        Some("test") => {
            klog::event!(Warn, "mcp", "installer.test_confirmer"; "mcp_confirmer=test: installer dialogs are answered by a test program, not a person");
            true
        }
        Some(v) => {
            klog::event!(Warn, "mcp", "config.bad_value", key = "mcp_confirmer", value = v.chars().take(32).collect::<String>(), used = "bitscomp"; "mcp_confirmer= takes bitscomp or test");
            false
        }
    }
}

pub(crate) const SEC: u64 = 1_000_000_000;
