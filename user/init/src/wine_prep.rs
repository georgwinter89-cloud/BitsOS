//! W53: Wine's Windows folder made once in the background at the boot (`wine --prepare`: the launcher
//! user/ports/wine-launcher/bitsos/wine, plan/spec/programs.md §7.2). Started once per boot as root (the launcher hands
//! over to uid 1000 itself) when /data is mounted writable and the launcher and Wine's tree are on the stick; without
//! them nothing is started and nothing is said. The launcher waits for the desktop's first picture, runs Wine in the
//! Background class and prints its one line for the journal (its stdout and stderr go to the kernel log); init says
//! its end with the status.

use crate::{Init, SHELL_PATH};
use initlib::apps_state::{self, Data};
use std::process::{Command, Stdio};
use std::time::Instant;

pub const LAUNCHER: &str = "/boot/BITSOS2/bin/wine";
pub const TREE_WINE: &str = "/boot/BITSOS2/wine/bin/wine";

impl Init {
    /// `wine --prepare` once /data is decided. Only as pid 1 on a real boot.
    pub(crate) fn wine_prep(&mut self) {
        if !self.opts.root.is_empty() || self.opts.once || std::process::id() != 1 || !self.services_may_start() {
            return;
        }
        let state = std::fs::read_to_string(apps_state::DATA_STATE).ok();
        let (launcher, tree) = (self.opts.at(LAUNCHER), self.opts.at(TREE_WINE));
        if let Some(l) = self.wine_prep.tick(&launcher, &tree, state.as_deref(), SHELL_PATH, initlib::power::signal_mask()) {
            self.log(&l);
        }
    }
}

#[derive(Default)]
pub struct WinePrep {
    /// (pid, started)
    child: Option<(usize, Instant)>,
    /// Started, or found nothing to start: once per boot.
    decided: bool,
}

impl WinePrep {
    /// Starts `launcher --prepare` once /data is decided (`state`: the kernel's data-state file, None while it is not
    /// there; read as /apps reads it). A line for init's log when it started or could not start.
    pub fn tick(&mut self, launcher: &str, tree: &str, state: Option<&str>, search_path: &str, mask: u64) -> Option<String> {
        if self.decided {
            return None;
        }
        let writable = match apps_state::data(state) {
            Data::Pending(_) => return None,
            Data::Writable => true,
            Data::Refused(_) => false,
        };
        self.decided = true;
        let program = |p: &str| usys::stat(p).is_ok_and(|s| s.file_type() == "regular" && s.mode & 0o111 != 0);
        if !writable || !program(launcher) || !program(tree) {
            return None;
        }
        let mut cmd = Command::new(launcher);
        usys::power::unblock_in_child(&mut cmd, mask);
        cmd.arg("--prepare").env_clear().env("PATH", search_path).env("HOME", "/root").current_dir("/");
        let kmsg = || std::fs::OpenOptions::new().write(true).open("/dev/kmsg").map_or_else(|_| Stdio::null(), Stdio::from);
        cmd.stdin(Stdio::null()).stdout(kmsg()).stderr(kmsg());
        match initlib::harvest::spawn(&mut cmd) {
            Ok(child) => {
                let pid = child.id() as usize;
                drop(child);
                self.child = Some((pid, Instant::now()));
                Some(format!("started {launcher} --prepare (pid {pid}): Wine's Windows folder, once, in the background"))
            }
            Err(e) => Some(format!("cannot start {launcher} --prepare ({e}): Wine's first start makes the folder itself")),
        }
    }

    /// The child `pid` ended (`what` as init words it): Some line when it was the preparation.
    pub fn ended(&mut self, pid: usize, what: &str) -> Option<String> {
        let (_, started) = self.child.take_if(|(p, _)| *p == pid)?;
        Some(format!("wine --prepare (pid {pid}) ended: {what} after {} s (its line is in the kernel log)", started.elapsed().as_secs()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_line_decides_when_and_whether() {
        for state in [None, Some("waiting for the stick\n"), Some("creating\n")] {
            let mut w = WinePrep::default();
            assert_eq!(w.tick("/bin/true", "/bin/true", state, "/bin", 0), None, "{state:?}");
            assert!(!w.decided && w.child.is_none(), "/data may still come: {state:?}");
        }
        for state in ["mounted pool ro\n", "mounted plain ro\n", "skipped no data partition\n", "failed fsck\n", "mounted\n"] {
            let mut w = WinePrep::default();
            assert_eq!(w.tick("/bin/true", "/bin/true", Some(state), "/bin", 0), None, "{state:?}");
            assert!(w.decided && w.child.is_none(), "decided, nothing started: {state:?}");
        }
        for state in ["mounted pool rw\n", "mounted plain rw\n"] {
            let mut w = WinePrep::default();
            assert!(w.tick("/bin/true", "/bin/true", Some(state), "/bin", 0).is_some(), "{state:?}");
            assert!(w.decided && w.child.is_some(), "started: {state:?}");
        }
    }

    #[test]
    fn nothing_is_started_or_said_without_the_launcher_the_tree_or_a_writable_data_volume() {
        for (launcher, tree, state) in [
            ("/nonexistent/wine", "/bin/sh", "mounted pool rw"),
            ("/bin/sh", "/nonexistent/wine", "mounted pool rw"),
            ("/bin/sh", "/bin/sh", "mounted pool ro"),
            ("/bin/sh", "/bin/sh", "failed fsck"),
        ] {
            let mut w = WinePrep::default();
            assert_eq!(w.tick(launcher, tree, Some(state), "/bin", 0), None, "{launcher} {tree} {state}");
            assert!(w.child.is_none() && w.decided, "decided once: {launcher} {tree} {state}");
        }
        let mut w = WinePrep::default();
        assert_eq!(w.tick("/bin/sh", "/bin/sh", Some("waiting"), "/bin", 0), None);
        assert!(!w.decided, "/data may still come");
    }

    #[test]
    fn it_is_started_once_and_its_end_is_said() {
        let mut w = WinePrep::default();
        let line = w.tick("/bin/true", "/bin/true", Some("mounted plain rw"), "/bin", 0).expect("a start line");
        assert!(line.starts_with("started /bin/true --prepare (pid "), "{line}");
        let (pid, _) = w.child.expect("its child");
        assert_eq!(w.tick("/bin/true", "/bin/true", Some("mounted plain rw"), "/bin", 0), None, "once per boot");
        assert_eq!(w.ended(pid + 1, "exit 0"), None, "another child");
        let end = w.ended(pid, "exit 0").expect("its end");
        assert!(end.starts_with(&format!("wine --prepare (pid {pid}) ended: exit 0 after ")), "{end}");
        assert_eq!(w.ended(pid, "exit 0"), None, "said once");
    }
}
