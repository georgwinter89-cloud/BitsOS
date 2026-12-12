//! STB: the settings pages' root helper, as pkexec does it on a Linux desktop: the one change settingsd refused as
//! `needs_root` is sent again by `/bin/sudo -k -S -p '' /bin/settings --json raw <line>`, the password on sudo's
//! standard input (a pipe, then closed; the `Hidden` is wiped). `-k`: asked every time, no time stamp is kept or
//! used (pkexec asks each time too). sudo decides; this helper only knows the exact request the page made.
//! A thread per change; its result comes back through a calloop channel (`App::sudo_done`).

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use mcpreg::Json;
use smithay::reexports::calloop::LoopHandle;
use smithay::reexports::calloop::channel::{self, Sender};

use crate::settings_write::{Done, Hidden, Req, answer, request_line};
use crate::state::App;

pub const SUDO: &str = "/bin/sudo";
pub const SETTINGS: &str = "/bin/settings";
/// sudo's pause after a wrong password (2 s) plus settingsd's 5 s, with room: then the page hears "no answer" and
/// the helper is ended where bitscomp may end it (`finish`).
const WAIT: Duration = Duration::from_secs(20);

/// How the helper ended.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// settingsd answered (the page's line).
    Answer(Done),
    WrongPassword,
    NoPassword,
    Failed(String),
}

pub struct RootDone {
    pub pid: u32,
    pub outcome: Outcome,
}

pub struct Helper {
    tx: Sender<RootDone>,
}

