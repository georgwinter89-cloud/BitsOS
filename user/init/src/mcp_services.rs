//! The MCP side's two root services, started first in a round (MCP is the desk's way in): the user-space MCP
//! service bitsmcp (MC-8a) and the installer bitsinstall (MC-9a). Moved out of main.rs unchanged (build rule 7,
//! wave 64: main.rs grew past 800 lines with permd's start).

use crate::{SHELL_PATH, Shell};
use std::process::Command;
use std::time::{Duration, Instant};

impl super::Init {
    /// MC-8a: starts `/bin/bitsmcp serve` (uid 0: it opens the root-only gate, then gives root up itself; no
    /// terminal, it logs to /dev/kmsg) when /proc/bitsos/mcp says mode=service (the kernel armed the gate under
    /// CONFIG.TXT mcp=service, W65-8), first thing in a round (MCP is the desk's way in), and restarts it with a
    /// back-off when it ends. On every machine alike, no profile key. Only as pid 1.
    pub(super) fn bitsmcp(&mut self) {
        if !self.opts.root.is_empty() || self.opts.once || std::process::id() != 1 || self.bitsmcp.is_some() || Instant::now() < self.bitsmcp_next {
            return;
        }
        // Only a successful read decides (the mode holds for the boot); a failed one is retried in a second.
        let wanted = match self.bitsmcp_wanted {
            Some(w) => w,
            None => match std::fs::read_to_string(mcp_wire::gate::PROC_FILE) {
                Ok(t) => {
                    let w = t.split_whitespace().any(|w| w == mcp_wire::gate::ARMED_WORD);
                    self.dedup.clear("bitsmcpmode");
                    if !w {
                        self.log(&format!("no MCP service: /proc/bitsos/mcp says {} (no mcp=service in CONFIG.TXT: no remote access)", t.trim()));
                    }
                    self.bitsmcp_wanted = Some(w);
                    w
                }
                Err(e) => {
                    self.log_repeat("bitsmcpmode", &format!("cannot read /proc/bitsos/mcp ({e}); retrying in 1 s"));
                    self.bitsmcp_next = Instant::now() + Duration::from_secs(1);
                    return;
                }
            },
        };
        if !wanted {
            self.bitsmcp_next = Instant::now() + Duration::from_secs(24 * 3600);
            return;
        }
        let path = self.opts.at(mcp_wire::gate::SERVICE_EXE);
        if !usys::stat(&path).is_ok_and(|s| s.file_type() == "regular" && s.mode & 0o111 != 0) {
            self.log_repeat("nobitsmcp", &format!("no {path}: CONFIG.TXT asks for the user-space MCP service"));
            self.bitsmcp_next = Instant::now() + Duration::from_secs(60);
            return;
        }
        self.dedup.clear("nobitsmcp");
        let mut cmd = Command::new(&path);
        usys::power::unblock_in_child(&mut cmd, initlib::power::signal_mask());
        cmd.arg("serve").env_clear().env("PATH", SHELL_PATH).current_dir(self.opts.at("/"));
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match initlib::harvest::spawn(&mut cmd) {
            Ok(child) => {
                let pid = child.id() as usize;
                drop(child);
                self.dedup.clear("bitsmcpspawn");
                self.log(&format!("started the MCP service {path} (pid {pid})"));
                self.bitsmcp = Some(Shell { pid, path, started: Instant::now() });
            }
            Err(e) => {
                let delay = self.bitsmcp_backoff.next(0);
                self.bitsmcp_next = Instant::now() + Duration::from_millis(delay);
                self.log_repeat("bitsmcpspawn", &format!("cannot start {path} ({e}); retrying in {} s", delay / 1000));
            }
        }
    }

    /// MC-9a: starts `/bin/bitsinstall serve` (uid 0: the kernel gives the installer's role only to the boot's
    /// /bin/bitsinstall running as root; no terminal, it logs to /dev/kmsg) whenever bitsmcp is wanted
    /// (mode=service, read by `bitsmcp()`), and restarts it with a back-off. Only as pid 1.
    pub(super) fn bitsinstall(&mut self) {
        if self.bitsmcp_wanted != Some(true) || self.bitsinstall.is_some() || Instant::now() < self.bitsinstall_next {
            return;
        }
        let path = self.opts.at("/bin/bitsinstall");
        if !usys::stat(&path).is_ok_and(|s| s.file_type() == "regular" && s.mode & 0o111 != 0) {
            self.log_repeat("nobitsinstall", &format!("no {path}: install requests through the MCP service are refused"));
            self.bitsinstall_next = Instant::now() + Duration::from_secs(60);
            return;
        }
        self.dedup.clear("nobitsinstall");
        let mut cmd = Command::new(&path);
        usys::power::unblock_in_child(&mut cmd, initlib::power::signal_mask());
        cmd.arg("serve").env_clear().env("PATH", SHELL_PATH).current_dir(self.opts.at("/"));
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match initlib::harvest::spawn(&mut cmd) {
            Ok(child) => {
                let pid = child.id() as usize;
                drop(child);
                self.dedup.clear("bitsinstallspawn");
                self.log(&format!("started the installer {path} (pid {pid})"));
                self.bitsinstall = Some(Shell { pid, path, started: Instant::now() });
            }
            Err(e) => {
                let delay = self.bitsinstall_backoff.next(0);
                self.bitsinstall_next = Instant::now() + Duration::from_millis(delay);
                self.log_repeat("bitsinstallspawn", &format!("cannot start {path} ({e}); retrying in {} s", delay / 1000));
            }
        }
    }
}
