//! PM-3: `/dev/bitsos/permd`, the kernel's side of permd. Root only (0600, uid 0 at open), and only the boot's
//! `/bin/permd` (`EXE`, measured before init runs; the same judgement as the installer's role at the MCP gate,
//! `mcp::gate::identity::judge_exe`): permd is the only answerer of `policy`'s asks and the only writer of the
//! rules. Every open is a session; one command per write(2), taken whole:
//!
//! - `listen`: this session gets the asks, one line each (`ask_line`), the ones waiting first; a read blocks
//!   until one comes (O_NONBLOCK: EAGAIN) and the node is pollable. One listening session at a time (EBUSY).
//! - `answer <id> allow|deny`: Georg's answer to that ask (ENOENT: it ended meanwhile). The kernel learns
//!   nothing from it: an answer "immer" or "nie" reaches the kernel as permd's new rules (`rules`) first.
//! - `rules <program>` with the set's text on the following lines (`policy::text`): the program's rules
//!   (EINVAL with the reason: a line the grammar does not know, or one of BitsOS's own programs);
//!   `forget <program>`: back to the default.
//! - `default` with the set's text on the following lines, or `default none`: the set for foreign programs
//!   without rules of their own.
//! - `show <program>` / `show default`: the effective set as text; `pending`: the asks waiting now;
//!   `programs`: the ids with rules of their own.
//!
//! A session that does not listen reads the answer of its last command (`ok ...` or `err <reason>`, whole
//! lines) back.

use crate::asks::{self, ask_line};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use mcp::gate::identity::{self, Measured};
use policy::{Decision, ProgramId};
use uapi::errno::*;
use vfs::{Errno, File};

pub const NODE: &str = "/dev/bitsos/permd";
pub const EXE: &str = "/bin/permd";
/// The longest command (a program's rules: settings text keys are far shorter).
pub const LINE_MAX: usize = 256 * 1024;

static MEASURED: ksync::Once<Option<Measured>> = ksync::Once::new();
klog::counter!(CLAIM_REFUSED, "policy.node_claim_refused");
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

/// One open of the node.
pub struct Session {
    id: u64,
    listening: AtomicBool,
    /// The last command's answer and how much of it was read.
    reply: ksync::Mutex<(Vec<u8>, usize)>,
}

impl Session {
    pub(crate) fn new() -> Session {
        Session { id: NEXT_SESSION.fetch_add(1, Ordering::Relaxed), listening: AtomicBool::new(false), reply: ksync::Mutex::named("pm.node.reply", (Vec::new(), 0)) }
    }

    /// One command; the answer is kept for the next read, an error also returned.
    pub(crate) fn command(&self, text: &str) -> Result<(), Errno> {
        let r = self.run(text);
        let line = match &r {
            Ok(s) => format!("ok{}{s}\n", if s.is_empty() { "" } else { " " }),
            Err((_, why)) => {
                klog::event!(Info, "policy", "node.refused", command = first_word(text), why = why.as_str());
                format!("err {why}\n")
            }
        };
        *self.reply.lock() = (line.into_bytes(), 0);
        r.map(drop).map_err(|(e, _)| e)
    }

    fn run(&self, text: &str) -> Result<String, (Errno, String)> {
        let (head, rest) = text.split_once('\n').unwrap_or((text, ""));
        let w: Vec<&str> = head.split_whitespace().collect();
        let bad = |why: &str| (EINVAL, why.to_string());
        match w[..] {
            ["listen"] => {
                if !asks::listen(self.id) {
                    return Err((EBUSY, "another session listens".into()));
                }
                self.listening.store(true, Ordering::Release);
                Ok(String::new())
            }
            ["answer", id, d] => {
                let id = id.parse::<u64>().map_err(|_| bad("answer takes an id"))?;
                let d = match d {
                    "allow" => Decision::Allow,
                    "deny" => Decision::Deny,
                    _ => return Err(bad("answer is allow or deny")),
                };
                if !policy::answer(id, d) {
                    return Err((ENOENT, format!("no ask {id} waits")));
                }
                Ok(String::new())
            }
            ["rules", p] => {
                let p = foreign(p)?;
                let set = policy::text::parse_set(rest).map_err(|e| (EINVAL, e))?;
                policy::set_rules(p, Some(set));
                Ok(String::new())
            }
            ["forget", p] => {
                policy::set_rules(foreign(p)?, None);
                Ok(String::new())
            }
            ["default", "none"] => {
                policy::set_default_rules(None);
                Ok(String::new())
            }
            ["default"] => {
                let set = policy::text::parse_set(rest).map_err(|e| (EINVAL, e))?;
                policy::set_default_rules(Some(set));
                Ok(String::new())
            }
            ["show", "default"] => Ok(policy::default_rules().map_or_else(|| "none".to_string(), |s| format!("\n{}", policy::text::set_text(&s)))),
            ["show", p] => {
                let p = program(p)?;
                Ok(format!("\n{}", policy::text::set_text(&policy::rules_of(p))))
            }
            ["programs"] => Ok(policy::ruled_programs().iter().map(|p| p.0.to_string()).collect::<Vec<_>>().join(" ")),
            ["pending"] => Ok(policy::pending_asks().iter().map(ask_line).collect::<String>().trim_end().to_string()),
            _ => Err(bad("unknown command")),
        }
    }