pub fn start(handle: &LoopHandle<'static, App>) -> Result<Helper, String> {
    let (tx, rx) = channel::channel::<RootDone>();
    handle
        .insert_source(rx, |ev, _, app| {
            if let channel::Event::Msg(m) = ev {
                app.sudo_done(m);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Helper { tx })
}

/// The arguments after `sudo`: no option a page could change, the request line last.
pub fn argv(line: &str) -> Vec<String> {
    ["-k", "-S", "-p", "", "--", SETTINGS, "--json", "raw", line].iter().map(|s| s.to_string()).collect()
}

/// What sudo's and the client's output mean (`code`: the exit status; sudo's words come in C.UTF-8).
pub fn outcome(pid: u32, r: &Req, code: Option<i32>, out: &str, err: &str) -> Outcome {
    if err.contains("incorrect password attempt") {
        return Outcome::WrongPassword;
    }
    if err.contains("no password has been set yet") {
        return Outcome::NoPassword;
    }
    match Json::parse(out.trim()) {
        Ok(j) => Outcome::Answer(answer(pid, r, &j)),
        Err(_) => Outcome::Failed(format!("exit {code:?}: {}", err.lines().last().unwrap_or("").chars().take(200).collect::<String>())),
    }
}

fn run(line: &str, password: &Hidden) -> Result<(Option<i32>, String, String), String> {
    let mut child = Command::new(SUDO)
        .args(argv(line))
        .env_clear()
        .env("PATH", "/bin")
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{SUDO}: {e}"))?;
    if let Some(mut i) = child.stdin.take() {
        let mut bytes = Vec::with_capacity(password.secret().len() + 1);
        bytes.extend_from_slice(password.secret().as_bytes());
        bytes.push(b'\n');
        let w = i.write_all(&bytes);
        crate::settings_write::wipe_bytes(&mut bytes);
        if let Err(e) = w {
            reap_later(child);
            return Err(format!("sudo's input: {e}"));
        }
    }
    finish(child, WAIT)
}

/// Waits at most `wait` for the child's end, then its output. A child still there is ended in a thread of its own:
/// once sudo has checked the password it runs /bin/settings as root, which bitscomp (uid 1000) may not kill, and a
/// wait for it could last as long as settingsd or the stick hang; the page hears at once instead.
fn finish(mut child: Child, wait: Duration) -> Result<(Option<i32>, String, String), String> {
    let end = Instant::now() + wait;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() >= end => {
                reap_later(child);
                return Err(format!("sudo did not end within {} s", wait.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                reap_later(child);
                return Err(e.to_string());
            }
        }
    };
    let (mut out, mut err) = (String::new(), String::new());
    if let Some(mut o) = child.stdout.take() {
        o.read_to_string(&mut out).map_err(|e| e.to_string())?;
    }
    if let Some(mut e) = child.stderr.take() {
        e.read_to_string(&mut err).map_err(|e| e.to_string())?;
    }
    Ok((status.code(), out, err))
}

/// `spawn::end_child` (kill, then reap) where waiting does not hold anyone up.
fn reap_later(mut child: Child) {
    let started = std::thread::Builder::new().name("bitscomp-sudo-reap".into()).spawn(move || crate::spawn::end_child(&mut child, "sudo.helper_end_failed"));
    if let Err(e) = started {
        crate::report::warn("sudo.helper_end_failed", &format!("step=thread err={}", svcevents::q(&e.to_string())));
    }
}

impl Helper {
    /// The change `r` of page `pid` again as root, with `password`.
    pub fn send(&self, pid: u32, r: Req, password: Hidden) -> Result<(), String> {
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("bitscomp-sudo".into())
            .spawn(move || {
                let line = request_line(&r);
                let outcome = match run(&line, &password) {
                    Ok((code, out, err)) => outcome(pid, &r, code, &out, &err),
                    Err(why) => Outcome::Failed(why),
                };
                drop(password);
                if tx.send(RootDone { pid, outcome }).is_err() {
                    eprintln!("bitscomp: sudo helper: the desktop is gone");
                }
            })
            .map(|_| ())
            .map_err(|e| format!("sudo helper: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The helper runs `sudo -k -S -p '' -- /bin/settings --json raw <line>` with the page's request line and nothing else.
    #[test]
    fn the_helper_sends_exactly_the_pages_request() {
        let r = Req::Set { key: "kernel.console_log".into(), value: Json::str("off"), confirmed: false };
        let line = request_line(&r);
        let a = argv(&line);
        assert_eq!(a[..8], ["-k", "-S", "-p", "", "--", SETTINGS, "--json", "raw"]);
        assert_eq!(a[8], line);
        assert_eq!(a.len(), 9, "nothing else a page could change");
    }

    /// What sudo said is read as a wrong password, no password yet, settings' answer or a failure.
    #[test]
    fn what_sudo_said() {
        let r = Req::Set { key: "kernel.console_log".into(), value: Json::str("off"), confirmed: false };
        assert_eq!(outcome(3, &r, Some(1), "", "Sorry, try again.\nsudo: 1 incorrect password attempt\n"), Outcome::WrongPassword);
        assert_eq!(outcome(3, &r, Some(1), "", "sudo: no password has been set yet: ...\n"), Outcome::NoPassword);
        match outcome(3, &r, Some(0), "{\"ok\":true,\"key\":\"kernel.console_log\"}\n", "") {
            Outcome::Answer(d) => assert!(d.ok && d.pid == 3 && d.key.as_deref() == Some("kernel.console_log")),
            o => panic!("{o:?}"),
        }
        match outcome(3, &r, Some(1), "{\"ok\":false,\"error\":\"bad_value\",\"message\":\"nein\"}", "") {
            Outcome::Answer(d) => assert!(!d.ok && d.text.contains("nein")),
            o => panic!("{o:?}"),
        }
        assert!(matches!(outcome(3, &r, None, "", "killed"), Outcome::Failed(_)));
    }

    /// A helper that does not end: the answer comes at the deadline, not when (or whether) the child ends.
    #[test]
    fn a_hanging_helper_is_answered_at_the_deadline() {
        let child = Command::new("sleep").arg("30").stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("sleep");
        let t = Instant::now();
        let r = finish(child, Duration::from_millis(300));
        assert!(matches!(&r, Err(e) if e.contains("did not end")), "{r:?}");
        assert!(t.elapsed() < Duration::from_secs(5), "answered after {:?}", t.elapsed());
        let done = Command::new("sh").args(["-c", "echo '{\"ok\":true}'; echo warn >&2"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("sh");
        assert_eq!(finish(done, Duration::from_secs(10)), Ok((Some(0), "{\"ok\":true}\n".to_string(), "warn\n".to_string())));
    }
}
