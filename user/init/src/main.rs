//! BitsOS V2 init (PID 1, item UL-2).
//!
//! Start: umask 022, mounts the Linux file systems the kernel did not mount already (/proc, /sys, /dev), makes
//! /tmp, /run, /dev/shm, /etc, /root, /run/user/1000 (user 1000, 0700) and /etc/passwd + /etc/group when missing. Then forever, once per interval: reads the kernel's DHCP view and keeps
//! /etc/hostname, /etc/hosts and /etc/resolv.conf in step with it (written as new files and renamed into place,
//! only when the content changes), reaps every ended child (orphans included once the kernel hands them to
//! PID 1), and keeps a console shell running when one exists (/bin/sh or /bin/busybox, item UL-3), restarted with
//! a back-off. Every failure is logged and retried; init never exits (`--once` is for tests only) and catches a
//! panic in a round instead of dying.
//!
//! UL-7 (`shutdown.rs`): as PID 1 it takes busybox's halt/poweroff/reboot signals and the desktop's power socket,
//! ends every program (SIGTERM, a bounded wait, SIGKILL), syncs and calls reboot(2); a power-off only after
//! the kernel's R8f judgement (`/proc/bitsos/power`) allows it. GM-6w: a restart or power-off over the socket only
//! for the compositor grant holder with its real-input statement (`power_req`).
//!
//! Log lines start with "init: " and go to stdout (the console) and to /dev/kmsg when the kernel has one.
#![forbid(unsafe_code)]

use initlib::{Backoff, Card, Dedup, Opts};

mod access;
mod apps;
mod homes;
mod mcp_services;
mod reap;
mod service;
mod shutdown;
mod wine_prep;
mod console;
use std::panic::AssertUnwindSafe;
use std::process::Command;
use std::time::{Duration, Instant};

struct Shell {
    pid: usize,
    path: String,
    started: Instant,
}

struct Init {
    opts: Opts,
    kmsg: Option<usize>,
    dedup: Dedup,
    hostname: String,
    cards: Option<Vec<Card>>,
    shell: Option<Shell>,
    shell_next: Instant,
    shell_backoff: Backoff,
    /// STB: who the console shell is (Alt+Up switches) and the first-start question's state.
    console_as: console::Who,
    first: console::First,
    /// STB: Alt+Up came (the signal loop sets it; the next round switches).
    switch: bool,
    /// CL-1: the settings registry service (`/bin/settingsd serve`), restarted with its own back-off.
    settingsd: Option<Shell>,
    settingsd_next: Instant,
    settingsd_backoff: Backoff,
    /// VS-2: the snapshot scheduler of /data (`/bin/bitssnap serve`), restarted with its own back-off.
    bitssnap: Option<Shell>,
    bitssnap_next: Instant,
    bitssnap_backoff: Backoff,
    /// RB-8: the journal of /data (`/bin/bitsjournal serve`), restarted with its own back-off.
    bitsjournal: Option<Shell>,
    bitsjournal_next: Instant,
    bitsjournal_backoff: Backoff,
    /// PK-6f: the program service (`/bin/bitspkgd serve`, /run/bitsos/pkg.sock), restarted with its own back-off.
    bitspkgd: service::Service,
    /// MC-8a: the user-space MCP service (`/bin/bitsmcp serve`) under CONFIG.TXT mcp=service, restarted with
    /// its own back-off; `bitsmcp_wanted` comes from the first successful read of /proc/bitsos/mcp (it holds for
    /// the boot).
    bitsmcp: Option<Shell>,
    bitsmcp_next: Instant,
    bitsmcp_backoff: Backoff,
    bitsmcp_wanted: Option<bool>,
    /// MC-9a: the installer (`/bin/bitsinstall serve`), wanted like bitsmcp, with its own back-off.
    bitsinstall: Option<Shell>,
    bitsinstall_next: Instant,
    bitsinstall_backoff: Backoff,
    /// CX-5: the context service as uid 1000 (service.rs).
    ctxd: service::Service,
    /// W53: Wine's Windows folder, once, in the background (wine_prep.rs).
    wine_prep: wine_prep::WinePrep,
    /// DB5a: Durchblick's bridge to foreign programs (service.rs).
    atspid: service::Service,
    /// Wave 62: the person's session bus and the file dialog's portal, as uid 1000 (service.rs).
    portald: service::Service,
    /// Sticks: the eject service for the file view (`/bin/bitseject serve`, /run/bitsos/eject.sock).
    bitseject: service::Service,
    /// PM-3: the permissions service (`/bin/permd serve`, root).
    permd: service::Service,
    /// Wave 70: the FRITZ!Box service (the TV block of the top bar), as uid 1000.
    fritzd: service::Service,
    /// DB2: the access log's service as root (access.rs).
    access: access::Access,
    /// PK-0: /apps on /data (apps.rs), and `bitspkg register` once settingsd listens.
    apps: apps::Apps,
    register: Option<Shell>,
    register_next: Instant,
    register_backoff: Backoff,
    register_done: bool,
    born: Instant,
    reaped: u64,
    /// W67-4: the thread that collects ended children the moment they end (`reap.rs`); None until the first round.
    harvest: Option<std::sync::Arc<initlib::harvest::Harvest>>,
    /// `\BITSOS2\home\` on the stick exists (made or found); until then tried once per round.
    home_done: bool,
}

