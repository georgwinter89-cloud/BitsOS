//! Who reads the log (RV-10): what every program did for 30 days is read only by the desktop (the page „Wer hat
//! was gemacht“, the popup's question about a window), by the assistant through the MCP tool `access_log` (the
//! kernel's local door lets only the assistant in; it does not use this socket), and by root (the `bitsaccess
//! query` command line of the root console; root reads the files under /data/system/access anyway). Another program
//! of the session's user (a browser, a game under Wine, a command MCP's `run` started) is refused.
//!
//! The program is the kernel's record of the one that called `connect` (SO_PEERSEC), read once: its program id
//! (a process MCP's `run` started is refused, root too, as bitspkgd and init refuse it), then the program checked
//! against the file at its path, as settingsd tells its callers (`settingsd::peer::{seen_by, Seen::settle_by}`).
//! The desktop is bitscomp only while its pid holds fb0's compositor grant as the kernel names it: a second
//! bitscomp that another program of the user started (and steers before its `main`, through `LD_PRELOAD`) runs the
//! same file but holds no grant. That is settingsd's rule for Georg's own yes (`settingsd::vouch::judge`), used as
//! it is. A label the kernel could not give is refused; a kernel without the record (Linux, the host tests) is
//! asked through `/proc/<pid>/exe` there.

use crate::SESSION_UID;
use settingsd::peer::{Peer, Procs, Seen, Socket};

/// The accept thread's step, from the kernel's memory alone: a peer whose uid never reads, or that MCP's `run`
/// started, is refused there and gets no thread. Err: why, for the event line.
pub fn seen(s: &dyn Socket, procs: &dyn Procs) -> Result<Seen, String> {
    let asked = usys::label::peer::Asked::of(s);
    let seen = settingsd::peer::seen_by(&asked, procs);
    let (pid, uid) = match seen.uid() {
        Some(uid @ (0 | SESSION_UID)) => (seen.pid(), uid),
        Some(uid) => return Err(format!("pid {} uid {uid}", seen.pid())),
        None => return Err("no peer credentials".into()),
    };
    match asked.mcp_run() {
        Some(false) => Ok(seen),
        Some(true) => Err(format!("pid {pid} uid {uid}: started by MCP's run")),
        None => Err(format!("pid {pid} uid {uid}: its label could not be read")),
    }
}

/// The connection's own step: the program checked against the file at its path (`at`, `usys::label::on_disk` in
/// the service; it may wait for a disk, so it runs on the connection's thread), then root, or the desktop holding
/// the compositor grant now (`holder`).
pub fn settle(seen: Seen, at: impl FnOnce(&str) -> Option<(u64, u64)>, holder: &dyn Fn() -> Result<Option<String>, String>) -> Result<Peer, String> {
    let p = seen.settle_by(at);
    settingsd::vouch::judge(&p, None, holder).map(|_| p)
}

/// The MCP tool's rule: the kernel's local door lets only the assistant in (`mcp::local::door`), so a local
/// caller is the assistant of the session (or root); the network side has no caller and is the kernel's gate.
pub fn tool_caller(uid: u32) -> bool {
    uid == 0 || uid == SESSION_UID
}
