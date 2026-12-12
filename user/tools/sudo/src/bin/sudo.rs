//! /bin/sudo (set-uid root): `sudo [-S] [-p prompt] [-u user] [-i|-s] [-k|-K|-v|-l|-n] [--] [command ...]` as Arch's
//! sudo behaves with its default sudoers (lib.rs says how it is built). Exit 1 on every refusal, with sudo's words.
#![forbid(unsafe_code)]

use bitsinstall::auth::{self, Secret};
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::ExitCode;
use sudo::faillock::{self, Verdict};
use sudo::msg::Lang;
use sudo::pass::{self, Got};
use sudo::state::Held;
use sudo::users::{self, User};
use sudo::{env, log, sudoers, sys, ts};

#[derive(Default)]
struct Opts {
    stdin: bool,
    prompt: Option<String>,
    user: Option<String>,
    login: bool,
    shell: bool,
    reset: bool,
    reset_all: bool,
    validate: bool,
    list: bool,
    non_interactive: bool,
    cmd: Vec<OsString>,
}

const USAGE: &str = "usage: sudo -h | -K | -k | -V\nusage: sudo -v [-knS] [-p prompt] [-u user]\nusage: sudo -l [-knS] [-p prompt] [-u user]\nusage: sudo [-knS] [-i | -s] [-p prompt] [-u user] [command [arg ...]]";

enum Parsed {
    Run(Opts),
    Help,
    Version,
    Bad(String),
}

fn parse(args: Vec<OsString>) -> Parsed {
    let mut o = Opts::default();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let b = a.as_bytes();
        if b == b"--" {
            o.cmd.extend(it);
            break;
        }
        if b.len() < 2 || b[0] != b'-' {
            o.cmd.push(a);
            o.cmd.extend(it);
            break;
        }
        let flags = &b[1..];
        for (i, f) in flags.iter().enumerate() {
            match f {
                b'S' => o.stdin = true,
                b'i' => o.login = true,
                b's' => o.shell = true,
                b'k' => o.reset = true,
                b'K' => o.reset_all = true,
                b'v' => o.validate = true,
                b'l' => o.list = true,
                b'n' => o.non_interactive = true,
                b'h' => return Parsed::Help,
                b'V' => return Parsed::Version,
                b'p' | b'u' => {
                    let rest = &flags[i + 1..];
                    let v = if rest.is_empty() {
                        match it.next() {
                            Some(v) => v,
                            None => return Parsed::Bad(format!("option requires an argument -- '{}'", *f as char)),
                        }
                    } else {
                        OsString::from_vec(rest.to_vec())
                    };
                    let v = v.to_string_lossy().into_owned();
                    if *f == b'p' { o.prompt = Some(v) } else { o.user = Some(v) }
                    break;
                }
                other => return Parsed::Bad(format!("invalid option -- '{}'", *other as char)),
            }
        }
    }
    if o.login && o.shell {
        return Parsed::Bad(String::from("you may not specify both the -i and -s options"));
    }
    Parsed::Run(o)
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("sudo: {msg}");
    ExitCode::from(1)
}

fn read_root_file(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}

/// Field 22 of /proc/<pid>/stat: when the process started (the time stamp's key tells sessions apart by it).
fn start_of(pid: u32) -> Result<u64, String> {
    let p = format!("/proc/{pid}/stat");
    let s = std::fs::read_to_string(&p).map_err(|e| format!("{p}: {e}"))?;
    ts::start_time(&s).ok_or_else(|| format!("{p}: no start time"))
}

/// The terminal of this session: the first of fds 0..2 that is one, its path and the session id.
fn tty_of_session() -> Option<(String, u32)> {
    // The descriptors themselves are asked: opening /proc/self/fd/N again would wait on a pipe without a writer.
    let fd = [sys::isatty(&std::io::stdin()), sys::isatty(&std::io::stdout()), sys::isatty(&std::io::stderr())].iter().position(|t| *t)?;
    let path = std::fs::read_link(format!("/proc/self/fd/{fd}")).ok()?.to_string_lossy().into_owned();
    Some((path, sys::sid()))
}