/// How long init waits for the boot stick before it starts settingsd anyway.
const STICK_WAIT: Duration = Duration::from_secs(15);

const DIRS: &[(&str, u32)] = &[
    ("/tmp", 0o1777),
    ("/run", 0o755),
    ("/dev/shm", 0o1777),
    ("/etc", 0o755),
    ("/root", 0o700),
    // UL-3b: where BusyBox's daemons and tools look (syslogd /var/log/messages, crond/crontab, mount's usual target).
    ("/usr", 0o755),
    ("/var/log", 0o755),
    ("/var/tmp", 0o1777),
    ("/var/spool/cron/crontabs", 0o700),
    ("/mnt", 0o755),
];
/// User 1000's runtime directory (`runtime_dir`), also the console shell's XDG_RUNTIME_DIR.
const RUNTIME_DIR: &str = "/run/user/1000";
/// User 1000's home on the stick (YT-2).
const STICK_HOME: &str = "/boot/BITSOS2/home";
const USER_UID: u32 = 1000;
/// Every program lives in /bin (UL-3a decision 3); Linux scripts name /usr/bin/env, /sbin/ip, /usr/sbin/...: these
/// links (relative, so they also hold under a test root) make the usual paths lead there. An existing path is left alone.
const LINKS: &[(&str, &str)] = &[("/usr/bin", "../bin"), ("/usr/sbin", "../bin"), ("/sbin", "bin"), ("/var/run", "../run")];
/// The console shell's PATH; it ends with the stick's program directory (UL-5: `\BITSOS2\bin`, FS-7 mounts the
/// stick at /boot), so programs too big for the initramfs run by name. The same as init's own (crates/userland
/// supervisor INIT_PATH, whose test compares them).
const SHELL_PATH: &str = "/bin:/sbin:/usr/bin:/boot/BITSOS2/bin";
const MOUNTS: &[(&str, &str)] = &[("/proc", "proc"), ("/sys", "sysfs"), ("/dev", "devtmpfs")];

impl Init {
    fn new(opts: Opts) -> Init {
        // O_WRONLY | O_CLOEXEC; the kernel may not have /dev/kmsg (BitsOS: change request), then stdout alone.
        let kmsg = if opts.root.is_empty() { usys::open("/dev/kmsg", 0o1 | 0o2000000, 0).ok() } else { None };
        Init {
            opts,
            kmsg,
            dedup: Dedup::default(),
            hostname: String::from("bitsos"),
            cards: None,
            shell: None,
            shell_next: Instant::now(),
            shell_backoff: Backoff::default(),
            console_as: console::Who::User,
            first: console::First::Pending,
            switch: false,
            settingsd: None,
            settingsd_next: Instant::now(),
            settingsd_backoff: Backoff::default(),
            bitssnap: None,
            bitssnap_next: Instant::now(),
            bitssnap_backoff: Backoff::default(),
            bitsjournal: None,
            bitsjournal_next: Instant::now(),
            bitsjournal_backoff: Backoff::default(),
            bitspkgd: service::Service::bitspkgd(),
            bitsmcp: None,
            bitsmcp_next: Instant::now(),
            bitsmcp_backoff: Backoff::default(),
            bitsmcp_wanted: None,
            bitsinstall: None,
            bitsinstall_next: Instant::now(),
            bitsinstall_backoff: Backoff::default(),
            ctxd: service::Service::ctxd(),
            wine_prep: wine_prep::WinePrep::default(),
            atspid: service::Service::atspid(),
            portald: service::Service::portald(),
            bitseject: service::Service::bitseject(),
            permd: service::Service::permd(),
            fritzd: service::Service::fritzd(),
            access: access::Access::default(),
            apps: apps::Apps::Waiting,
            register: None,
            register_next: Instant::now(),
            register_backoff: Backoff::default(),
            register_done: false,
            born: Instant::now(),
            reaped: 0,
            harvest: None,
            home_done: false,
        }
    }