    fn read(&self, buf: &mut [u8], nonblock: bool) -> Result<usize, Errno> {
        if self.listening.load(Ordering::Acquire) {
            return asks::read(self.id, buf, nonblock);
        }
        let mut g = self.reply.lock();
        let (data, pos) = &mut *g;
        let n = buf.len().min(data.len() - *pos);
        buf[..n].copy_from_slice(&data[*pos..*pos + n]);
        *pos += n;
        Ok(n)
    }
}

fn first_word(t: &str) -> &str {
    t.split_whitespace().next().unwrap_or("")
}

fn program(w: &str) -> Result<ProgramId, (Errno, String)> {
    w.parse::<u32>().map(ProgramId).map_err(|_| (EINVAL, format!("{w:?} is no program id")))
}

/// A package's id: BitsOS's own programs keep allow-all (Georg 01.12.), permd sets no rules for them.
fn foreign(w: &str) -> Result<ProgramId, (Errno, String)> {
    let p = program(w)?;
    if p.is_own() {
        return Err((EINVAL, format!("program {} is BitsOS's own: it has no rules", p.0)));
    }
    Ok(p)
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.listening.load(Ordering::Acquire) {
            asks::stop(self.id);
        }
    }
}

fn dev() -> u64 {
    // A misc minor from Linux's dynamic range (above MISC_DYNAMIC_MINOR 255, include/linux/miscdevice.h; below
    // it are fixed minors, 235 is AUTOFS_MINOR) that no other BitsOS node uses (258 udmabuf, 261 ntsync).
    vfs::abi::encode_dev(10, 262)
}

impl File for Session {
    fn read_at(&self, _pos: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        self.read(buf, true)
    }
    fn read_stream(&self, buf: &mut [u8], nonblock: bool) -> Result<usize, Errno> {
        self.read(buf, nonblock)
    }
    fn write_at(&self, _pos: u64, buf: &[u8]) -> Result<usize, Errno> {
        let text = core::str::from_utf8(buf).map_err(|_| EINVAL)?;
        self.command(text).map(|()| buf.len())
    }
    fn write_iter(&self, from: &mut dyn vfs::node::IoSource, _status: u64) -> Option<Result<usize, Errno>> {
        let n = from.left();
        if n > LINE_MAX {
            return Some(Err(EINVAL));
        }
        let mut line = Vec::new();
        if line.try_reserve_exact(n).is_err() {
            return Some(Err(ENOMEM));
        }
        line.resize(n, 0);
        if from.copy(&mut line) != n {
            return Some(Err(EFAULT));
        }
        Some(self.write_at(0, &line))
    }
    fn events(&self) -> vfs::Events {
        let ready = if self.listening.load(Ordering::Acquire) { asks::waiting(self.id) } else { true };
        vfs::Events(if ready { vfs::Events::IN | vfs::Events::OUT } else { vfs::Events::OUT })
    }
    fn poll_head(&self) -> Option<&vfs::poll::PollQueue> {
        Some(asks::poll_queue())
    }
    fn mode(&self) -> u32 {
        uapi::S_IFCHR | 0o600
    }
    fn rdev(&self) -> u64 {
        dev()
    }
}

/// The node; every open by the boot's permd as root is a `Session`.
struct Node;

impl File for Node {
    fn read_at(&self, _pos: u64, _buf: &mut [u8]) -> Result<usize, Errno> {
        Err(EBADF)
    }
    fn write_at(&self, _pos: u64, _buf: &[u8]) -> Result<usize, Errno> {
        Err(EBADF)
    }
    fn mode(&self) -> u32 {
        uapi::S_IFCHR | 0o600
    }
    fn rdev(&self) -> u64 {
        dev()
    }
    fn open_node(&self, _flags: u64, who: vfs::Cred) -> Option<Result<Arc<dyn File>, Errno>> {
        // The mode keeps others out; this holds when someone chmods the node.
        if who.uid != 0 {
            CLAIM_REFUSED.inc();
            return Some(Err(EACCES));
        }
        if let Err(why) = judge(identity::current()) {
            CLAIM_REFUSED.inc();
            klog::event!(Warn, "policy", "node.claim_refused", why = why.as_str(); "only the boot's /bin/permd as root opens /dev/bitsos/permd");
            return Some(Err(EACCES));
        }
        Some(Ok(Arc::new(Session::new())))
    }
}

/// Whether `c` may open the node: the caller's pid, or why not.
pub(crate) fn judge(c: Option<identity::Caller>) -> Result<u32, String> {
    identity::judge_exe(MEASURED.get().and_then(Option::as_ref), c, EXE)
}

fn make() -> Arc<dyn File> {
    Arc::new(Node)
}
vfs::devnode!("/dev/bitsos/permd", make);

/// Measures /bin/permd as this boot brought it: called by the kernel's start once the initramfs is in tmpfs,
/// before init or any other program runs (as the MCP gate measures /bin/bitsinstall).
pub fn measure() {
    let m = Measured::of(EXE);
    if m.is_none() {
        klog::event!(Warn, "policy", "node.no_permd", exe = EXE; "this boot brought no /bin/permd: nobody answers asks, they end at their deadline");
    }
    MEASURED.get_or_init(|| m);
}

/// The node is the asks' listener from the start (asks of programs before permd listens wait for their deadline).
fn install() -> Result<(), &'static str> {
    if !policy::set_ask_listener(&asks::LISTENER) {
        return Err("an ask listener is already installed");
    }
    Ok(())
}
kreg::initcall!(kreg::Level::Service, "policy.permd_node", install);
