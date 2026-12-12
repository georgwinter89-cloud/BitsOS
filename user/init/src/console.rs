//! STB: the text console's shell. It runs as Georg's user (uid 1000, groups user and wheel), no longer as root.
//! Alt+Up (Linux's KeyboardSignal as kbd's linux-keys-bare.inc binds it for Arch's de-latin1; the console sends init
//! SIGWINCH, asked for with KDSIGACCEPT) switches it: from the user's shell to `sudo -s` (sudo asks the password; a
//! right one gives root's shell in "/"), and from root's back to the user's. A root shell that ends, or a sudo that refused, gives the user's shell again. At the first
//! start after the update (no sudo password kept yet) init runs `passwd --first` as root on the console before any
//! shell: it asks for a new password twice, or ends by itself when the desktop's page set one meanwhile. Each
//! shell starts with one line that names the key.

use super::{Init, SHELL_PATH, RUNTIME_DIR, Shell};
use std::process::Command;
use std::time::{Duration, Instant};

/// Who the console shell is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    User,
    Root,
}

/// The first-start question's state for this boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum First {
    Pending,
    Running(usize),
    Done,
}

pub const SUDO: &str = "/bin/sudo";
pub const PASSWD: &str = "/bin/passwd";
/// The user's groups as initlib::GROUP names them: user (1000) and wheel (998).
const USER_GROUPS: [u32; 2] = [super::USER_UID, initlib::WHEEL_GID];

pub fn banner(who: Who, de: bool) -> &'static str {
    match (who, de) {
        (Who::User, true) => "Konsole als user. Root werden: Alt+↑ (fragt das sudo-Passwort).",
        (Who::User, false) => "Console as user. Become root: Alt+Up (asks the sudo password).",
        (Who::Root, true) => "Root werden mit sudo. Zurück zu user: Alt+↑ oder exit.",
        (Who::Root, false) => "Becoming root with sudo. Back to user: Alt+Up or exit.",
    }
}

impl Init {
    /// Whether this init is the system's (pid 1, no test root): only then the console asks and switches.
    fn system(&self) -> bool {
        self.opts.root.is_empty() && std::process::id() == 1
    }

    /// KDSIGACCEPT on /dev/tty0 at start (only as the system's init): Alt+Up then reaches init as SIGWINCH.
    pub(crate) fn accept_switch_key(&mut self) {
        if !self.system() {
            return;
        }
        let r = usys::open("/dev/tty0", 0o2 | 0o2000000, 0).and_then(|fd| {
            let r = usys::power::sigaccept(fd as usize, initlib::power::SIGWINCH);
            usys::close(fd as usize).map(|_| ()).and(r.map(|_| ()))
        });
        if let Err(e) = r {
            self.log(&format!("the console's switch key (Alt+Up) is not taken: KDSIGACCEPT failed ({e})"));
        }
    }

    /// Alt+Up was pressed: the shell that runs ends and the other one starts.
    pub(crate) fn switch_console(&mut self) {
        self.console_as = match self.console_as {
            Who::User => Who::Root,
            Who::Root => Who::User,
        };
        self.log(&format!("console switch (Alt+Up): next shell as {:?}", self.console_as));
        self.shell_next = Instant::now();
        if let Some(sh) = &self.shell {
            // The shell leads its own session and group; everything it runs in the foreground goes with it.
            for target in [-(sh.pid as isize), sh.pid as isize] {
                if let Err(e) = usys::kill(target, 9) {
                    self.log(&format!("console switch: kill {target} failed ({e})"));
                }
            }
        }
    }

    /// The console shell (or `sudo -s`) ended: which comes next and when.
    pub(crate) fn shell_ended(&mut self, sh: Shell, what: &str) {
        let ran = sh.started.elapsed();
        let switched = self.shell_next <= Instant::now();
        if self.console_as == Who::Root && !switched {
            // sudo refused, or root's shell was left with exit: back to the user's, at once.
            self.console_as = Who::User;
            self.shell_next = Instant::now();
        } else if !switched {
            let delay = self.shell_backoff.next(ran.as_millis() as u64);
            self.shell_next = Instant::now() + Duration::from_millis(delay);
        }
        self.log(&format!("shell {} (pid {}) ended: {what} after {} s; next as {:?}", sh.path, sh.pid, ran.as_secs(), self.console_as));
    }

    /// The first-start question: `passwd --first` as root, once per boot before the first shell.
    fn first_start(&mut self) -> bool {
        match self.first {
            First::Done => return true,
            First::Running(_) => return false,
            First::Pending => {}
        }
        if !self.system() {
            self.first = First::Done;
            return true;
        }
        let mut cmd = Command::new(self.opts.at(PASSWD));
        usys::power::unblock_in_child(&mut cmd, initlib::power::signal_mask());
        cmd.arg("--first").env_clear().env("PATH", SHELL_PATH).env("HOME", "/root").env("TERM", "linux");
        if let Some(lang) = self.lang() {
            cmd.env("LANG", lang);
        }
        usys::session::console_session(&mut cmd, true, None);
        match initlib::harvest::spawn(&mut cmd) {
            Ok(c) => {
                self.first = First::Running(c.id() as usize);
                self.log(&format!("first start: asking for the sudo password on the console (passwd --first, pid {})", c.id()));
                false
            }
            Err(e) => {
                self.log(&format!("first start: cannot run {PASSWD} --first ({e}); the console starts without it"));
                self.first = First::Done;
                true
            }
        }
    }