/// The time stamp's key (`ts::key`). None when the start time of the session's leader (or the parent) cannot be
/// read: then no time stamp is used or kept and the password is asked every time; the reason is said.
fn ts_key() -> Option<String> {
    let key = match tty_of_session() {
        Some((path, sid)) => start_of(sid).map(|start| ts::key(Some((&path, sid, start)), (0, 0))),
        None => {
            let ppid = sys::ppid();
            start_of(ppid).map(|start| ts::key(None, (ppid, start)))
        }
    };
    key.inspect_err(|why| eprintln!("sudo: {why}: no time stamp, the password is asked every time")).ok()
}

/// Whether `key`'s time stamp runs now. A time stamp that cannot be read counts as none (said): the password is asked.
fn fresh(user: &str, key: Option<&str>) -> bool {
    let Some(key) = key else { return false };
    match Held::open(ts::DIR, user).and_then(|mut h| h.read()) {
        Ok(t) => ts::valid(&t, key, sys::boottime()),
        Err(why) => {
            eprintln!("sudo: {why}");
            false
        }
    }
}

/// The user's time stamps changed by `f` (text, now), under the file's lock.
fn ts_change(user: &str, f: impl FnOnce(&str, i64) -> String) -> Result<(), String> {
    let mut h = Held::open(ts::DIR, user)?;
    let t = h.read()?;
    h.write(&f(&t, sys::boottime()))
}

fn expand_prompt(p: &str, user: &User, target: &User, host: &str) -> String {
    let mut out = String::new();
    let mut chars = p.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('p') | Some('u') => out.push_str(&user.name),
            Some('U') => out.push_str(&target.name),
            Some('h') => out.push_str(host.split('.').next().unwrap_or(host)),
            Some('H') => out.push_str(host),
            Some('%') => out.push('%'),
            Some(o) => {
                out.push('%');
                out.push(o);
            }
            None => out.push('%'),
        }
    }
    out
}

/// What one run logs (sudo's line fields).
struct Log {
    user: String,
    target: String,
    tty: String,
    pwd: String,
    cmd: String,
}

impl Log {
    fn write(&self, pri: u8, why: Option<&str>) {
        kmsg(&log::line(pri, &self.user, why, &self.tty, &self.pwd, &self.target, &self.cmd));
    }
}

/// A line to the kernel log, which the journal keeps.
fn kmsg(line: &str) {
    if let Err(e) = std::fs::OpenOptions::new().write(true).open("/dev/kmsg").and_then(|mut f| f.write_all(line.as_bytes())) {
        eprintln!("sudo: /dev/kmsg: {e}");
    }
}

/// Where sudoers' lecture=once remembers a user was lectured (Arch: /var/db/sudo/lectured): beside the password.
fn lectured_path(user: &str) -> String {
    format!("{}/lectured/{user}", auth::DIR)
}

/// The lecture before a user's first prompt, until a password was right once. True: it was shown now.
fn lecture(lang: Lang, user: &str) -> bool {
    match std::fs::exists(lectured_path(user)) {
        Ok(true) => return false,
        Ok(false) => {}
        Err(e) => eprintln!("sudo: {}: {e}", lectured_path(user)),
    }
    eprint!("{}", lang.lecture());
    true
}

fn set_lectured(user: &str) {
    use std::os::unix::fs::DirBuilderExt;
    let p = lectured_path(user);
    let dir = format!("{}/lectured", auth::DIR);
    if let Err(e) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).and_then(|_| std::fs::write(&p, "")) {
        eprintln!("sudo: {p}: {e}");
    }
}

