//! PM-3 ktests of permd's node: who may open it, an ask answered through it, rules set and taken back through
//! it, the default for foreign programs, a signal ending a program's wait for an answer. The sessions are the
//! node's own (`Session`, what an open by the boot's permd gets); the open's judgement is tested with real
//! processes, and real openers other than permd are refused by the node itself.

use crate::node::{self, Session};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU8, Ordering};
use ktest::{kassert, ktest, TestResult};
use mcp::gate::identity::Caller;
use policy::{check, Access, DeviceClass, ProgramId, Subject};
use vfs::File;

const P: u32 = 0x504D_0100;

fn subj(p: u32) -> Subject {
    Subject { program: ProgramId(p), pid: 0x7fff_6000 + (p & 0xfff), uid: 1000, tree: 0 }
}

fn reply(s: &Session) -> String {
    let mut b = [0u8; 4096];
    let n = s.read_at(0, &mut b).unwrap_or(0);
    String::from_utf8_lossy(&b[..n]).into_owned()
}

/// Starts `path` as `uid` (it ends by itself) and reports it as the node's open would see it.
fn started(path: &str, argv: &[&str], uid: u32) -> Result<Caller, String> {
    let mut o = proc::SpawnOptions::new(argv, &[], ProgramId::SYSTEM);
    o.uid = uid;
    let p = proc::spawn_with(path, &o).map_err(|e| format!("{path}: {e}"))?;
    let c = Caller { pid: p.pid, euid: p.cred().euid, exe: p.image_info.lock().exe.clone() };
    let _ = p.wait(Some(5_000_000_000));
    Ok(c)
}

/// Only the boot's /bin/permd as root opens the node. Safe: it starts `permd --version` and `sh -c true`.
fn claim() -> TestResult {
    let real = started(node::EXE, &["permd", "--version"], 0)?;
    let pid = real.pid;
    kassert!(node::judge(Some(real)) == Ok(pid), "the boot's permd as root is refused");
    let user = started(node::EXE, &["permd", "--version"], 1000)?;
    kassert!(node::judge(Some(user)).is_err_and(|e| e.contains("not root")), "permd as uid 1000 passed");
    let other = started("/bin/sh", &["sh", "-c", "true"], 0)?;
    kassert!(node::judge(Some(other)).is_err_and(|e| e.contains("does not run")), "another root program passed");
    kassert!(node::judge(None).is_err(), "a kernel thread passed");
    let rdev = vfs::root_ns().open(node::NODE).map_err(|e| format!("{}: errno {e}", node::NODE))?.rdev();
    kassert!(rdev == vfs::abi::encode_dev(10, 262), "the node's number {rdev:#x}, not 10:262");
    // Real opens by others (exit 7 means the open went through): root's shell is refused by the node's own
    // judgement, uid 1000 already by the mode 0600.
    let open = format!("exec 3<>{}; exit 7", node::NODE);
    let before = claim_refusals();
    let code = exit_of(&open, 0)?;
    kassert!(code != 7 && code != 0, "root's sh opened {}: exit {code}", node::NODE);
    kassert!(claim_refusals() > before, "the node did not refuse root's sh itself");
    let code = exit_of(&open, 1000)?;
    kassert!(code != 7 && code != 0, "sh as uid 1000 opened {}: exit {code}", node::NODE);
    Ok(())
}

fn claim_refusals() -> u64 {
    klog::metrics::snapshot().find(|(n, _)| *n == "policy.node_claim_refused").map_or(0, |(_, v)| v)
}

/// The exit code of `sh -c <cmd>` run as `uid`.
fn exit_of(cmd: &str, uid: u32) -> Result<i32, String> {
    let argv = ["sh", "-c", cmd];
    let mut o = proc::SpawnOptions::new(&argv, &[], ProgramId::SYSTEM);
    o.uid = uid;
    let p = proc::spawn_with("/bin/sh", &o).map_err(|e| format!("sh: {e}"))?;
    p.wait(Some(5_000_000_000)).ok_or_else(|| format!("sh -c {cmd:?} did not end in 5 s"))
}
ktest!("pm.node.claim", Safe, claim);

