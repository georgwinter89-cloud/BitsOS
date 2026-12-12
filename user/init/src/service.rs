//! The services init starts once settingsd runs and restarts with their own back-off: ctxd (CX-5, as uid 1000),
//! atspid (DB5a, as root; it drops to uid 1000 itself), portald (wave 62, as uid 1000: the session bus and the file
//! dialog's portal), bitspkgd (PK-6f, as root: the program service), bitseject (sticks, as root: ejects a stick
//! for the file view), permd (PM-3, as root: Georg's rules per program and the kernel's asks) and fritzd (wave 70,
//! as uid 1000: the TV block over the FRITZ!Box). One program each; its command line comes from the caller, its
//! lines go through init's de-duplication.

use initlib::Backoff;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The person's uid and gid.
pub const PERSON: u32 = 1000;

pub struct Service {
    /// Its name in the lines and the de-duplication keys.
    pub name: &'static str,
    pub exe: &'static str,
    /// The started line's words before the path ("the context service").
    what: &'static str,
    /// What a missing program means, after "no <path>: ".
    missing: &'static str,
    /// Some(uid): started as that user (and its group); None: as root.
    pub user: Option<u32>,
    /// Its command line after the path.
    args: &'static [&'static str],
    /// The only environment it gets.
    env: &'static [(&'static str, &'static str)],
    /// (pid, started)
    child: Option<(usize, Instant)>,
    next: Option<Instant>,
    backoff: Backoff,
}

/// What init should say: `Repeat(key, text)` goes through its de-duplication.
pub enum Say {
    Line(String),
    Repeat(String, String),
}

impl Service {
    fn new(name: &'static str, exe: &'static str, what: &'static str, missing: &'static str, user: Option<u32>) -> Service {
        let env = &[("PATH", super::SHELL_PATH), ("XDG_RUNTIME_DIR", super::RUNTIME_DIR)];
        Service { name, exe, what, missing, user, args: &["serve"], env, child: None, next: None, backoff: Backoff::default() }
    }

    /// CX-5: `/bin/ctxd serve --system` as uid 1000.
    pub fn ctxd() -> Service {
        let s = Service::new("ctxd", "/bin/ctxd", "the context service", "the context service is not started", Some(PERSON));
        let env = &[("PATH", super::SHELL_PATH), ("HOME", initlib::USER_HOME), ("XDG_RUNTIME_DIR", super::RUNTIME_DIR)];
        Service { args: &["serve", "--system"], env, ..s }
    }

    /// DB5a: `/bin/atspid serve` as root; it drops to uid 1000 itself.
    pub fn atspid() -> Service {
        Service::new("atspid", "/bin/atspid", "Durchblick's bridge", "Durchblick sees foreign programs only as pictures", None)
    }

    /// Wave 62: `/bin/portald serve` as uid 1000 (its bus at /run/user/1000/session/bus, the dialogs to bitscomp).
    pub fn portald() -> Service {
        Service::new("portald", "/bin/portald", "the session bus and the file dialog's portal", "programs get no session bus and show their own file dialogs", Some(PERSON))
    }

    /// Wave 70: `/bin/fritzd serve` as uid 1000 (its socket /run/user/1000/fritz.sock for the top bar, fritz.state
    /// under its HOME's .local/state/fritzd).
    pub fn fritzd() -> Service {
        let s = Service::new("fritzd", "/bin/fritzd", "the FRITZ!Box service", "the top bar shows no TV block", Some(PERSON));
        Service { env: &[("PATH", super::SHELL_PATH), ("HOME", initlib::USER_HOME), ("XDG_RUNTIME_DIR", super::RUNTIME_DIR)], ..s }
    }

    /// PK-6f: `/bin/bitspkgd serve` as root (/run/bitsos/pkg.sock); its events go to /dev/kmsg itself.
    pub fn bitspkgd() -> Service {
        let s = Service::new("bitspkgd", "/bin/bitspkgd", "the program service", "programs can only be changed with bitspkg on the console", None);
        Service { env: &[("PATH", super::SHELL_PATH), ("HOME", "/root")], ..s }
    }