/// sudo's authentication: three tries, a pause after each wrong one, faillock's count under its lock. While the
/// lock holds, Arch's PAM stack still asks (pam_faillock `preauth` is `required`, not `requisite`): faillock's lines,
/// the prompt, and the try fails unchecked. Ok(()) once right.
///
/// The one stored password is `auth::ACCOUNT`'s (Linux: each user's own). A caller of another account (nobody, under
/// which bitspkg's fetch runs) is asked as sudo asks but its tries fail unchecked, as against a locked shadow entry:
/// the same lines and pauses, nothing counted in the account's tally, and never an answer that tells a right guess.
fn authenticate(o: &Opts, lang: Lang, user: &User, prompt: &str, l: &Log) -> Result<(), ExitCode> {
    let hash = match auth::stored(&auth::on_stick()) {
        Ok(Some(h)) => h,
        Ok(None) => return Err(fail(lang.no_password_set())),
        Err(why) => return Err(fail(&lang.store_unreadable(&why))),
    };
    if o.non_interactive {
        return Err(fail(lang.password_required()));
    }
    let own = user.name == auth::ACCOUNT;
    let lectured = lecture(lang, &user.name);
    let mut wrong = 0;
    while wrong < sudo::TRIES {
        match if own { faillock::locked_now(auth::ACCOUNT) } else { Ok(None) } {
            Ok(Some(left)) => {
                eprintln!("{}", lang.lock_lines(left));
                kmsg(&log::faillock_locked(&user.name));
            }
            Ok(None) => {}
            Err(why) => return Err(fail(&why)),
        }
        let got = if o.stdin { pass::from_stdin(prompt, sudo::PASSWD_TIMEOUT_MS) } else { pass::from_tty(prompt, sudo::PASSWD_TIMEOUT_MS) };
        let secret: Secret = match got {
            Ok(Got::Password(s)) => s,
            Ok(Got::NoTerminal) => return Err(fail(lang.terminal_required())),
            Ok(Got::TimedOut) => {
                eprintln!("sudo: {}", lang.timed_out());
                attempts(lang, wrong, l);
                return Err(ExitCode::from(1));
            }
            Ok(Got::Eof) => {
                if wrong == 0 {
                    eprintln!("sudo: {}", lang.no_password_given());
                }
                attempts(lang, wrong, l);
                return Err(ExitCode::from(1));
            }
            Err(why) => return Err(fail(&why)),
        };
        let verdict = if own { faillock::try_password(auth::ACCOUNT, &hash, &secret) } else { Ok(Verdict::Wrong) };
        match verdict {
            Ok(Verdict::Right) => {
                if lectured {
                    set_lectured(&user.name);
                }
                return Ok(());
            }
            Ok(Verdict::Wrong | Verdict::Locked(_)) => {}
            Err(why) => {
                attempts(lang, wrong, l);
                return Err(fail(&why));
            }
        }
        drop(secret);
        wrong += 1;
        std::thread::sleep(std::time::Duration::from_millis(sudo::FAIL_DELAY_MS));
        if wrong < sudo::TRIES {
            eprintln!("{}", lang.sorry());
        }
    }
    attempts(lang, wrong, l);
    Err(ExitCode::from(1))
}

/// The count of wrong passwords, said and logged (sudo's `log_failure`).
fn attempts(lang: Lang, wrong: u32, l: &Log) {
    if wrong > 0 {
        eprintln!("sudo: {}", lang.attempts(wrong));
        l.write(log::ALERT, Some(&log::attempts(wrong)));
    }
}

/// What runs: the program, its argv[0] and its arguments.
struct Plan {
    prog: PathBuf,
    argv0: OsString,
    args: Vec<OsString>,
}

/// The command as sudo will run it; Err(word): the command is not found (said after the password, as sudo does).
fn plan(o: &Opts, user: &User, target: &User) -> Result<Option<Plan>, String> {
    if o.login || o.shell {
        let sh: OsString = if o.shell { env::shell_for_s(std::env::var_os("SHELL"), user) } else { target.shell.clone().into() };
        let base = std::path::Path::new(&sh).file_name().map(|b| b.to_os_string()).unwrap_or_else(|| sh.clone());
        let argv0 = if o.login {
            let mut a = OsString::from("-");
            a.push(&base);
            a
        } else {
            base
        };
        let args = if o.cmd.is_empty() { Vec::new() } else { vec![OsString::from("-c"), OsString::from(env::shell_text(&o.cmd))] };
        return Ok(Some(Plan { prog: sh.into(), argv0, args }));
    }
    let Some(first) = o.cmd.first() else { return Ok(None) };
    let exe = |p: &std::path::Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0);
    match env::find_in_path(first, std::env::var_os("PATH").as_ref(), exe) {
        Some(prog) => Ok(Some(Plan { prog, argv0: first.clone(), args: o.cmd[1..].to_vec() })),
        None => Err(first.to_string_lossy().into_owned()),
    }
}