/// Rules through the node: set, shown, deciding a path and a device, refused when not understood or for an own
/// program, forgotten. Safe: its own program ids, removed at the end, also on failure.
fn rules() -> TestResult {
    let p = P + 1;
    struct Gone(u32);
    impl Drop for Gone {
        fn drop(&mut self) {
            policy::set_rules(ProgramId(self.0), None);
        }
    }
    let _g = Gone(p);
    let s = Session::new();
    kassert!(s.command(&format!("rules {p}\ndeny path rwc /pm-node\ndeny device disk /dev/nvme\nallow device microphone")).is_ok(), "{}", reply(&s));
    kassert!(reply(&s) == "ok\n");
    let who = subj(p);
    kassert!(check(&who, &Access::Path { path: "/pm-node/x", write: false, create: false }).is_err(), "the path rule did not deny");
    kassert!(check(&who, &Access::Path { path: "/pm-nodex", write: false, create: false }).is_ok());
    kassert!(check(&who, &Access::Device { class: DeviceClass::Disk, name: "/dev/nvme0n1" }).is_err(), "the device rule did not deny");
    kassert!(check(&who, &Access::Device { class: DeviceClass::Microphone, name: "/dev/snd/pcmC0D0c" }).is_ok());
    kassert!(s.command("programs").is_ok() && reply(&s).split_whitespace().any(|w| w == format!("{p}")), "programs does not list it");
    kassert!(s.command(&format!("show {p}")).is_ok());
    let shown = reply(&s);
    kassert!(shown.contains("deny path rwc /pm-node\n") && shown.contains("deny device disk /dev/nvme\n"), "{shown}");
    // A line the grammar does not know leaves the rules as they were, and says why.
    kassert!(s.command(&format!("rules {p}\ndeny device webcam")).is_err());
    let why = reply(&s);
    kassert!(why.starts_with("err ") && why.contains("webcam"), "{why}");
    kassert!(check(&who, &Access::Path { path: "/pm-node/x", write: false, create: false }).is_err(), "a refused set changed the rules");
    // BitsOS's own programs get no rules.
    kassert!(s.command("rules 2\ndeny path rwc /").is_err() && reply(&s).contains("BitsOS's own"));
    kassert!(s.command(&format!("forget {p}")).is_ok());
    kassert!(policy::rules_of(ProgramId(p)) == policy::default_rules().unwrap_or_default(), "forget left rules");
    kassert!(s.command("frobnicate").is_err() && s.command("answer x allow").is_err());
    Ok(())
}
ktest!("pm.node.rules", Safe, rules);

/// Reads the listening session's next line within `ms` (non-blocking reads, so a missing line fails the test).
fn next_line(l: &Session, ms: u64) -> Result<String, String> {
    let mut b = [0u8; 4096];
    for _ in 0..ms {
        match l.read_stream(&mut b, true) {
            Ok(n) => return Ok(String::from_utf8_lossy(&b[..n]).into_owned()),
            Err(uapi::errno::EAGAIN) => sched::sleep_ns(1_000_000),
            Err(e) => return Err(format!("read errno {e}")),
        }
    }
    Err(String::from("no ask line came"))
}