    /// A path that a stat did not find is made next; another failed look is said first (the make then gives its
    /// own answer).
    pub(crate) fn missing(&mut self, path: &str, e: usys::Errno) {
        if e != usys::ENOENT {
            self.log(&format!("{path}: cannot look at it ({e}); making it"));
        }
    }

    /// `pause` for the loops that already hold init: a broken sleep is said (1st, 10th, 100th time).
    pub(crate) fn pause_logged(&mut self, d: Duration) {
        if let Some(why) = pause(d) {
            self.log_repeat("pause", &format!("nanosleep failed ({why}); pausing with poll/sched_yield instead"));
        }
    }

    fn log(&mut self, msg: &str) {
        let line = format!("init: {msg}\n");
        write_all(1, line.as_bytes());
        if let Some(fd) = self.kmsg {
            write_all(fd, format!("<6>init: {msg}\n").as_bytes());
        }
    }

    /// A message that may repeat every round: shown the 1st, 10th, 100th, ... time.
    fn log_repeat(&mut self, key: &str, msg: &str) {
        if let Some(n) = self.dedup.hit(key) {
            if n == 1 { self.log(msg) } else { self.log(&format!("{msg} (seen {n} times)")) }
        }
    }

    fn start(&mut self) {
        set_umask(0o022);
        let pid = usys::getpid().expect("getpid cannot fail");
        let uid = usys::getuid().expect("getuid cannot fail");
        let test = !self.opts.root.is_empty();
        self.log(&format!(
            "BitsOS init starting (pid {pid}, uid {uid}{})",
            if test { format!(", test root {}", self.opts.root) } else { String::new() }
        ));
        for u in self.opts.unknown.clone() {
            self.log(&format!("ignoring argument '{u}'"));
        }
        if !test && pid != 1 {
            self.log(&format!("running as pid {pid}, not 1: orphans reach init only once the kernel makes it PID 1"));
        }
        if !test && uid != 0 {
            self.log(&format!("running as uid {uid}, not root: writing outside writable folders will be refused"));
        }
        self.hostname = match usys::uname() {
            Ok(u) => initlib::clean_hostname(&u.nodename),
            Err(e) => {
                self.log(&format!("uname failed ({e}); host name bitsos"));
                "bitsos".to_string()
            }
        };
        self.mounts();
        self.dirs();
        self.runtime_dir();
        self.accounts();
        self.accept_switch_key();
        self.log(&format!("ready (host name {}, DHCP view {})", self.hostname, self.opts.net_file));
    }

    fn mounts(&mut self) {
        let root_dev = match usys::stat(&self.opts.at("/")) {
            Ok(s) => Some(s.dev),
            Err(e) => {
                self.log(&format!("/: cannot stat the root ({e}); every mount point counts as mounted"));
                None
            }
        };
        for &(path, fs) in MOUNTS {
            let target = self.opts.at(path);
            match usys::stat(&target) {
                Ok(st) if st.file_type() == "directory" && Some(st.dev) != root_dev => {
                    self.log(&format!("{path}: mounted already{}", fs_name(&target)));
                    continue;
                }
                Ok(_) => {}
                Err(e) => self.missing(path, e),
            }
            if !self.opts.root.is_empty() {
                self.log(&format!("{path}: not a mount point; mount skipped under a test root"));
                continue;
            }
            if let Err(e) = mkdir_p(&target, 0o555) {
                self.log(&format!("{path}: cannot make the directory ({e})"));
                continue;
            }
            match usys::mount(fs, &target, fs, 0, None) {
                Ok(_) => self.log(&format!("{path}: mounted {fs}")),
                Err(e) => self.log(&format!("{path}: mount {fs} failed ({e}); continuing without it")),
            }
        }
    }