    /// Sticks (Georg 28.11.2026): `/bin/bitseject serve` as root (/run/bitsos/eject.sock, only the file view asks).
    pub fn bitseject() -> Service {
        let s = Service::new("bitseject", "/bin/bitseject", "the stick eject service", "the file view cannot eject a stick", None);
        Service { env: &[("PATH", super::SHELL_PATH)], ..s }
    }

    /// PM-3: `/bin/permd serve` as root (the kernel lets only the boot's /bin/permd as root open its node).
    pub fn permd() -> Service {
        let s = Service::new("permd", "/bin/permd", "the permissions service", "programs are never asked for the microphone, the camera or the screen: every such ask ends at its deadline", None);
        Service { env: &[("PATH", super::SHELL_PATH)], ..s }
    }

    /// The de-duplication keys of its two repeated lines (missing, not startable).
    pub fn keys(&self) -> [String; 2] {
        [format!("no{}", self.name), format!("{}spawn", self.name)]
    }

    /// Starts it when due. `path` is the program under init's root; `mask` the signals unblocked in the child.
    pub fn tick(&mut self, path: &str, mask: u64) -> Option<Say> {
        if self.child.is_some() || self.next.is_some_and(|n| Instant::now() < n) {
            return None;
        }
        let [missing, spawn] = self.keys();
        if !usys::stat(path).is_ok_and(|s| s.file_type() == "regular" && s.mode & 0o111 != 0) {
            self.next = Some(Instant::now() + Duration::from_secs(60));
            return Some(Say::Repeat(missing, format!("no {path}: {}", self.missing)));
        }
        let mut cmd = Command::new(path);
        usys::power::unblock_in_child(&mut cmd, mask);
        cmd.args(self.args).env_clear().envs(self.env.iter().copied()).current_dir("/");
        if let Some(u) = self.user {
            cmd.uid(u).gid(u);
        }
        // Its few state lines in the kernel log.
        let err = std::fs::OpenOptions::new().write(true).open("/dev/kmsg").map_or_else(|_| Stdio::null(), Stdio::from);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(err);
        match initlib::harvest::spawn(&mut cmd) {
            Ok(child) => {
                let pid = child.id() as usize;
                drop(child);
                self.child = Some((pid, Instant::now()));
                let who = self.user.map_or(String::new(), |u| format!(" as uid {u}"));
                Some(Say::Line(format!("started {} {path}{who} (pid {pid})", self.what)))
            }
            Err(e) => {
                let delay = self.backoff.next(0);
                self.next = Some(Instant::now() + Duration::from_millis(delay));
                Some(Say::Repeat(spawn, format!("cannot start {path} ({e}); retrying in {} s", delay / 1000)))
            }
        }
    }

    /// The child `pid` ended (`what` as init words it): Some line when it was this service.
    pub fn ended(&mut self, pid: usize, what: &str) -> Option<String> {
        let (_, started) = self.child.take_if(|(p, _)| *p == pid)?;
        let ran = started.elapsed();
        let delay = self.backoff.next(ran.as_millis() as u64);
        self.next = Some(Instant::now() + Duration::from_millis(delay));
        Some(format!("{} (pid {pid}) ended: {what} after {} s; next start in {} s", self.name, ran.as_secs(), delay / 1000))
    }
}

/// Init's side: when they start and what their lines become.
impl super::Init {
    /// What a service's tick said: a start clears its repeated lines, the others go through the de-duplication.
    fn said(&mut self, keys: [String; 2], s: Option<Say>) {
        match s {
            Some(Say::Line(l)) => {
                for k in &keys {
                    self.dedup.clear(k);
                }
                self.log(&l);
            }
            Some(Say::Repeat(key, l)) => self.log_repeat(&key, &l),
            None => {}
        }
    }

    /// The person's services start only as pid 1 on a real boot, once settingsd was started.
    fn session_services_due(&self) -> bool {
        self.opts.root.is_empty() && !self.opts.once && std::process::id() == 1 && self.services_may_start()
    }