/// A device ask reaches the listening session as a line and its answer through the node releases the caller.
/// QemuOnly: it takes the listening role, which permd holds on a running system.
fn answer() -> TestResult {
    let p = P + 2;
    let mut r = policy::RuleSet::allow_all();
    r.devices.push(policy::DeviceRule { class: DeviceClass::Camera, name: None, decision: policy::Decision::Ask });
    r.ask_timeout_ns = Some(5_000_000_000);
    policy::set_rules(ProgramId(p), Some(r.clone()));
    let l = Session::new();
    let c = Session::new();
    let out = (|| -> TestResult {
        kassert!(l.command("listen").is_ok(), "listen: {}", reply(&l));
        kassert!(Session::new().command("listen").is_err(), "a second session listens too");
        for (word, want) in [("allow", 1u8), ("deny", 2)] {
            let got = Arc::new(AtomicU8::new(0));
            let g2 = got.clone();
            let h = sched::spawn("pm.node.ktest", sched::Class::Normal, move || {
                let ok = check(&subj(p), &Access::Device { class: DeviceClass::Camera, name: "video0" }).is_ok();
                g2.store(if ok { 1 } else { 2 }, Ordering::Release);
            })
            .map_err(|e| format!("spawn: {e:?}"))?;
            let line = next_line(&l, 3000)?;
            let f: alloc::vec::Vec<&str> = line.trim_end().split('\t').collect();
            kassert!(f.len() == 9 && f[0] == "ask" && f[2] == format!("{p}") && f[5] == "device" && f[6] == "5000", "{line:?}");
            kassert!(f[7] == "device camera video0", "the rule for exactly this access: {:?}", f[7]);
            kassert!(c.command(&format!("answer {} {word}", f[1])).is_ok(), "{}", reply(&c));
            h.join();
            kassert!(got.load(Ordering::Acquire) == want, "answered {word}, the caller got {}", got.load(Ordering::Acquire));
            kassert!(c.command(&format!("answer {} allow", f[1])).is_err(), "a second answer to the same ask was taken");
        }
        // The kernel kept nothing from the answers: permd keeps "immer" as rules.
        kassert!(policy::rules_of(ProgramId(p)) == r, "an answer changed the program's rules");
        Ok(())
    })();
    policy::set_rules(ProgramId(p), None);
    out
}
ktest!("pm.node.answer", QemuOnly, answer);

/// PM-3's default for foreign programs through the node: they ask for the microphone, the camera and screen
/// capture and are allowed the rest; BitsOS's own programs are allowed everything. QemuOnly: it replaces the
/// default permd installed (and puts it back).
fn default() -> TestResult {
    let before = policy::default_rules();
    let s = Session::new();
    let out = (|| -> TestResult {
        kassert!(s.command("default\nask device microphone\nask device camera\nask device screen_capture").is_ok(), "{}", reply(&s));
        let set = policy::rules_of(ProgramId(P + 3));
        let dev = |c, n| set.decide(&Access::Device { class: c, name: n });
        kassert!(dev(DeviceClass::Microphone, "/dev/snd/pcmC0D0c") == policy::Decision::Ask);
        kassert!(dev(DeviceClass::Camera, "video0") == policy::Decision::Ask);
        kassert!(dev(DeviceClass::ScreenCapture, "screen") == policy::Decision::Ask);
        kassert!(dev(DeviceClass::Audio, "/dev/snd/pcmC0D0p") == policy::Decision::Allow);
        kassert!(set.decide(&Access::Path { path: "/home/user/x", write: true, create: true }) == policy::Decision::Allow);
        let own = Subject { program: ProgramId(2), pid: 0x7fff_6100, uid: 0, tree: 0 };
        kassert!(check(&own, &Access::Device { class: DeviceClass::Microphone, name: "/dev/snd/pcmC0D0c" }).is_ok(), "the console was asked");
        kassert!(s.command("show default").is_ok() && reply(&s).contains("ask device camera"));
        Ok(())
    })();
    policy::set_default_rules(before);
    out
}
ktest!("pm.node.default", QemuOnly, default);

/// Whether an ask of process `pid` waits now.
fn asking(pid: u32) -> bool {
    policy::pending_asks().iter().any(|a| a.subject.pid == pid)
}

/// Ends a test's process that failed it (SIGKILL), and says so when it does not end.
fn gone(child: &proc::Process) {
    child.kill(uapi::ab::signal::SIGKILL);
    if child.wait(Some(3_000_000_000)).is_none() {
        klog::event!(Warn, "policy", "ktest.cleanup", pid = child.pid; "a killed sh did not end in 3 s");
    }
}

/// A foreign program (uid 1000) runs `cmd`, whose microphone open asks; Err when it never asks.
fn asking_child(p: u32, cmd: &str) -> Result<Arc<proc::Process>, String> {
    let argv = ["sh", "-c", cmd];
    let mut o = proc::SpawnOptions::new(&argv, &[], ProgramId(p));
    o.uid = 1000;
    let child = proc::spawn_with("/bin/sh", &o).map_err(|e| format!("sh: {e}"))?;
    for _ in 0..300 {
        if asking(child.pid) {
            return Ok(child);
        }
        sched::sleep_ns(10_000_000);
    }
    gone(&child);
    Err(format!("sh -c {cmd:?} never asked for the microphone"))
}

