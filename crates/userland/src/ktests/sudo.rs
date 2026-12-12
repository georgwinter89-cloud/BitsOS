//! STB: sudo and passwd with the real rights. Each case runs in a mount namespace of its own (busybox unshare -m,
//! as root) whose /boot, /etc and /run are fresh tmpfs mounts holding the test's password store, account files and
//! grants, so Georg's real store is never read or written; there `setuidgid user` drops to uid 1000 and the case
//! runs (a few cases run on as root: `passwd --first`, `setuidgid nobody`): sudo is the set-uid /bin/sudo of the
//! image and gets euid 0 from the kernel only. passwd reads the terminal: busybox `script` gives it a pty. Cases inside the
//! assistant's tree start the root shell held and put it into a fresh tree first (K5), as cl.settings.rules does.
//! Rerunnable: fresh scratch folders each run; nothing outside them changes.

use super::{SEC, SIGKILL, finish, need, scratch, start_as, text, wait_for};
use alloc::format;
use alloc::string::String;
use ktest::{TestResult, kassert, ktest};

/// libxcrypt 4.5.2's hash of "Georg" (user/lib/yescrypt/tests/libxcrypt.rs).
const HASH: &str = "$y$j9T$k2XAnEHBqQ1Ct2aMXFKNa/$8T/6ZPzmP6YqHRdz2WrbCOG7iIFddSihPkfr.2gsn8D";
const PASSWD: &str = "root:x:0:0:root:/root:/bin/sh\nuser:x:1000:1000:BitsOS programs:/data/home/1000:/bin/sh\nnobody:x:65534:65534:nobody:/:/bin/false\n";
const GROUP: &str = "root:x:0:\nwheel:x:998:user\nuser:x:1000:\nnobody:x:65534:\n";
const SUDOERS: &str = "root ALL=(ALL:ALL) ALL\n%wheel ALL=(ALL:ALL) ALL\n";

