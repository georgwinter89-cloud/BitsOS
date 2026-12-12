//! UL-7: init waits for busybox's halt/poweroff/reboot signals and the desktop's power socket between its rounds,
//! and ends the system as busybox init does (`run_shutdown_and_kill_processes`): SIGTERM to every process, a
//! bounded wait, SIGKILL, a bounded wait, sync, then reboot(2). A power-off is judged before anything ends
//! (the kernel's `/proc/bitsos/power`, R8f); refused, nothing happens but the log line. GM-6w: over the socket a
//! restart or power-off only for fb0's compositor grant holder with its real-input statement (`power_req`).
//! Only the system's init does this (pid 1, no test root, not `--once`): a test init keeps the default signals.

use super::Init;
use initlib::power::{self, Action, Request};
use initlib::power_req::{self, Answer, answer};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

use usys::POLLIN;
/// How long one socket client that may ask (root, bitscomp) may take to send its line; others are not read.
const CLIENT_MS: i32 = 250;
const STEP: Duration = Duration::from_millis(50);

pub struct Waker {
    signals: Option<usize>,
    listener: Option<UnixListener>,
}

impl Waker {
    /// Blocks the power signals and opens their signalfd and the power socket (each failure logged; init then
    /// runs without that way in).
    pub fn new(init: &mut Init) -> Waker {
        let mask = power::signal_mask();
        let signals = match usys::rt_sigprocmask(usys::SIG_BLOCK, Some(mask), false, 0, 8)
            .and_then(|_| usys::power::signalfd(mask, usys::power::SFD_NONBLOCK | usys::power::SFD_CLOEXEC))
        {
            Ok(fd) => Some(fd),
            Err(e) => {
                if let Err(u) = usys::rt_sigprocmask(usys::SIG_UNBLOCK, Some(mask), false, 0, 8) {
                    init.log(&format!("cannot unblock the power signals again ({u}): they stay blocked"));
                }
                init.log(&format!("no signalfd ({e}): halt, poweroff and reboot reach init only as default signals"));
                None
            }
        };
        let listener = listen(init);
        init.log(&format!(
            "power: signals {}, socket {}",
            if signals.is_some() { "TERM/INT restart, USR1/USR2 power off" } else { "off" },
            if listener.is_some() { power::POWER_SOCKET } else { "off" }
        ));
        Waker { signals, listener }
    }

    /// Waits up to `d` for a request; the first one that may go ahead is returned with its reason in words.
    pub fn wait(&mut self, init: &mut Init, d: Duration) -> Option<(Action, String)> {
        let end = Instant::now() + d;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let mut fds = Vec::new();
            if let Some(fd) = self.signals {
                fds.push(usys::PollFd { fd: fd as i32, events: POLLIN, revents: 0 });
            }
            if let Some(l) = &self.listener {
                fds.push(usys::PollFd { fd: l.as_raw_fd(), events: POLLIN, revents: 0 });
            }
            match usys::poll(&mut fds, left.as_millis().clamp(0, i32::MAX as u128) as i32) {
                Ok(_) | Err(usys::EINTR) => {}
                Err(e) => {
                    init.log_repeat("powerpoll", &format!("poll failed ({e}); sleeping instead"));
                    init.pause_logged(left);
                }
            }
            if let Some(r) = self.take_signal(init) {
                return Some(r);
            }
            if let Some(r) = self.take_client(init) {
                return Some(r);
            }
            if Instant::now() >= end {
                return None;
            }
        }
    }

    fn take_signal(&mut self, init: &mut Init) -> Option<(Action, String)> {
        let fd = self.signals?;
        loop {
            let s = match usys::power::read_signal(fd) {
                Ok(Some(s)) => s,
                Ok(None) => return None,
                Err(e) => {
                    init.log_repeat("signalfd", &format!("signalfd read failed ({e})"));
                    return None;
                }
            };
            if s.signo == power::SIGWINCH {
                if power::is_switch_key(s.signo, s.code) {
                    // STB: Alt+Up; the round that follows switches the console.
                    init.switch = true;
                    return None;
                }
                init.log(&format!("SIGWINCH from pid {} (uid {}) ignored: only the console's key switches", s.pid, s.uid));
                continue;
            }
            let Some(action) = power::action_of(s.signo) else { continue };
            let from = format!("signal {} from pid {} (uid {})", s.signo, s.pid, s.uid);
            if let Some(why) = power::signal_refusal(action, s.code, s.pid) {
                init.log(&format!("{} refused: {why} ({from})", action.word()));
                continue;
            }
            if action == Action::PowerOff
                && let Err(why) = judged(&format!("pid {}", s.pid), |t| Some(power::mcp_run_pids(t).contains(&s.pid)))
            {
                init.log(&format!("power off refused: {why} ({from})"));
                continue;
            }
            return Some((action, from));
        }
    }

    /// One client per call, so a stream of connections cannot keep init from its rounds (`wait` ends at its
    /// time whatever comes in).
    fn take_client(&mut self, init: &mut Init) -> Option<(Action, String)> {
        let l = self.listener.as_ref()?;
        let mut s = match l.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return None,
            Err(e) => {
                init.log_repeat("poweraccept", &format!("power socket accept failed ({e})"));
                // Not a busy loop while it keeps failing (no descriptors left, say).
                init.pause_logged(STEP);
                return None;
            }
        };
        serve(init, &mut s)
    }
}