/// The COMMAND field of the log line.
fn logged(o: &Opts, plan: &Result<Option<Plan>, String>) -> String {
    match plan {
        _ if o.list => String::from("list"),
        _ if o.validate => String::from("validate"),
        Ok(Some(p)) => std::iter::once(p.prog.display().to_string()).chain(p.args.iter().map(|a| a.to_string_lossy().into_owned())).collect::<Vec<_>>().join(" "),
        Ok(None) => String::new(),
        Err(word) => word.clone(),
    }
}

fn main() -> ExitCode {
    let lang = Lang::from_env(|k| std::env::var(k).ok());
    let o = match parse(std::env::args_os().skip(1).collect()) {
        Parsed::Run(o) => o,
        Parsed::Help => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Parsed::Version => {
            println!("Sudo version 1.9.17p2 (BitsOS: sudo-rs's way, no PAM)");
            return ExitCode::SUCCESS;
        }
        Parsed::Bad(why) => {
            eprintln!("sudo: {why}\n{USAGE}");
            return ExitCode::from(1);
        }
    };
    let (ruid, euid, _) = sys::ids();
    if euid != 0 {
        eprintln!("sudo: {}", lang.effective_uid("/bin/sudo"));
        eprintln!("sudo: {}", lang.effective_uid_why());
        return ExitCode::from(1);
    }
    let limits = match sys::unlimit() {
        Ok(l) => l,
        Err(why) => return fail(&why),
    };
    let (passwd, group) = match (read_root_file(sudo::PASSWD), read_root_file(sudo::GROUP)) {
        (Ok(p), Ok(g)) => (users::parse_passwd(&p), users::parse_group(&g)),
        (Err(e), _) | (_, Err(e)) => return fail(&e),
    };
    let Some(user) = passwd.iter().find(|u| u.uid == ruid).cloned() else { return fail("you do not exist in the passwd database") };
    let rules = match load_sudoers(lang) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let key = ts_key();
    if o.reset_all || (o.reset && o.cmd.is_empty() && !o.validate && !o.list && !o.login && !o.shell) {
        let r = match (&key, o.reset_all) {
            (_, true) => ts_change(&user.name, |_, _| String::new()),
            (Some(k), false) => ts_change(&user.name, |t, now| ts::removed(t, k, now)),
            (None, false) => Ok(()),
        };
        return match r {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => fail(&why),
        };
    }
    let target_name = o.user.clone().unwrap_or_else(|| String::from("root"));
    let target = match passwd.iter().find(|u| u.name == target_name || target_name.strip_prefix('#').and_then(|n| n.parse().ok()) == Some(u.uid)) {
        Some(t) => t.clone(),
        None => return fail(&lang.unknown_user(&target_name)),
    };
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").map_or_else(|_| String::from("localhost"), |h| h.trim().to_string());
    let matched = sudoers::matching(&rules, &user, &group);
    let planned = plan(&o, &user, &target);
    let l = Log {
        user: user.name.clone(),
        target: target.name.clone(),
        tty: tty_of_session().map_or_else(|| String::from("unknown"), |(p, _)| p.trim_start_matches("/dev/").to_string()),
        pwd: std::env::current_dir().map_or_else(|_| String::from("?"), |d| d.display().to_string()),
        cmd: logged(&o, &planned),
    };
    let in_tree = bitstree::of_pid(std::process::id()).inside();
    if in_tree {
        // The assistant's tree: never a password, only Georg's time grant.
        if !tree_granted() {
            eprintln!("sudo: {}", lang.tree_without_grant());
            eprintln!("sudo: {}", lang.tree_no_password());
            l.write(log::ALERT, Some(log::TREE_WITHOUT_GRANT));
            return ExitCode::from(1);
        }
    } else if ruid != 0 && !matched.iter().any(|r| r.nopasswd) {
        if o.reset || !fresh(&user.name, key.as_deref()) {
            let prompt = expand_prompt(o.prompt.as_deref().unwrap_or(&lang.prompt("%p")), &user, &target, &host);
            if let Err(code) = authenticate(&o, lang, &user, &prompt, &l) {
                return code;
            }
        }
        // sudoers' `timestamp_update`: every passed check of a user the rules allow starts the 5 minutes again
        // (`sudo -v` extends them); a user without a rule gets no record (sudoers checks VALIDATE_SUCCESS first).
        if let (false, false, Some(k)) = (o.reset, matched.is_empty(), &key)
            && let Err(why) = ts_change(&user.name, |t, now| ts::updated(t, k, now))
        {
            eprintln!("sudo: {why}");
        }
    }
    if matched.is_empty() {
        eprintln!("{}", lang.not_in_sudoers(&user.name));
        l.write(log::ALERT, Some(log::NOT_IN_SUDOERS));
        return ExitCode::from(1);
    }
    if o.list {
        println!("{}", lang.may_run(&user.name, &host));
        for r in &matched {
            println!("    ({}) {}ALL", r.runas, if r.nopasswd { "NOPASSWD: " } else { "" });
        }
        return ExitCode::SUCCESS;
    }
    if o.validate {
        return ExitCode::SUCCESS;
    }
    match planned {
        Ok(Some(p)) => {
            let mut cmd = std::process::Command::new(&p.prog);
            cmd.arg0(&p.argv0).args(&p.args).env_clear().envs(env::environment(std::env::vars_os(), &user, &target, &l.cmd));
            if o.login {
                cmd.current_dir(&target.home);
            }
            run(cmd, &p.prog, lang, &target, &users::groups_of(&target, &group), &l, &limits)
        }
        Ok(None) => {
            eprintln!("{USAGE}");
            ExitCode::from(1)
        }
        Err(word) => {
            l.write(log::ALERT, Some("command not found"));
            fail(&lang.command_not_found(&word))
        }
    }
}