/// The namespace's setup; $1 the case (run by uid 1000), $2 the scratch folder.
const SETUP: &str = "set -e
mount -t tmpfs none /boot
mkdir -p /boot/BITSOS2/auth /boot/BITSOS2/mcp
if [ -f \"$2/shadow\" ]; then cp \"$2/shadow\" /boot/BITSOS2/auth/shadow; fi
if [ -f \"$2/grants\" ]; then cp \"$2/grants\" /boot/BITSOS2/mcp/grants; fi
mount -t tmpfs none /etc
cp \"$2/passwd\" \"$2/group\" \"$2/sudoers\" /etc/
chmod 440 /etc/sudoers
if [ -f \"$2/sudoers.fix\" ]; then sh \"$2/sudoers.fix\"; fi
mount -t tmpfs none /run
set +e
if [ \"$3\" = root ]; then exec sh -c \"$1\"; fi
exec setuidgid user sh -c \"$1\"
";

struct Case {
    dir: String,
}

impl Case {
    fn new(group: &str, shadow: Option<&str>, grants: Option<&str>) -> Result<Case, String> {
        let dir = scratch("sudo");
        let ns = vfs::root_ns();
        ns.mkdir_p_bytes(dir.as_bytes(), 0o755).map_err(|e| format!("mkdir {dir}: {e}"))?;
        let put = |n: &str, t: &str| ns.create_file_bytes(format!("{dir}/{n}").as_bytes(), 0o644, t.as_bytes()).map(|_| ()).map_err(|e| format!("{dir}/{n}: {e}"));
        put("setup.sh", SETUP)?;
        put("passwd", PASSWD)?;
        put("group", group)?;
        put("sudoers", SUDOERS)?;
        if let Some(s) = shadow {
            put("shadow", s)?;
        }
        if let Some(g) = grants {
            put("grants", g)?;
        }
        Ok(Case { dir })
    }

    /// After the files are in place, `fix` changes /etc/sudoers (as root, before the case runs).
    fn with_sudoers_fix(self, fix: &str) -> Result<Case, String> {
        vfs::root_ns().create_file_bytes(format!("{}/sudoers.fix", self.dir).as_bytes(), 0o644, fix.as_bytes()).map_err(|e| format!("sudoers.fix: {e}"))?;
        Ok(self)
    }

    /// `cmd` as uid 1000 in the namespace (`tree`: the whole run inside a fresh assistant tree): exit code and output.
    fn run(&self, cmd: &str, tree: bool) -> Result<(i32, String), String> {
        self.run_as(cmd, tree, "user")
    }

    /// `cmd` as root in the namespace (the cases only root can set up).
    fn run_root(&self, cmd: &str) -> Result<(i32, String), String> {
        self.run_as(cmd, false, "root")
    }

    fn run_as(&self, cmd: &str, tree: bool, who: &str) -> Result<(i32, String), String> {
        let setup = format!("{}/setup.sh", self.dir);
        let argv = ["unshare", "-m", "/bin/sh", setup.as_str(), cmd, self.dir.as_str(), who];
        let s = start_as("/bin/unshare", &argv, None, tree, Some(0))?;
        if tree {
            let entered = s.p.group().enter_tree(s.p.pid);
            s.p.release();
            if let Err(e) = entered {
                s.p.kill(SIGKILL);
                let _ = s.p.wait(Some(10 * SEC));
                return Err(format!("enter_tree: {e}"));
            }
        }
        let code = finish(&s, 60 * SEC)?;
        Ok((code, s.both()))
    }
}

fn shadow() -> String {
    format!("user:{HASH}:20000:0:99999:7:::\n")
}

fn needs() -> TestResult {
    for p in ["/bin/sudo", "/bin/passwd", "/bin/unshare", "/bin/setuidgid", "/bin/setpriv", "/bin/script"] {
        need(p)?;
    }
    let mode = vfs::root_ns().lookup("/bin/sudo").map_err(|e| format!("/bin/sudo: {e}"))?.inode.meta.mode();
    kassert!(mode & 0o7777 == 0o4755, "/bin/sudo has mode {:o}, not 4755 (xtask image SETUID)", mode & 0o7777);
    Ok(())
}

/// The password, the rules and the time stamps with the real rights.
fn rights() -> TestResult {
    needs()?;
    let c = Case::new(GROUP, Some(&shadow()), None)?;
    let (code, out) = c.run("id -u; echo Georg | sudo -S -p '' id -u; id -u", false)?;
    kassert!(code == 0 && out.starts_with("1000\n0\n1000\n"), "the right password ({code}):\n{out}");
    let (code, out) = c.run("echo georg | sudo -S -p '' id -u", false)?;
    kassert!(code == 1 && out.contains("Sorry, try again.") && out.contains("sudo: 1 incorrect password attempt") && !out.contains("\n0\n"), "a wrong password ({code}):\n{out}");
    let (code, out) = c.run("printf 'a\\nb\\nc\\n' | sudo -S -p '' id -u; echo Georg | sudo -S -p '' id -u", false)?;
    kassert!(code == 1 && out.contains("sudo: 3 incorrect password attempts") && out.contains("The account is locked due to 3 failed logins."), "three wrong ones lock ({code}):\n{out}");
    // 5 minutes per session (here: the parent shell, sudo's rule without a terminal); -k ends it.
    let (code, out) = c.run("echo Georg | sudo -S -p '' true && sudo -n id -u && sudo -k && sudo -n true", false)?;
    kassert!(code == 1 && out.contains("0\n") && out.contains("sudo: a password is required"), "time stamp and -k ({code}):\n{out}");
    let (code, out) = c.run("echo Georg | sudo -S -p '' -l", false)?;
    kassert!(code == 0 && out.contains("(ALL : ALL) ALL"), "sudo -l ({code}):\n{out}");
    // Not in wheel: not in the sudoers file (after the password, as sudo).
    let nowheel = Case::new("root:x:0:\nuser:x:1000:\nnobody:x:65534:\n", Some(&shadow()), None)?;
    let (code, out) = nowheel.run("echo Georg | sudo -S -p '' id -u", false)?;
    kassert!(code == 1 && out.contains("user is not in the sudoers file."), "without wheel ({code}):\n{out}");
    // No password set yet.
    let none = Case::new(GROUP, None, None)?;
    let (code, out) = none.run("echo Georg | sudo -S -p '' id -u", false)?;
    kassert!(code == 1 && out.contains("no password has been set yet"), "no store ({code}):\n{out}");
    // no_new_privs: the kernel gives no euid 0, sudo says why.
    let (code, out) = c.run("echo Georg | setpriv --nnp sudo -S -p '' id -u", false)?;
    kassert!(code == 1 && out.contains("effective uid is not 0"), "under no_new_privs ({code}):\n{out}");
    counted(&c)?;
    store_full()?;
    other_accounts()?;
    sudoers_refused()?;
    passwd_rights(&c)
}
ktest!("cl.sudo.rights", Safe, rights);

/// faillock's count with parallel guesses and with the caller's limits against it: never more than three.
fn counted(c: &Case) -> TestResult {
    let (code, out) = c.run("for i in 1 2 3 4; do (echo a | sudo -S -k -p '' true) & done; wait; echo Georg | sudo -S -p '' id -u", false)?;
    kassert!(code == 1 && out.contains("The account is locked due to 3 failed logins.") && !out.contains("\n0\n"), "four guesses at once ({code}):\n{out}");
    // RLIMIT_FSIZE 0 and SIGXFSZ ignored would make the tally's write fail; sudo lifts its own limits first.
    let (code, out) = c.run("ulimit -f 0; trap '' XFSZ; for i in 1 2 3; do echo a | sudo -S -p '' true; done; echo Georg | sudo -S -p '' id -u", false)?;
    kassert!(code == 1 && out.contains("The account is locked due to 3 failed logins.") && !out.contains("\n0\n"), "guesses under RLIMIT_FSIZE 0 ({code}):\n{out}");
    Ok(())
}

/// A /run uid 1000 filled (the tally's file is there, empty, so only its next line needs room): the tally cannot
/// take the failure line, so a right and a wrong password get the same
/// refusal before the hash is asked (pam_faillock writes its record first), and nothing runs as root.
fn store_full() -> TestResult {
    let c = Case::new(GROUP, Some(&shadow()), None)?;
    let try_pw = |pw: &str| format!("umount /run; mount -t tmpfs -o size=8k none /run; mkdir -m 1777 /run/fill; mkdir -m 700 /run/faillock; touch /run/faillock/user; chmod 600 /run/faillock/user; setuidgid user sh -c 'cat /dev/zero > /run/fill/x 2>/dev/null; echo {pw} | sudo -S -p \"\" id -u; echo rc=$?'");
    let (_, right) = c.run_root(&try_pw("Georg"))?;
    let (_, wrong) = c.run_root(&try_pw("falsch"))?;
    kassert!(right.contains("No space left on device") && right.contains("rc=1") && !right.contains("\n0\n") && !right.starts_with('0'), "the right password with a full /run:\n{right}");
    kassert!(right == wrong, "a full /run told the right password from the wrong one:\nright:\n{right}\nwrong:\n{wrong}");
    Ok(())
}

/// The one stored password is the account's: another account (nobody, as bitspkg's fetch runs) gets the same answer
/// for it as for a wrong one, never 'not in the sudoers file' after a right guess. A user without a rule who gave the
/// right password gets no time stamp: added to the rules afterwards, `sudo -n` still asks.
fn other_accounts() -> TestResult {
    let c = Case::new(GROUP, Some(&shadow()), None)?;
    let (_, right) = c.run_root("setuidgid nobody sh -c \"echo Georg | sudo -S -p '' id -u; echo rc=\\$?\"")?;
    let (_, wrong) = c.run_root("setuidgid nobody sh -c \"echo falsch | sudo -S -p '' id -u; echo rc=\\$?\"")?;
    kassert!(right.contains("rc=1") && right.contains("1 incorrect password attempt") && !right.contains("sudoers") && !right.contains("\n0\n"), "nobody with the account's password:\n{right}");
    kassert!(right == wrong, "nobody's right guess answered otherwise than a wrong one:\nright:\n{right}\nwrong:\n{wrong}");
    let nowheel = Case::new("root:x:0:\nwheel:x:998:\nuser:x:1000:\nnobody:x:65534:\n", Some(&shadow()), None)?;
    let cmd = "mkfifo -m 666 /run/a /run/b; \
        (setuidgid user sh -c \"echo Georg | sudo -S -p '' id -u; echo first=\\$?; echo > /run/a; read x < /run/b; sudo -n id -u; echo then=\\$?\") & \
        read x < /run/a; sed -i 's/^wheel:x:998:$/wheel:x:998:user/' /etc/group; echo > /run/b; wait";
    let (_, out) = nowheel.run_root(cmd)?;
    kassert!(out.contains("user is not in the sudoers file.") && out.contains("first=1") && out.contains("a password is required") && out.contains("then=1") && !out.contains("\n0\n"), "a user without a rule kept a time stamp:\n{out}");
    Ok(())
}

/// An /etc/sudoers others may write or that is not root's is no source: nothing runs, also with the password.
fn sudoers_refused() -> TestResult {
    for (fix, says) in [("chmod 666 /etc/sudoers", "is world writable"), ("chown 1000 /etc/sudoers", "is owned by uid 1000, should be 0")] {
        let c = Case::new(GROUP, Some(&shadow()), None)?.with_sudoers_fix(fix)?;
        let (code, out) = c.run("echo Georg | sudo -S -p '' id -u", false)?;
        kassert!(code == 1 && out.contains(says) && out.contains("no valid sudoers sources found") && !out.contains("\n0\n") && !out.starts_with('0'), "{fix} ({code}):\n{out}");
    }
    Ok(())
}

/// passwd with the real rights: uid 1000 through a terminal (busybox script's pty) must give the current password,
/// a wrong one changes nothing and counts in sudo's tally; other accounts are refused; `--first` without a terminal
/// ends at once.
fn passwd_rights(c: &Case) -> TestResult {
    let pw = "script -q -c passwd /dev/null";
    let (_, out) = c.run(&format!("printf 'falsch\\n' | {pw}; echo Georg | sudo -k -S -p '' id -u"), false)?;
    kassert!(out.contains("passwd: Authentication token manipulation error") && out.contains("passwd: password unchanged") && out.contains("\n0\n"), "a wrong current password changed it:\n{out}");
    let (_, out) = c.run(&format!("printf 'Georg\\nneu-1234\\nneu-1234\\n' | {pw}; echo Georg | sudo -k -S -p '' id -u; echo neu-1234 | sudo -k -S -p '' id -u"), false)?;
    kassert!(out.contains("passwd: password updated successfully") && out.contains("1 incorrect password attempt") && out.contains("\n0\n"), "the right current password, then the new one:\n{out}");
    let (code, out) = c.run(&format!("for i in 1 2 3; do printf 'x\\n' | {pw}; done; echo Georg | sudo -S -p '' id -u"), false)?;
    kassert!(code == 1 && out.contains("The account is locked due to 3 failed logins.") && !out.contains("\n0\n"), "three wrong ones through passwd lock sudo too ({code}):\n{out}");
    let (_, out) = c.run("passwd root; echo r1=$?; passwd x; echo r2=$?", false)?;
    kassert!(out.contains("You may not view or modify password information for root.") && out.contains("r1=1"), "uid 1000 and root's account:\n{out}");
    kassert!(out.contains("passwd: user 'x' does not exist") && out.contains("r2=1"), "uid 1000 and an unknown account:\n{out}");
    let (_, out) = c.run_root("setuidgid nobody passwd < /dev/null; echo r3=$?")?;
    kassert!(out.contains("passwd: Authentication token manipulation error") && out.contains("r3=1"), "nobody has no sudo password to change:\n{out}");
    let none = Case::new(GROUP, None, None)?;
    let t0 = time::now_ns();
    let (_, out) = none.run_root("passwd --first < /dev/null; echo r4=$?")?;
    let took = (time::now_ns() - t0) / SEC;
    kassert!(out.contains("r4=1") && out.contains("a terminal is required") && took < 20, "passwd --first without a terminal ({took} s):\n{out}");
    Ok(())
}

/// The assistant's tree: never asked for the password, sudo only while Georg's grant runs; root in the tree still
/// cannot touch the password's folder.
fn tree() -> TestResult {
    needs()?;
    let now = time::wall::realtime_ns().ok_or("no wall clock")? as i64 / 1_000_000_000;
    let c = Case::new(GROUP, Some(&shadow()), None)?;
    let (code, out) = c.run("echo Georg | sudo -S id -u", true)?;
    kassert!(code == 1 && out.contains("Strg+Alt+G") && !out.contains("[sudo]") && !out.contains("\n0\n"), "the tree without a grant ({code}):\n{out}");
    let granted = Case::new(GROUP, Some(&shadow()), Some(&format!("sudo {} {}\n", now + 3600, now - 10)))?;
    let (code, out) = granted.run("sudo -n id -u", true)?;
    kassert!(code == 0 && out.starts_with("0\n"), "the tree with a grant ({code}):\n{out}");
    let (code, out) = granted.run("sudo -n id -u", false)?;
    kassert!(code == 1 && out.contains("a password is required"), "the grant is the tree's only, Georg's shell still asks ({code}):\n{out}");
    let (code, out) = granted.run("passwd", true)?;
    kassert!(code == 1 && out.contains("never types the password"), "passwd from the tree ({code}):\n{out}");
    let ended = Case::new(GROUP, Some(&shadow()), Some(&format!("sudo {} {}\n", now - 5, now - 3600)))?;
    let (code, out) = ended.run("sudo -n id -u", true)?;
    kassert!(code == 1 && out.contains("Strg+Alt+G"), "an ended grant ({code}):\n{out}");
    // Root in the tree (the boot view, no namespace): the guard keeps the password's folder.
    let s = start_as("/bin/sh", &["sh", "-c", "mkdir -p /boot/BITSOS2/auth 2>&1; touch /boot/BITSOS2/auth/x 2>&1; echo done"], None, true, Some(0))?;
    let entered = s.p.group().enter_tree(s.p.pid);
    s.p.release();
    entered.map_err(|e| format!("enter_tree: {e}"))?;
    let code = finish(&s, 20 * SEC)?;
    let out = s.both();
    kassert!(code == 0 && out.contains("done") && out.contains("Operation not permitted") && vfs::root_ns().lookup("/boot/BITSOS2/auth/x").is_err(), "root in the tree changed the password's folder:\n{out}");
    Ok(())
}
ktest!("cl.sudo.tree", Safe, tree);

/// A7 through sudo: the settings page's helper (`sudo -k -S -p '' /bin/settings ...`, pkexec's way) changes a system
/// setting with the right password and leaves it with a wrong one; without sudo uid 1000 is refused.
fn settings() -> TestResult {
    needs()?;
    need("/bin/settingsd")?;
    need("/bin/settings")?;
    let dir = scratch("sudo-settings");
    let ns = vfs::root_ns();
    for d in ["", "/stick", "/fb", "/sys"] {
        ns.mkdir_p_bytes(format!("{dir}{d}").as_bytes(), 0o755).map_err(|e| format!("mkdir {dir}{d}: {e}"))?;
    }
    let sock = format!("{dir}/s.sock");
    let (stick, fb, sys) = (format!("{dir}/stick"), format!("{dir}/fb"), format!("{dir}/sys"));
    let argv = ["settingsd", "serve", "--stick", &stick, "--fallback", &fb, "--sys", &sys, "--socket", &sock, "--no-mcp"];
    let d = start_as("/bin/settingsd", &argv, None, false, Some(0))?;
    let r = (|| -> TestResult {
        kassert!(wait_for(10 * SEC, || ns.lookup(&sock).is_ok()), "no socket {sock}:\n{}", d.both());
        let c = Case::new(GROUP, Some(&shadow()), None)?;
        let set = |pw: &str, v: &str| format!("echo {pw} | sudo -k -S -p '' /bin/settings --socket {sock} --json set kernel.console_log {v}");
        let get = format!("/bin/settings --socket {sock} --json get kernel.console_log");
        let (code, out) = c.run(&format!("/bin/settings --socket {sock} --json set kernel.console_log off"), false)?;
        kassert!(code == 1 && out.contains("needs_root"), "uid 1000 without sudo ({code}):\n{out}");
        let (code, out) = c.run(&format!("{}; {get}", set("falsch", "off")), false)?;
        kassert!(out.contains("incorrect password attempt") && out.contains("\"value\":\"warn\""), "a wrong password changed it ({code}):\n{out}");
        let (code, out) = c.run(&format!("{} && {get}", set("Georg", "off")), false)?;
        kassert!(code == 0 && out.contains("\"value\":\"off\""), "the right password ({code}):\n{out}");
        // The desktop helper's own form (bitscomp sudo_helper::argv): `--`, `raw` and the page's request line.
        let line = r#"{"op":"set","key":"kernel.console_log","value":"warn","source":"einstellungen"}"#;
        let (code, out) = c.run(&format!("echo Georg | sudo -k -S -p '' -- /bin/settings --socket {sock} --json raw '{line}' && {get}"), false)?;
        kassert!(code == 0 && out.contains("\"value\":\"warn\""), "the helper's form ({code}):\n{out}");
        kassert!(!d.p.has_exited(), "settingsd ended: {:?}\n{}", d.p.status(), d.both());
        klog::event!(Info, "ul", "test.sudo_settings", daemon_lines = text(&d.err).lines().count());
        Ok(())
    })();
    d.p.kill(SIGKILL);
    let _ = d.p.wait(Some(10 * SEC));
    r
}
ktest!("cl.sudo.settings", Safe, settings);