/// The kernel's judgement of a power-off `who` asks for now (R8f: not from MCP's run, only after real input);
/// `mcp_run` tells from the kernel's file whether MCP's `run` started it.
fn judged(who: &str, mcp_run: impl FnOnce(&str) -> Option<bool>) -> Result<(), String> {
    match std::fs::read_to_string(power::POWER_FILE) {
        Ok(t) => power::verdict(who, mcp_run(&t), &t),
        Err(e) => Err(format!("cannot read {} ({e})", power::POWER_FILE)),
    }
}

/// The socket's peer as the kernel recorded it at connect: its label (None: a kernel without labels, as Linux)
/// and its program, the label's path (init serves alone, so the file is not walked to; the kernel named the
/// path of the very file it ran) or `/proc/<pid>/exe` on a kernel without the label. Err: the label could not
/// be asked.
fn recorded(fd: usize, pid: u32) -> Result<(Option<Vec<u8>>, Option<String>), String> {
    let label = usys::peer_label(fd).map_err(|e| format!("SO_PEERSEC failed ({e})"))?;
    let exe = match label.as_deref().and_then(usys::label::recorded) {
        Some(told) => told.map(|r| r.path),
        None => std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().into_owned()),
    };
    Ok((label, exe))
}

fn listen(init: &mut Init) -> Option<UnixListener> {
    let path = power::POWER_SOCKET;
    // Either failure makes the bind below fail, which is said there; the cause is said first.
    if let Err(e) = std::fs::create_dir_all("/run/bitsos") {
        init.log(&format!("cannot make /run/bitsos ({e})"));
    }
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        init.log(&format!("cannot remove the old {path} ({e})"));
    }
    // Mode 0777 so bitscomp (user 1000) can connect; who may ask is the peer check's business.
    let old = super::set_umask(0);
    let l = UnixListener::bind(path);
    super::set_umask(old);
    match l.and_then(|l| l.set_nonblocking(true).map(|_| l)) {
        Ok(l) => Some(l),
        Err(e) => {
            init.log(&format!("cannot listen on {path} ({e}): the desktop cannot restart or power off"));
            None
        }
    }
}