/// A fatal signal (`sig` with its default action) ends the program long before the 30 s deadline and takes its ask
/// off the list, as kill(2) brings it.
fn ended_by(p: u32, cmd: &str, sig: u32) -> Result<(), String> {
    let child = asking_child(p, cmd)?;
    match child.send_signal(sig) {
        proc::signal::Sent::Fatal => child.kill(sig),
        proc::signal::Sent::Pending => {}
        proc::signal::Sent::Dropped => return Err(format!("signal {sig} was dropped for sh -c {cmd:?}")),
    }
    if child.wait(Some(3_000_000_000)).is_none() {
        gone(&child);
        return Err(format!("signal {sig} did not end the ask of sh -c {cmd:?} within 3 s (deadline 30 s)"));
    }
    kassert!(!asking(child.pid), "the ended caller's ask still waits");
    Ok(())
}

/// A handled signal (busybox sh's trap) does not end the wait: the ask stays with its id, and Georg's answer to it
/// still opens the device (fanotify's TASK_KILLABLE wait).
fn kept_through_a_handled_signal(p: u32, err: &str) -> TestResult {
    let cmd = format!("trap 'echo caught >&2' USR1; exec 2>{err}; exec 3< /dev/snd/pcmC0D0c; echo opened >&2");
    let child = asking_child(p, &cmd)?;
    let out = (|| -> TestResult {
        let id = policy::pending_asks().iter().find(|a| a.subject.pid == child.pid).map(|a| a.id).ok_or("the ask went")?;
        kassert!(matches!(child.send_signal(uapi::ab::signal::SIGUSR1), proc::signal::Sent::Pending), "USR1 was not left pending for the trap");
        sched::sleep_ns(300_000_000);
        let ids: alloc::vec::Vec<u64> = policy::pending_asks().iter().filter(|a| a.subject.pid == child.pid).map(|a| a.id).collect();
        kassert!(ids == [id] && !child.has_exited(), "the handled signal ended the wait (asks now {ids:?}, was {id})");
        kassert!(policy::answer(id, policy::Decision::Allow), "the ask kept through the signal took no answer");
        kassert!(child.wait(Some(3_000_000_000)).is_some(), "the answered open did not go on");
        let text = vfs::root_ns().read_file(err, 4096).map_err(|e| format!("{err}: errno {e}"))?;
        let text = String::from_utf8_lossy(&text);
        kassert!(text.contains("opened") && text.contains("caught") && !text.contains("Interrupted"), "after the handled signal and the answer the open said {text:?}");
        Ok(())
    })();
    if !child.has_exited() {
        gone(&child);
    }
    out
}

/// Only a fatal signal ends a program's wait for Georg's answer: SIGKILL, and SIGTERM without a handler, end the
/// program; a handled signal leaves the question. QemuOnly: a rule of its own program id that asks, and nobody
/// answers it unless the test does.
fn ask_signal() -> TestResult {
    let p = P + 4;
    let err = "/tmp/pm-ask-signal.err";
    let mut r = policy::RuleSet::allow_all();
    r.devices.push(policy::DeviceRule { class: DeviceClass::Microphone, name: None, decision: policy::Decision::Ask });
    r.ask_timeout_ns = Some(30_000_000_000);
    policy::set_rules(ProgramId(p), Some(r));
    let out = (|| -> TestResult {
        ended_by(p, "exec 3< /dev/snd/pcmC0D0c; sleep 60", uapi::ab::signal::SIGKILL)?;
        ended_by(p, "exec 3< /dev/snd/pcmC0D0c; sleep 60", uapi::ab::signal::SIGTERM)?;
        kept_through_a_handled_signal(p, err)
    })();
    policy::set_rules(ProgramId(p), None);
    if let Err(e) = vfs::root_ns().remove(err) {
        klog::event!(Warn, "policy", "ktest.cleanup", path = err, errno = e);
    }
    out
}
ktest!("pm.ask.signal", QemuOnly, ask_signal);