    /// /etc/passwd and /etc/group when missing; an existing file is left alone (someone may have edited it).
    fn accounts(&mut self) {
        // STB: /etc/sudoers (Arch's rules, root 0440) beside them; sudo refuses a sudoers others may write.
        for (path, text, perm) in [("/etc/passwd", initlib::PASSWD, 0o644), ("/etc/group", initlib::GROUP, 0o644), ("/etc/sudoers", initlib::SUDOERS, 0o440)] {
            let p = self.opts.at(path);
            match usys::stat(&p) {
                Ok(_) => continue,
                Err(usys::ENOENT) => {}
                Err(e) => self.log(&format!("{path}: cannot look at it ({e}); writing it")),
            }
            match write_if_changed(&p, text).map_err(|e| e.to_string()).and_then(|_| usys::chmod(&p, perm).map(|_| ()).map_err(|e| format!("chmod: {e}"))) {
                Ok(_) => self.log(&format!("{path}: written")),
                Err(e) => self.log(&format!("cannot write {path} ({e})")),
            }
        }
    }

    fn dirs(&mut self) {
        let (mut made, mut failed) = (0, 0);
        for &(path, mode) in DIRS {
            let p = self.opts.at(path);
            match usys::stat(&p) {
                Ok(st) if st.file_type() == "directory" => {
                    // An older generation or the stick image may have made it otherwise; no chmod while
                    // chmod is ENOSYS (FS-1), and a mode someone set on purpose is theirs: say it, leave it.
                    if st.mode & 0o7777 != mode {
                        failed += 1;
                        self.log(&format!("{path}: exists with mode {:o} instead of {mode:o}; left alone", st.mode & 0o7777));
                    }
                    continue;
                }
                Ok(st) => {
                    failed += 1;
                    self.log(&format!("{path}: exists as a {}, not a directory; left alone", st.file_type()));
                    continue;
                }
                Err(e) => self.missing(path, e),
            }
            match mkdir_p(&p, mode) {
                Ok(()) => {
                    made += 1;
                    match usys::stat(&p).map(|s| s.mode & 0o7777) {
                        Ok(got) if got == mode => self.log(&format!("{path}: made (mode {mode:o})")),
                        Ok(got) => self.log(&format!("{path}: made, mode {got:o} instead of {mode:o}")),
                        Err(e) => self.log(&format!("{path}: made, but cannot look at its mode ({e})")),
                    }
                }
                Err(e) => {
                    failed += 1;
                    self.log(&format!("{path}: cannot make it ({e})"));
                }
            }
        }
        for &(path, target) in LINKS {
            let p = self.opts.at(path);
            match usys::lstat(&p) {
                Ok(_) => continue,
                Err(e) => self.missing(path, e),
            }
            made += 1;
            match usys::symlink(target, &p) {
                Ok(_) => self.log(&format!("{path}: link to {target}")),
                Err(e) => {
                    failed += 1;
                    self.log(&format!("{path}: cannot link it to {target} ({e})"));
                }
            }
        }
        if made + failed == 0 {
            self.log("directories: all present");
        }
    }

    /// One round: what ended, /etc from the DHCP view, the services, the shell.
    fn round(&mut self) {
        self.reap();
        self.bitsmcp();
        self.bitsinstall();
        self.network_files();
        self.apps();
        self.settingsd();
        self.permd();
        self.bitspkgd();
        self.pkg_register();
        self.bitssnap();
        self.bitsjournal();
        self.ctxd();
        self.wine_prep();
        self.atspid();
        self.portald();
        self.fritzd();
        self.bitseject();
        self.access_log();
        self.stick_home();
        if std::mem::take(&mut self.switch) {
            self.switch_console();
        }
        self.shell();
        self.harvest_wake();
    }