/// One client: the peer check (a peer that may not ask is answered at once, its line never read), its line
/// within CLIENT_MS, then for a restart or power-off GM-6w's rule (the compositor grant holder, its real-input
/// statement) and for a power-off the kernel's R8f judgement. Some(action) when it is to happen now.
fn serve(init: &mut Init, s: &mut UnixStream) -> Option<(Action, String)> {
    let fd = s.as_raw_fd();
    let (pid, uid, _) = match usys::peer_cred(fd as usize) {
        Ok(c) => c,
        Err(e) => {
            init.log(&format!("power socket: no peer credentials ({e}); refused"));
            return None;
        }
    };
    let (label, exe) = match recorded(fd as usize, pid) {
        Ok(r) => r,
        Err(why) => {
            init.log(&format!("power socket: {why}; refused (pid {pid} uid {uid})"));
            return None;
        }
    };
    let from = format!("power socket, pid {pid} uid {uid} {}", exe.as_deref().unwrap_or("?"));
    if let Err(why) = power::peer_allowed(uid, exe.as_deref()) {
        init.log_repeat("powerpeer", &format!("power socket refused: {why} ({from})"));
        send(init, s, answer(false, &Answer::Refused(&why)));
        return None;
    }
    let line = match read_line(init, fd, s).as_deref().map(power_req::parse_line) {
        Some(Ok(l)) => l,
        Some(Err(why)) => {
            init.log_repeat("powerline", &format!("power socket refused: {why} ({from})"));
            send(init, s, answer(false, &Answer::Refused(&why)));
            return None;
        }
        None => {
            init.log_repeat("powerline", &format!("power socket refused: no request line within {CLIENT_MS} ms ({from})"));
            send(init, s, answer(false, &Answer::Refused("no request line in time")));
            return None;
        }
    };
    let a = match line.request {
        Request::Status => {
            let t = kernel_text(init, power::POWER_FILE).unwrap_or_default();
            send(init, s, answer(line.json, &Answer::Status(t.lines().next().unwrap_or("poweroff=unknown"))));
            return None;
        }
        Request::Do(a) => a,
    };
    // GM-6w: only the compositor the kernel names, and only with its statement that real input asked.
    let holder = kernel_text(init, power_req::COMPOSITOR_HOLDER);
    let who = match power_req::do_allowed(pid, holder.as_deref(), &line) {
        Ok(w) => w,
        Err(power_req::Refusal { kind, why }) => {
            init.log_repeat(kind, &format!("power socket refused {}: {why} ({from})", a.word()));
            send(init, s, answer(line.json, &Answer::Refused(&why)));
            return None;
        }
    };
    if a == Action::PowerOff
        && let Err(why) = judged(&format!("pid {pid}"), |_| usys::label::mcp_run(label.as_deref()))
    {
        init.log(&format!("power off refused: {why} ({from})"));
        send(init, s, answer(line.json, &Answer::Refused(&why)));
        return None;
    }
    send(init, s, answer(line.json, &Answer::Ok(a)));
    Some((a, format!("{from}, {who}")))
}

/// The answer to a power socket client. Non-blocking: a peer that does not read its answer (WouldBlock) or has
/// gone (BrokenPipe, ConnectionReset) cannot hold init up and needs nothing more; another failure is said. The
/// answer is written even when the socket could not be made non-blocking, as before.
fn send(init: &mut Init, s: &mut UnixStream, text: String) {
    use std::io::ErrorKind::{BrokenPipe, ConnectionReset, WouldBlock};
    if let Err(e) = s.set_nonblocking(true) {
        init.log_repeat("powernonblock", &format!("power socket: cannot make the answer non-blocking ({e})"));
    }
    if let Err(e) = s.write_all(text.as_bytes())
        && !matches!(e.kind(), WouldBlock | BrokenPipe | ConnectionReset)
    {
        init.log_repeat("powersend", &format!("power socket: the answer could not be sent ({e})"));
    }
}

/// A kernel file of the power path: not there (an older kernel, no compositor) is `None`; another failed read is
/// said and counts as not there, which the checks refuse.
fn kernel_text(init: &mut Init, path: &str) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            init.log_repeat(path, &format!("cannot read {path} ({e})"));
            None
        }
    }
}