/// The rules of /etc/sudoers: root's file, not writable by others, every line understood.
fn load_sudoers(lang: Lang) -> Result<Vec<sudoers::Rule>, ExitCode> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(sudo::SUDOERS).map_err(|e| fail(&format!("{}: {e}", sudo::SUDOERS)))?;
    if m.uid() != 0 {
        eprintln!("sudo: {}", lang.owned_wrong(sudo::SUDOERS, m.uid()));
        return Err(fail(lang.no_sources()));
    }
    if m.mode() & 0o002 != 0 {
        eprintln!("sudo: {}", lang.world_writable(sudo::SUDOERS));
        return Err(fail(lang.no_sources()));
    }
    let text = read_root_file(sudo::SUDOERS).map_err(|e| fail(&e))?;
    sudoers::parse(&text).map_err(|line| {
        eprintln!("sudo: {}", lang.parse_error(sudo::SUDOERS, line));
        fail(lang.no_sources())
    })
}

/// Whether Georg's time grant `sudo` (Strg+Alt+G, kept by bitsinstall on the stick) runs now.
fn tree_granted() -> bool {
    use bitsinstall::store::{DIR, FileKeep, MOUNT};
    let keep = FileKeep::on_stick(std::path::Path::new(DIR), std::path::Path::new(MOUNT));
    match keep.load(auth::STICK_WAIT) {
        Ok(g) => g.covering(mcp_wire::installer::Kind::Sudo, bitsinstall::hub::unix_now()).is_some(),
        Err(why) => {
            eprintln!("sudo: the grants cannot be read: {why}");
            false
        }
    }
}

/// The command as `target`: logged, the ids changed (sudo's `set_perms`), the caller's limits back, then exec.
fn run(mut cmd: std::process::Command, prog: &std::path::Path, lang: Lang, target: &User, groups: &[u32], l: &Log, limits: &sys::Limits) -> ExitCode {
    l.write(log::NOTICE, None);
    if let Err(why) = sys::become_user(target.uid, target.gid, groups) {
        return fail(&why);
    }
    sys::umask_join(0o022);
    if let Err(why) = limits.restore() {
        return fail(&why);
    }
    let e = cmd.exec();
    fail(&format!("{}: {e}", lang.not_executable(&prog.display().to_string())))
}