    fn network_files(&mut self) {
        let cards = match std::fs::read_to_string(&self.opts.net_file) {
            Ok(t) => {
                self.dedup.clear("netfile");
                initlib::parse_net(&t)
            }
            Err(e) => {
                let f = self.opts.net_file.clone();
                self.log_repeat("netfile", &format!("no DHCP view ({f}: {e}); writing /etc without network data"));
                Vec::new()
            }
        };
        if self.cards.as_ref() != Some(&cards) {
            self.log(&format!("network: {}", initlib::describe(&cards)));
            self.cards = Some(cards.clone());
        }
        let files = [
            ("/etc/hostname", initlib::render_hostname(&self.hostname)),
            ("/etc/hosts", initlib::render_hosts(&cards, &self.hostname)),
            ("/etc/resolv.conf", initlib::render_resolv(&cards)),
        ];
        for (path, text) in files {
            let p = self.opts.at(path);
            match write_if_changed(&p, &text) {
                Ok(true) => {
                    self.dedup.clear(path);
                    let first = text.lines().find(|l| !l.starts_with('#')).unwrap_or("").to_string();
                    self.log(&format!("wrote {path} ({first})"));
                }
                Ok(false) => self.dedup.clear(path),
                Err(e) => self.log_repeat(path, &format!("cannot write {path} ({e})")),
            }
        }
    }

    /// VS-2: starts `/bin/bitssnap serve` (uid 0, no terminal; it logs to /dev/kmsg and waits by itself until
    /// /data is a writable pool) once settingsd was started, and restarts it with a back-off. Only as pid 1.
    fn bitssnap(&mut self) {
        if !self.opts.root.is_empty() || self.opts.once || std::process::id() != 1 || self.bitssnap.is_some() || !self.services_may_start() || Instant::now() < self.bitssnap_next {
            return;
        }
        let path = self.opts.at("/bin/bitssnap");
        if !usys::stat(&path).is_ok_and(|s| s.file_type() == "regular" && s.mode & 0o111 != 0) {
            self.log_repeat("nobitssnap", &format!("no {path}: /data gets no snapshots"));
            self.bitssnap_next = Instant::now() + Duration::from_secs(60);
            return;
        }
        self.dedup.clear("nobitssnap");
        let mut cmd = Command::new(&path);
        usys::power::unblock_in_child(&mut cmd, initlib::power::signal_mask());
        cmd.arg("serve").env_clear().env("PATH", SHELL_PATH).env("HOME", "/root").current_dir(self.opts.at("/"));
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match initlib::harvest::spawn(&mut cmd) {
            Ok(child) => {
                let pid = child.id() as usize;
                drop(child);
                self.dedup.clear("bitssnapspawn");
                self.log(&format!("started the snapshot scheduler {path} (pid {pid})"));
                self.bitssnap = Some(Shell { pid, path, started: Instant::now() });
            }
            Err(e) => {
                let delay = self.bitssnap_backoff.next(0);
                self.bitssnap_next = Instant::now() + Duration::from_millis(delay);
                self.log_repeat("bitssnapspawn", &format!("cannot start {path} ({e}); retrying in {} s", delay / 1000));
            }
        }
    }

    /// DB2: `/bin/bitsaccess serve` as root once settingsd was started. Only as pid 1 on a real boot.
    fn access_log(&mut self) {
        if !self.opts.root.is_empty() || self.opts.once || std::process::id() != 1 || !self.services_may_start() {
            return;
        }
        match self.access.tick(&self.opts.at(access::EXE), SHELL_PATH, initlib::power::signal_mask()) {
            Some((Some(key), l)) => self.log_repeat(key, &l),
            Some((None, l)) => {
                self.dedup.clear("nobitsaccess");
                self.dedup.clear("bitsaccessspawn");
                self.log(&l);
            }
            None => {}
        }
    }

