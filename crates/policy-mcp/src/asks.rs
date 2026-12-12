//! PM-3: the asks on their way to permd. `policy` tells the listener (`LISTENER`) of each new ask; the node's
//! listening session reads them as lines (`ask_line`). With no session listening nothing is queued: the ask
//! waits for its deadline (permd not running, or between its starts), and a session that starts to listen gets
//! the asks waiting then first. The queue holds at most `uapi::pm::ASKS_MAX` lines (fanotify's default for a
//! group): a line past it is dropped and counted, and its ask waits for its deadline as an unheard one does.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use policy::AskInfo;
use uapi::errno::*;
use vfs::poll::PollQueue;
use vfs::Errno;

struct Queue {
    /// The listening session.
    owner: Option<u64>,
    lines: VecDeque<String>,
}

static QUEUE: ksync::Mutex<Queue> = ksync::Mutex::named("pm.node.asks", Queue { owner: None, lines: VecDeque::new() });
static POLL: PollQueue = PollQueue::new();
/// A blocked read looks again after this long (and whether it was interrupted).
const SLICE_NS: u64 = 50_000_000;
const QUEUE_MAX: usize = uapi::pm::ASKS_MAX;

klog::counter!(UNHEARD, "policy.asks_unheard");
klog::counter!(OVERFLOW, "policy.asks_overflow");

pub(crate) struct Listener;
pub(crate) static LISTENER: Listener = Listener;

impl policy::AskListener for Listener {
    fn asked(&self, info: &AskInfo) {
        let line = ask_line(info);
        let mut q = QUEUE.lock();
        if q.owner.is_none() {
            UNHEARD.inc();
            return;
        }
        if q.lines.len() >= QUEUE_MAX {
            drop(q);
            OVERFLOW.inc();
            klog::event!(Warn, "policy", "asks.overflow", id = info.id, program = info.subject.program.0, max = QUEUE_MAX; "permd reads no more asks: this one waits for its deadline unheard");
            return;
        }
        q.lines.push_back(line);
        drop(q);
        POLL.wake_all();
    }
}

/// Words of a line never hold a tab or a line break (a path may): those become U+FFFD, and permd keeps no rule
/// with one (the text would not name the same path any more).
fn field(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { '\u{fffd}' } else { c }).collect()
}

/// `ask <id> <program> <pid> <uid> <class> <timeout_ms> <rule> <what>`, tab-separated, one line.
pub fn ask_line(i: &AskInfo) -> String {
    format!(
        "ask\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
        i.id,
        i.subject.program.0,
        i.subject.pid,
        i.subject.uid,
        policy::class_name(i.class),
        i.timeout_ns / 1_000_000,
        field(&i.rule),
        field(&i.what)
    )
}

/// Session `id` listens from now on, the waiting asks first; false: another one does.
pub(crate) fn listen(id: u64) -> bool {
    let waiting = policy::pending_asks();
    let mut q = QUEUE.lock();
    if q.owner.is_some_and(|o| o != id) {
        return false;
    }
    q.owner = Some(id);
    q.lines = waiting.iter().take(QUEUE_MAX).map(ask_line).collect();
    drop(q);
    POLL.wake_all();
    true
}

pub(crate) fn stop(id: u64) {
    let mut q = QUEUE.lock();
    if q.owner == Some(id) {
        q.owner = None;
        q.lines.clear();
    }
}

pub(crate) fn waiting(id: u64) -> bool {
    let q = QUEUE.lock();
    q.owner == Some(id) && !q.lines.is_empty()
}

pub(crate) fn poll_queue() -> &'static PollQueue {
    &POLL
}

/// Whole lines into `buf`; blocks until one is there (EINVAL: the first line is longer than `buf`).
pub(crate) fn read(id: u64, buf: &mut [u8], nonblock: bool) -> Result<usize, Errno> {
    loop {
        {
            let mut q = QUEUE.lock();
            if q.owner != Some(id) {
                return Err(EBADF);
            }
            let mut n = 0;
            while let Some(l) = q.lines.front() {
                if n + l.len() > buf.len() {
                    if n == 0 {
                        return Err(EINVAL);
                    }
                    break;
                }
                buf[n..n + l.len()].copy_from_slice(l.as_bytes());
                n += l.len();
                q.lines.pop_front();
            }
            if n > 0 {
                return Ok(n);
            }
        }
        if nonblock {
            return Err(EAGAIN);
        }
        if vfs::dentry::interrupted() {
            return Err(EINTR);
        }
        POLL.wait_until_timeout(|| waiting(id), SLICE_NS);
    }
}