fn read_line(init: &mut Init, fd: i32, s: &mut UnixStream) -> Option<String> {
    let mut buf = Vec::new();
    let end = Instant::now() + Duration::from_millis(CLIENT_MS as u64);
    while buf.len() < power::REQUEST_MAX && !buf.contains(&b'\n') {
        let left = end.saturating_duration_since(Instant::now()).as_millis() as i32;
        let mut p = [usys::PollFd { fd, events: POLLIN, revents: 0 }];
        if left <= 0 || !matches!(usys::poll(&mut p, left), Ok(n) if n > 0) {
            break;
        }
        let mut b = [0u8; 64];
        match s.read(&mut b) {
            Ok(0) => break,
            // The line stays incomplete, and the refusal names it; the cause is said here.
            Err(e) => {
                init.log_repeat("powerread", &format!("power socket: reading the request failed ({e})"));
                break;
            }
            Ok(n) => buf.extend_from_slice(&b[..n.min(power::REQUEST_MAX - buf.len())]),
        }
    }
    power_req::first_line(&buf)
}

/// Ends every program and the system. Returns never: a power-off that did not happen leaves init reaping
/// quietly (the drivers are stopped; nothing is restarted).
pub fn shut_down(init: &mut Init, action: Action, from: &str) -> ! {
    init.log(&format!("the system is going down for {} ({from})", action.word()));
    // An interactive shell ignores SIGTERM: the console shell gets the hangup a closing terminal sends.
    if let Some(pid) = init.shell.as_ref().map(|sh| sh.pid)
        && let Err(e) = usys::kill(pid as isize, power::SIGHUP as usize)
        && e != usys::ESRCH
    {
        init.log(&format!("cannot hang up the console shell ({e})"));
    }
    end_all(init, power::SIGTERM, power::TERM_WAIT_MS);
    end_all(init, power::SIGKILL, power::KILL_WAIT_MS);
    match usys::power::sync() {
        Ok(_) => init.log("file systems written back (sync)"),
        Err(e) => init.log(&format!("sync failed ({e}); the kernel writes back once more")),
    }
    let cmd = if action == Action::Restart { usys::power::CMD_RESTART } else { usys::power::CMD_POWER_OFF };
    init.log(&format!("requesting system {}", action.word()));
    let e = usys::power::reboot(cmd).err();
    if action == Action::PowerOff && e == Some(usys::EPERM) {
        // The judgement changed while the programs ended (an injected key meanwhile): nothing runs any more,
        // so restart rather than stay without a shell.
        init.log("power off refused by the kernel after the programs ended (R8f); restarting instead");
        let e2 = usys::power::reboot(usys::power::CMD_RESTART).err();
        init.log(&format!("restart failed too ({e2:?})"));
    } else {
        let why = e.map_or(String::from("it returned"), |e| format!("{e}"));
        init.log(&format!("{} did not happen ({why}): hold the power button", action.word()));
    }
    loop {
        quiet_reap(init);
        init.pause_logged(Duration::from_secs(60));
    }
}

/// Sends `sig` to every process but init (kill(-1)) and waits until none runs, at most `wait_ms`.
fn end_all(init: &mut Init, sig: u32, wait_ms: u64) {
    let name = if sig == power::SIGKILL { "SIGKILL" } else { "SIGTERM" };
    match usys::kill(-1, sig as usize) {
        Ok(_) => {}
        Err(usys::ESRCH) => return,
        Err(e) => init.log(&format!("kill(-1, {name}) failed ({e})")),
    }
    if sig == power::SIGTERM {
        // A stopped program acts on SIGTERM only once it runs again (systemd sends SIGCONT after it, too).
        if let Err(e) = usys::kill(-1, power::SIGCONT as usize)
            && e != usys::ESRCH
        {
            init.log(&format!("kill(-1, SIGCONT) failed ({e})"));
        }
    }
    let t0 = Instant::now();
    let end = t0 + Duration::from_millis(wait_ms);
    loop {
        quiet_reap(init);
        let left = others_running(init);
        if left == 0 {
            init.log(&format!("sent {name} to all processes: all ended after {} ms", t0.elapsed().as_millis()));
            return;
        }
        if Instant::now() >= end {
            init.log(&format!("sent {name} to all processes: {left} still running after {wait_ms} ms"));
            return;
        }
        init.pause_logged(STEP);
    }
}