    /// RB-8: starts `/bin/bitsjournal serve` (uid 0, no terminal; it logs to /dev/kmsg and waits by itself until
    /// /data is writable) once settingsd was started, and restarts it with a back-off. Only as pid 1.
    fn bitsjournal(&mut self) {
        if !self.opts.root.is_empty() || self.opts.once || std::process::id() != 1 || self.bitsjournal.is_some() || !self.services_may_start() || Instant::now() < self.bitsjournal_next {
            return;
        }
        let path = self.opts.at("/bin/bitsjournal");
        if !usys::stat(&path).is_ok_and(|s| s.file_type() == "regular" && s.mode & 0o111 != 0) {
            self.log_repeat("nobitsjournal", &format!("no {path}: events are not kept beyond the kernel's ring"));
            self.bitsjournal_next = Instant::now() + Duration::from_secs(60);
            return;
        }
        self.dedup.clear("nobitsjournal");
        let mut cmd = Command::new(&path);
        usys::power::unblock_in_child(&mut cmd, initlib::power::signal_mask());
        cmd.arg("serve").env_clear().env("PATH", SHELL_PATH).env("HOME", "/root").current_dir(self.opts.at("/"));
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match initlib::harvest::spawn(&mut cmd) {
            Ok(child) => {
                let pid = child.id() as usize;
                drop(child);
                self.dedup.clear("bitsjournalspawn");
                self.log(&format!("started the journal {path} (pid {pid})"));
                self.bitsjournal = Some(Shell { pid, path, started: Instant::now() });
            }
            Err(e) => {
                let delay = self.bitsjournal_backoff.next(0);
                self.bitsjournal_next = Instant::now() + Duration::from_millis(delay);
                self.log_repeat("bitsjournalspawn", &format!("cannot start {path} ({e}); retrying in {} s", delay / 1000));
            }
        }
    }

    /// The services that start once settingsd runs: also only once /apps is settled (PK-0: they see the packages'
    /// /apps from their start), or the stick's wait is over (as when settingsd itself waited for /apps).
    fn services_may_start(&self) -> bool {
        self.settingsd.is_some() && (self.apps_decided() || self.born.elapsed() >= STICK_WAIT)
    }

    /// CL-1/2: starts `/bin/settingsd serve` (uid 0, umask 022, no terminal; it logs to /dev/kmsg) and restarts it
    /// with a back-off. Only on a real boot as pid 1: a test root or a one-pass run never starts services.
    fn settingsd(&mut self) {
        // Only the system's init (pid 1): a test init in real mode (ktest ul.init.real_mode) must not leave a
        // second settingsd behind when it is killed.
        if !self.opts.root.is_empty() || self.opts.once || std::process::id() != 1 || self.settingsd.is_some() || Instant::now() < self.settingsd_next {
            return;
        }
        let path = self.opts.at("/bin/settingsd");
        if !usys::stat(&path).is_ok_and(|s| s.file_type() == "regular" && s.mode & 0o111 != 0) {
            self.log_repeat("nosettingsd", &format!("no {path}: the settings registry is not started"));
            self.settingsd_next = Instant::now() + Duration::from_secs(60);
            return;
        }
        self.dedup.clear("nosettingsd");
        // Its values live on the stick: wait for /boot (the FAT stick mounts a moment after init starts) so the
        // first reads are the stick's, at most STICK_WAIT; without a stick it starts on its fallback. GS-1: not for
        // /apps (settingsd reads nothing there; `bitspkg register` hands it the packages' keys later): the desktop
        // waits for its first answer, and the data volume may come seconds after the stick. The services that start
        // after settingsd still wait for /apps (`services_may_start`), as PK-0 has them.
        let stick = usys::stat(&self.opts.at("/boot/BITSOS2")).is_ok_and(|s| s.file_type() == "directory");
        if !stick && self.born.elapsed() < STICK_WAIT {
            self.settingsd_next = Instant::now() + Duration::from_millis(200);
            return;
        }
        let mut cmd = Command::new(&path);
        usys::power::unblock_in_child(&mut cmd, initlib::power::signal_mask());
        cmd.arg("serve").env_clear().env("PATH", SHELL_PATH).env("HOME", "/root").current_dir(self.opts.at("/"));
        if let Some(lang) = self.lang() {
            cmd.env("LANG", lang);
        }
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match initlib::harvest::spawn(&mut cmd) {
            Ok(child) => {
                let pid = child.id() as usize;
                drop(child);
                self.dedup.clear("settingsdspawn");
                self.log(&format!("started the settings registry {path} (pid {pid})"));
                self.settingsd = Some(Shell { pid, path, started: Instant::now() });
                self.register_again();
            }
            Err(e) => {
                let delay = self.settingsd_backoff.next(0);
                self.settingsd_next = Instant::now() + Duration::from_millis(delay);
                self.log_repeat("settingsdspawn", &format!("cannot start {path} ({e}); retrying in {} s", delay / 1000));
            }
        }
    }