    /// `passwd --first` ended (its pid reaped).
    pub(crate) fn first_ended(&mut self, pid: usize, what: &str) -> bool {
        if self.first != First::Running(pid) {
            return false;
        }
        self.first = First::Done;
        self.shell_next = Instant::now();
        self.log(&format!("first start: passwd --first (pid {pid}) ended: {what}"));
        true
    }

    pub(crate) fn shell(&mut self) {
        if self.shell.is_some() || Instant::now() < self.shell_next || !self.first_start() {
            return;
        }
        let found = self.opts.shells.iter().map(|s| self.opts.at(s)).find(|p| usys::stat(p).is_ok_and(|s| s.file_type() == "regular" && s.mode & 0o111 != 0));
        let Some(shell_path) = found else {
            let names = self.opts.shells.join(", ");
            self.log_repeat("noshell", &format!("no console shell ({names} missing; busybox: user/ports/busybox/build.sh): starting nothing"));
            self.shell_next = Instant::now() + Duration::from_secs(10);
            return;
        };
        self.dedup.clear("noshell");
        let lang = self.lang();
        let who = self.console_as;
        // Root's shell comes through sudo, run as the user: the password decides, not init.
        let path = if who == Who::Root { self.opts.at(SUDO) } else { shell_path.clone() };
        let mut cmd = Command::new(&path);
        usys::power::unblock_in_child(&mut cmd, initlib::power::signal_mask());
        match who {
            Who::Root => {
                cmd.arg("-s");
            }
            Who::User if path.ends_with("/busybox") => {
                cmd.arg("sh");
            }
            Who::User => {}
        }
        cmd.env_clear()
            .env("PATH", SHELL_PATH)
            .env("HOME", initlib::USER_HOME)
            .env("USER", initlib::USER_NAME)
            .env("LOGNAME", initlib::USER_NAME)
            .env("SHELL", "/bin/sh")
            .env("TERM", "linux")
            .env("HOSTNAME", &self.hostname)
            .env("XDG_RUNTIME_DIR", RUNTIME_DIR)
            .current_dir(self.opts.at("/"));
        if let Some(l) = lang {
            cmd.env("LANG", l);
        }
        // A session of its own with the console as controlling terminal, so ash turns job control on (Ctrl+C,
        // Ctrl+Z, fg/bg); taking the console from an older session is fine, init is its only giver. As root (the
        // system's init) the child then drops to the user.
        let mut groups = [0u32; usys::session::GROUPS_MAX];
        groups[..USER_GROUPS.len()].copy_from_slice(&USER_GROUPS);
        let ids = (usys::getuid() == Ok(0)).then_some(usys::session::Ids { uid: super::USER_UID, gid: super::USER_UID, groups, ngroups: USER_GROUPS.len() });
        usys::session::console_session(&mut cmd, true, ids);
        println!("{}", banner(who, lang.is_some_and(|l| l.starts_with("de"))));
        match initlib::harvest::spawn(&mut cmd) {
            Ok(child) => {
                let pid = child.id() as usize;
                // The handle is dropped without waiting: init's own wait4(-1) collects the shell.
                drop(child);
                self.dedup.clear("shellspawn");
                self.log(&format!("started the console shell {path} as {who:?} (pid {pid})"));
                self.shell = Some(Shell { pid, path, started: Instant::now() });
            }
            Err(e) => {
                let delay = self.shell_backoff.next(0);
                self.console_as = Who::User;
                self.shell_next = Instant::now() + Duration::from_millis(delay);
                self.log_repeat("shellspawn", &format!("cannot start the console shell {path} ({e}); retrying in {} s", delay / 1000));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The console's user shell runs as uid 1000 with the groups 1000 and wheel that initlib writes, and wheel may use sudo.
    #[test]
    fn the_user_shell_has_the_groups_of_initlib() {
        let wheel = initlib::GROUP.lines().find(|l| l.starts_with("wheel:")).expect("a wheel line");
        assert_eq!(wheel, format!("wheel:x:{}:{}", initlib::WHEEL_GID, initlib::USER_NAME));
        assert!(initlib::PASSWD.contains(&format!("\n{}:x:1000:1000:", initlib::USER_NAME)));
        assert_eq!(USER_GROUPS, [1000, 998]);
        assert!(initlib::SUDOERS.lines().any(|l| l == "%wheel ALL=(ALL:ALL) ALL"));
    }

    /// The banner of the user's and of root's console shell names Alt+Up (Alt+↑ in German) as the switch.
    #[test]
    fn every_shell_names_the_key() {
        for who in [Who::User, Who::Root] {
            assert!(banner(who, true).contains("Alt+↑") && banner(who, false).contains("Alt+Up"));
        }
    }
}