    /// A service of the person's session, picked from init's state, when due.
    fn session_service(&mut self, pick: fn(&mut super::Init) -> &mut Service) {
        if !self.session_services_due() {
            return;
        }
        let exe = pick(self).exe;
        let path = self.opts.at(exe);
        let s = pick(self).tick(&path, initlib::power::signal_mask());
        let keys = pick(self).keys();
        self.said(keys, s);
    }

    pub(super) fn ctxd(&mut self) {
        self.session_service(|i| &mut i.ctxd);
    }

    pub(super) fn atspid(&mut self) {
        self.session_service(|i| &mut i.atspid);
    }

    pub(super) fn portald(&mut self) {
        self.session_service(|i| &mut i.portald);
    }

    pub(super) fn bitspkgd(&mut self) {
        self.session_service(|i| &mut i.bitspkgd);
    }

    pub(super) fn bitseject(&mut self) {
        self.session_service(|i| &mut i.bitseject);
    }

    pub(super) fn permd(&mut self) {
        self.session_service(|i| &mut i.permd);
    }

    pub(super) fn fritzd(&mut self) {
        self.session_service(|i| &mut i.fritzd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A service whose program is missing says so once a minute and is no other child's service.
    #[test]
    fn a_missing_program_is_said_and_tried_again_later() {
        for mut s in [Service::ctxd(), Service::atspid(), Service::portald(), Service::bitspkgd(), Service::bitseject(), Service::permd(), Service::fritzd()] {
            let path = format!("/nonexistent{}", s.exe);
            let said = s.tick(&path, 0);
            assert!(matches!(&said, Some(Say::Repeat(k, l)) if *k == format!("no{}", s.name) && l.starts_with(&format!("no {path}: "))), "{}", s.name);
            assert!(s.tick(&path, 0).is_none(), "not again within the minute");
            assert!(s.child.is_none());
            assert!(s.ended(42, "exit 0").is_none(), "another child is not {}", s.name);
        }
        assert_eq!((Service::portald().user, Service::atspid().user), (Some(1000), None), "portald runs as the person, atspid drops itself");
        assert_eq!((Service::bitspkgd().user, Service::bitseject().user), (None, None), "the program and eject services are root's");
        assert_eq!(Service::permd().user, None, "permd is root's: the kernel's node takes only root");
        assert_eq!(Service::fritzd().user, Some(1000), "fritzd runs as the person: it serves only uid 1000 and keeps its state in their home");
    }

    /// Each gets the person's runtime folder: ctxd's socket, atspid's run folder and portald's bus live in it.
    #[test]
    fn each_gets_the_runtime_folder_and_its_command_line() {
        for (s, args) in [(Service::ctxd(), &["serve", "--system"][..]), (Service::atspid(), &["serve"]), (Service::portald(), &["serve"]), (Service::fritzd(), &["serve"])] {
            assert!(s.env.contains(&("XDG_RUNTIME_DIR", "/run/user/1000")), "{}: {:?}", s.name, s.env);
            assert!(s.env.contains(&("PATH", super::super::SHELL_PATH)), "{}", s.name);
            assert_eq!(s.args, args, "{}", s.name);
        }
        assert!(Service::ctxd().env.contains(&("HOME", initlib::USER_HOME)));
        assert!(Service::fritzd().env.contains(&("HOME", initlib::USER_HOME)), "fritz.state lives under the person's home");
        // The root services: their own PATH; bitspkgd as before its move here (HOME=/root, no runtime folder).
        assert_eq!(Service::bitspkgd().env, &[("PATH", super::super::SHELL_PATH), ("HOME", "/root")]);
        assert_eq!(Service::bitseject().env, &[("PATH", super::super::SHELL_PATH)]);
        assert_eq!(Service::bitspkgd().keys(), ["nobitspkgd".to_string(), "bitspkgdspawn".to_string()], "init's lines keep their keys");
    }
}