    /// LANG for the programs init starts (UL-6, `initlib::pick_lang`), looked up at each start: a locale counts
    /// when its LC_CTYPE is a file (an empty or half-built directory would give a LANG glibc drops to ASCII).
    fn lang(&self) -> Option<&'static str> {
        initlib::pick_lang(|d| usys::stat(&self.opts.at(&format!("{d}/LC_CTYPE"))).is_ok_and(|s| s.file_type() == "regular"))
    }

}

/// The file system type of a mount point when statfs answers (else nothing).
fn fs_name(path: &str) -> String {
    match usys::statfs(path) {
        Ok((0x9fa0, _)) => " (proc)".to_string(),
        Ok((0x6265_6572, _)) => " (sysfs)".to_string(),
        Ok((0x0102_1994, _)) => " (tmpfs)".to_string(),
        Ok((t, _)) => format!(" (fs type {t:#x})"),
        Err(e) => format!(" (statfs: {e})"),
    }
}

fn write_all(fd: usize, mut b: &[u8]) {
    let mut tries = 0;
    while !b.is_empty() && tries < 100 {
        match usys::write(fd, b) {
            Ok(0) => tries += 1,
            Ok(n) => b = &b[n.min(b.len())..],
            Err(usys::EINTR) | Err(usys::EAGAIN) => tries += 1,
            // Every line goes to stdout and /dev/kmsg; a target that fails still leaves the other copy.
            Err(_) => return,
        }
    }
}

/// mkdir with parents (parents 0755). The umask is 0 during init's own mkdir calls, so every directory gets its
/// mode exactly, sticky bit included (Linux keeps S_ISVTX in mkdir, linux-7.3.1/fs/namei.c:5396), without a chmod
/// (which a young kernel may not have).
fn mkdir_p(path: &str, mode: u32) -> Result<(), usys::Errno> {
    let old = set_umask(0);
    let r = mkdir_parents(path, mode);
    set_umask(old);
    r
}

/// umask(2) only swaps this process's mask and has no error path on Linux or BitsOS (crates/vfs/src/sys.rs
/// `umask`): the old mask.
pub(crate) fn set_umask(m: usize) -> usize {
    usys::umask(m).expect("umask cannot fail")
}

fn mkdir_parents(path: &str, mode: u32) -> Result<(), usys::Errno> {
    let mut cur = String::new();
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    for (i, part) in parts.iter().enumerate() {
        cur.push('/');
        cur.push_str(part);
        let last = i + 1 == parts.len();
        match usys::mkdir(&cur, if last { mode as usize & 0o7777 } else { 0o755 }) {
            Ok(_) | Err(usys::EEXIST) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Writes `text` to `path` unless it holds exactly that already: into `<path>.init-new.<pid>`, then renamed over
/// the old file (never an in-place update). The pid in the temporary name keeps two inits on the same tree (the
/// system's and a ktest's) from writing into each other's temporary file: each rename puts one whole file in
/// place. Ok(true) when written.
fn write_if_changed(path: &str, text: &str) -> std::io::Result<bool> {
    if std::fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(false);
    }
    let tmp = format!("{path}.init-new.{}", std::process::id());
    std::fs::write(&tmp, text)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        return Err(match std::fs::remove_file(&tmp) {
            Ok(()) => e,
            Err(left) => std::io::Error::new(e.kind(), format!("{e}; {tmp} is left ({left})")),
        });
    }
    Ok(true)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--power") {
        usys::exit_group(shutdown::client(args.get(1).map_or("status", String::as_str)));
    }
    if args.first().map(String::as_str) == Some("--power-holder") {
        let no_input = args.get(2).map(String::as_str) == Some("--no-input");
        usys::exit_group(shutdown::holder_client(args.get(1).map_or("status", String::as_str), no_input));
    }
    let opts = Opts::parse(args);
    let interval = Duration::from_millis(opts.interval_ms);
    let once = opts.once;
    let mut init = Init::new(opts);
    if std::panic::catch_unwind(AssertUnwindSafe(|| init.start())).is_err() {
        init.log("the start-up panicked; going on with the main loop");
    }
    let mut panics = 0u64;
    // UL-7: only the system's init takes busybox's halt/poweroff/reboot signals and the power socket.
    let mut power = (init.opts.root.is_empty() && !once && std::process::id() == 1).then(|| shutdown::Waker::new(&mut init));
    loop {
        if std::panic::catch_unwind(AssertUnwindSafe(|| init.round())).is_err() {
            panics += 1;
            init.log_repeat("panic", &format!("a round panicked ({panics} so far); going on"));
        }
        if once {
            let r = init.reaped;
            init.log(&format!("one round done (--once, reaped {r}); exiting as asked"));
            usys::exit_group(0);
        }
        if let Some(w) = power.as_mut() {
            if let Some((action, from)) = w.wait(&mut init, interval) {
                shutdown::shut_down(&mut init, action, &from);
            }
        } else {
            init.pause_logged(interval);
        }
    }
}