/// Collects what has ended without naming each child (they were all asked to end); a wait error is still said.
fn quiet_reap(init: &mut Init) {
    if let (_, Some(f)) = initlib::harvest::collect_ended() {
        init.log_repeat("wait4", &f.to_string());
    }
}

/// Processes other than init that still run (zombies do not count); kill(-1, 0) when /proc cannot be read.
fn others_running(init: &mut Init) -> usize {
    let me = std::process::id().to_string();
    let rd = match std::fs::read_dir("/proc") {
        Ok(rd) => rd,
        Err(e) => {
            init.log_repeat("shutdownproc", &format!("cannot list /proc ({e}); asking kill(-1, 0) instead"));
            return usize::from(usys::kill(-1, 0).is_ok());
        }
    };
    rd.flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n != &me && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .filter(|n| std::fs::read_to_string(format!("/proc/{n}/stat")).ok().and_then(|t| power::stat_state(&t)).is_some_and(power::running))
        .count()
}

/// `init --power <restart|poweroff|status>`: one request over the power socket, the answer on stdout (the
/// reference client for the desktop's power menu, DS-6). Exit 0 for "ok" and "status" answers, 1 otherwise.
pub fn client(request: &str) -> i32 {
    ask(&format!("{request}\n"))
}

/// `init --power-holder <reboot|poweroff>` (GM-6w): asks as the desktop will, typed by a person on the console
/// while no compositor runs: takes fb0's compositor grant (the screen goes to this process), then sends
/// `{"op":..,"input":"physical"}`. The reference client of the JSON request and the scenario's compositor peer
/// (host/tests/ul/60-power-sock.sh). The grant ends with this process.
/// `no_input` (`--no-input`) leaves the statement out: the scenario's case of the holder that init must refuse.
pub fn holder_client(op: &str, no_input: bool) -> i32 {
    let fb = match std::fs::OpenOptions::new().read(true).write(true).open(FB) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("init: cannot open {FB} ({e})");
            return 1;
        }
    };
    let mut arg = [0u8; 8];
    arg[..4].copy_from_slice(&OP_GRANT.to_le_bytes());
    arg[4..].copy_from_slice(&std::process::id().to_le_bytes());
    if let Err(e) = usys::dev::ioctl_buf(fb.as_raw_fd() as usize, FBIO_BITSOS_COMPOSITOR, &mut arg) {
        eprintln!("init: the compositor grant is not offered ({e})");
        return 1;
    }
    let line = if no_input {
        format!("{{\"op\":{}}}\n", power_req::quote(op))
    } else {
        format!("{{\"op\":{},\"input\":\"{}\"}}\n", power_req::quote(op), power_req::INPUT_PHYSICAL)
    };
    let code = ask(&line);
    drop(fb);
    code
}

const FB: &str = "/dev/fb0";
/// _IOW('F', 0xB1, struct { u32 op; u32 pid; }) (gopfb fbdev/compositor.rs, bitscomp grant.rs).
const FBIO_BITSOS_COMPOSITOR: u32 = 0x4008_46B1;
const OP_GRANT: u32 = 1;

fn ask(line: &str) -> i32 {
    let mut s = match UnixStream::connect(power::POWER_SOCKET) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("init: cannot reach {} ({e})", power::POWER_SOCKET);
            return 1;
        }
    };
    if let Err(e) = s.set_read_timeout(Some(Duration::from_secs(5))) {
        eprintln!("init: no read timeout on the power socket ({e}); waiting for the answer without one");
    }
    if let Err(e) = s.write_all(line.as_bytes()) {
        eprintln!("init: cannot send the request ({e})");
        return 1;
    }
    let mut reply = String::new();
    // Whatever came before a failed read is still the answer (an incomplete one counts as not ok).
    if let Err(e) = s.take(power::REQUEST_MAX as u64 * 8).read_to_string(&mut reply) {
        eprintln!("init: reading the answer failed ({e})");
    }
    print!("{reply}");
    let ok = reply.starts_with("ok ") || reply.starts_with("status ") || reply.starts_with("{\"ok\":true");
    i32::from(!ok)
}