/// Sleeps `d` with the nanosleep syscall itself: Rust std's `thread::sleep` uses clock_nanosleep, which a young
/// kernel may not have (BitsOS answers ENOSYS until AB adds it, and std then panics). Never panics. The pause
/// always lasts `d` by the monotonic clock: EINTR sleeps the rest, and when nanosleep fails it waits with
/// `poll(no fds, ms)`, and if that fails too, with sched_yield until the time is up, so a broken sleep never
/// turns init's loop into a busy loop that floods the log. Returns why nanosleep failed (for the caller's log).
fn pause(d: Duration) -> Option<String> {
    let now = || usys::clock_gettime(usys::CLOCK_MONOTONIC).ok().map(|(s, n)| Duration::new(s.max(0) as u64, n.clamp(0, 999_999_999) as u32));
    let mut failed: Option<String> = None;
    let Some(start) = now() else {
        // No clock to measure the rest: one try per way, never a loop.
        if let Err(e) = usys::nanosleep(d.as_secs() as i64, d.subsec_nanos() as i64) {
            let mut why = format!("{e}; no monotonic clock");
            if e != usys::EINTR && usys::poll(&mut [], d.as_millis().clamp(1, i32::MAX as u128) as i32).is_err() {
                yield_now(&mut why);
            }
            return Some(why);
        }
        return None;
    };
    let end = start.saturating_add(d);
    loop {
        let Some(t) = now() else { return failed };
        let left = end.saturating_sub(t);
        if left.is_zero() {
            return failed;
        }
        if failed.is_none() {
            match usys::nanosleep(left.as_secs() as i64, left.subsec_nanos() as i64) {
                Ok(_) | Err(usys::EINTR) => continue,
                Err(e) => failed = Some(format!("{e}")),
            }
        }
        match usys::poll(&mut [], left.as_millis().clamp(1, i32::MAX as u128) as i32) {
            Ok(_) | Err(usys::EINTR) => {}
            // `failed` is set here: poll is reached only after nanosleep failed.
            Err(_) => yield_now(failed.get_or_insert_default()),
        }
    }
}

/// The last way to wait. sched_yield(2) has no error path on Linux or BitsOS (crates/syscall/src/info.rs
/// `sys_sched_yield`), but this runs only when nanosleep and poll have both failed, on a kernel that already
/// answers calls it should not: a failure is added to the pause's reason once, never a panic in PID 1.
fn yield_now(why: &mut String) {
    if let Err(e) = usys::sched_yield()
        && !why.contains("sched_yield")
    {
        why.push_str(&format!("; sched_yield failed too ({e})"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_lasts_its_time() {
        let t = Instant::now();
        assert_eq!(pause(Duration::from_millis(30)), None);
        assert!(t.elapsed() >= Duration::from_millis(30));
        assert_eq!(pause(Duration::ZERO), None);
    }
}
