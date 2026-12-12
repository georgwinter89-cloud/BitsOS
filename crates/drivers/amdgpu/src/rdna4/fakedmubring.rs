//! Wave 58 (DI): the fake card's DMUB as the idle path reaches it, the one model of the command channel: inbox1's
//! two pointers and GPINT as the trace shows them on Linux's run (`linuxseq/dcn/idle.txt`), each command read from
//! the ring's memory and judged, the stream mask taken, the CAB state, the lit HUBPs' MALL configuration. It refuses,
//! and keeps, what Linux would not do: any access while the DMUB does not run (fused off, never ready, held), a
//! write pointer off the 64-byte grid or past the ring, an entry the inbox's verdict does not allow
//! (`dmubcmd::verdict`), a CAB allow before the stream mask was taken, a GPINT word that is not the stream mask of
//! the lit pipes, a MALL configuration of a HUBP that is not lit, and a FIT_IN_CAB while a lit HUBP does not fetch
//! the static screen from the MALL (Linux's order: the MALL configuration, the stream mask, then the CAB) or with
//! other ways than the plan's (`Knobs::ways`). The CAB state is shared with the flip's fake
//! engine (`FlipEngine::watch_cab`), which refuses every flip write while the CAB is allowed: Linux leaves idle
//! before a commit.
//!
//! The DMUB's pace: after a write of the write pointer the read pointer reads the old value `rptr_after` more times,
//! then the new one (the fixture's first allow: 37, then 1; `Knobs::trace`); a GPINT word reads back as written
//! `gpint_after` times, then with status 0 (the fixture: 11). Knobs: a read pointer that never moves (`stuck`), one past the ring
//! (`rptr_bad`), a GPINT word never taken (`gpint_stuck`), a DMUB that does not run (`running`).

use super::depth::stack_at;
use super::dmubfw::RB_SIZE;
pub use super::fakeflip::Line;
use super::dcnfix::rw;
use super::fakeflip::Access;
use super::idleio::Places;
use super::runhw::RegIo;
use super::vramio::Vram;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use ksync::SpinLock;
use rdna4_core::dmubcmd::{self, RB_CMD_SIZE, Sent, Verdict};

/// DC's idle optimisation on Linux's desktop as the registers show it (in the kernel too: the ktests hold the fake to
/// it).
pub const IDLE: &str = include_str!("linuxseq/dcn/idle.txt");

/// DCHUBP_MALL_CONFIG's USE_MALL_SEL bits.
const MALL_SEL: u32 = 0x3;

/// The fixture's blocks in order: the comment that opens each (`mall`, `mask`, `cab`) and its lines.
pub fn blocks() -> Vec<(&'static str, Vec<Line<'static>>)> {
    let mut out: Vec<(&'static str, Vec<Line<'static>>)> = Vec::new();
    for l in IDLE.lines() {
        if let Some(c) = l.strip_prefix("# ") {
            if c.starts_with("mall") || c.starts_with("mask") || c.starts_with("cab") {
                out.push((c, Vec::new()));
            }
            continue;
        }
        if let (Some(l), Some(b)) = (rw(l), out.last_mut()) {
            b.1.push(l);
        }
    }
    out
}

/// The reads of the first `kind` block that showed the old value: the DMUB's pace on Linux's run.
fn pace(kind: &str) -> Option<u32> {
    blocks().into_iter().find(|(c, _)| c.starts_with(kind)).and_then(|(_, l)| l.get(1).map(|r| r.times))
}

pub struct Knobs {
    pub rptr_after: u32,
    pub gpint_after: u32,
    pub stuck: bool,
    pub rptr_bad: Option<u32>,
    pub gpint_stuck: bool,
    pub running: bool,
    /// The plan's ways: a FIT_IN_CAB with others is refused (None: any the verdict allows).
    pub ways: Option<u8>,
}

impl Knobs {
    /// Linux's run: the pace of the fixture's first CAB command and its first stream mask (37 and 11 reads).
    pub fn trace() -> Knobs {
        Knobs { rptr_after: pace("cab").unwrap_or(0), gpint_after: pace("mask").unwrap_or(0), stuck: false, rptr_bad: None, gpint_stuck: false, running: true, ways: None }
    }
}

struct St {
    at: Places,
    inbox: Arc<dyn Vram + Send + Sync>,
    knobs: Knobs,
    rptr: u32,
    wptr: u32,
    gpint: u32,
    mall: [u32; 4],
    left: u32,
    gpint_left: u32,
    streams: Option<u16>,
    ways: Option<u8>,
    done: Vec<Sent>,
    log: Vec<Access>,
    refused: Vec<String>,
    /// The lowest stack address an access came from (`depth::stack_at`).
    deepest: usize,
}

pub struct FakeRing {
    st: SpinLock<St>,
    cab: Arc<AtomicBool>,
}

impl FakeRing {
    /// The DMUB at the places `at`, inbox1 at `at.inbox` of `inbox`, the MALL configuration as the firmware left it.
    pub fn new(at: Places, inbox: Arc<dyn Vram + Send + Sync>, mall: [u32; 4], knobs: Knobs) -> Arc<FakeRing> {
        let st = St { at, inbox, knobs, rptr: 0, wptr: 0, gpint: 0, mall, left: 0, gpint_left: 0, streams: None, ways: None, done: Vec::new(), log: Vec::new(), refused: Vec::new(), deepest: usize::MAX };
        Arc::new(FakeRing { st: SpinLock::named("amdgpu.rdna4.fake_dmub_ring", st), cab: Arc::new(AtomicBool::new(false)) })
    }

    /// The CAB's state for the flip engine.
    pub fn cab(&self) -> Arc<AtomicBool> {
        self.cab.clone()
    }
    pub fn allowed(&self) -> bool {
        self.cab.load(Ordering::SeqCst)
    }
    pub fn log(&self) -> Vec<Access> {
        self.st.lock().log.clone()
    }
    pub fn refused(&self) -> Vec<String> {
        self.st.lock().refused.clone()
    }
    pub fn done(&self) -> Vec<Sent> {
        self.st.lock().done.clone()
    }
    pub fn streams(&self) -> Option<u16> {
        self.st.lock().streams
    }
    pub fn ways(&self) -> Option<u8> {
        self.st.lock().ways
    }
    pub fn pointers(&self) -> (u32, u32) {
        let s = self.st.lock();
        (s.rptr, s.wptr)
    }
    pub fn deepest(&self) -> usize {
        self.st.lock().deepest
    }
    pub fn mall(&self, p: usize) -> u32 {
        self.st.lock().mall[p & 3]
    }
    pub fn set(&self, f: impl FnOnce(&mut Knobs)) {
        f(&mut self.st.lock().knobs)
    }
}

impl St {
    fn refuse(&mut self, why: String) -> bool {
        self.refused.push(why);
        false
    }

    /// The DMUB takes every entry from its read pointer to the write pointer.
    fn take(&mut self, cab: &AtomicBool) {
        while self.rptr != self.wptr {
            let mut e = [0u8; RB_CMD_SIZE];
            if !self.inbox.read(self.at.inbox + u64::from(self.rptr), &mut e) {
                self.refused.push(format!("the entry at {:#x} could not be read", self.rptr));
            }
            let unlit = (0..self.mall.len()).find(|p| self.at.lit & 1 << p != 0 && self.mall[*p] & MALL_SEL != dmubcmd::MALL_SEL_STATIC_SCREEN);
            match dmubcmd::verdict(&e) {
                Verdict::Allowed(Sent::Fit(w)) if self.streams != Some(self.at.lit) => {
                    self.refused.push(format!("CAB allow ({w} ways) before the stream mask of the lit pipes was taken"));
                }
                Verdict::Allowed(Sent::Fit(w)) if unlit.is_some() => {
                    self.refused.push(format!("CAB allow ({w} ways) while the lit HUBP {unlit:?}'s USE_MALL_SEL is not the static screen's"));
                }
                Verdict::Allowed(Sent::Fit(w)) if self.knobs.ways.is_some_and(|p| p != w) => {
                    self.refused.push(format!("CAB allow with {w} ways, the plan's are {:?}", self.knobs.ways));
                }
                Verdict::Allowed(s) => {
                    match s {
                        Sent::Fit(w) => {
                            cab.store(true, Ordering::SeqCst);
                            self.ways = Some(w);
                        }
                        Sent::NoIdle | Sent::NotFit => cab.store(false, Ordering::SeqCst),
                    }
                    self.done.push(s);
                }
                v => self.refused.push(format!("an entry Linux does not send here: {v:?} {:02x?}", &e[..8])),
            }
            self.rptr = (self.rptr + RB_CMD_SIZE as u32) % RB_SIZE;
        }
    }
}

impl RegIo for FakeRing {
    fn read32(&self, byte: u32) -> Option<u32> {
        let mut s = self.st.lock();
        s.deepest = s.deepest.min(stack_at());
        let v = if !s.knobs.running {
            s.refuse(format!("a read of {byte:#x} while the DMUB does not run"));
            None
        } else if byte == s.at.rptr {
            Some(match s.knobs.rptr_bad {
                Some(bad) => bad,
                None if s.knobs.stuck || s.rptr == s.wptr => s.rptr,
                None if s.left > 0 => {
                    s.left -= 1;
                    s.rptr
                }
                None => {
                    s.take(&self.cab);
                    s.rptr
                }
            })
        } else if byte == s.at.wptr {
            Some(s.wptr)
        } else if byte == s.at.gpint {
            if s.gpint & 0xf000_0000 != 0 && !s.knobs.gpint_stuck {
                if s.gpint_left > 0 {
                    s.gpint_left -= 1;
                } else {
                    s.gpint = dmubcmd::gpint_acked(s.gpint);
                    s.streams = Some(s.gpint as u16);
                }
            }
            Some(s.gpint)
        } else if let Some(p) = s.at.mall.iter().position(|b| *b == byte) {
            Some(s.mall[p])
        } else {
            s.refuse(format!("a read of {byte:#x}, no register of the idle path"));
            None
        };
        if let Some(v) = v {
            s.log.push(Access::R(byte, v));
        }
        v
    }

    fn write32(&self, byte: u32, value: u32) -> bool {
        let mut s = self.st.lock();
        s.deepest = s.deepest.min(stack_at());
        if !s.knobs.running {
            return s.refuse(format!("{value:#010x} to {byte:#x} while the DMUB does not run"));
        }
        if byte == s.at.wptr {
            if !value.is_multiple_of(RB_CMD_SIZE as u32) || value >= RB_SIZE {
                return s.refuse(format!("DMCUB_INBOX1_WPTR {value:#x}: off the ring"));
            }
            (s.wptr, s.left) = (value, s.knobs.rptr_after);
        } else if byte == s.at.gpint {
            if let Err(why) = dmubcmd::gpint_verdict(value, s.at.lit) {
                return s.refuse(format!("DMCUB_GPINT_DATAIN1 {value:#010x}: {why}"));
            }
            (s.gpint, s.gpint_left) = (value, s.knobs.gpint_after);
        } else if let Some(p) = s.at.mall.iter().position(|b| *b == byte) {
            if s.at.lit & 1 << p == 0 {
                return s.refuse(format!("HUBP{p}'s DCHUBP_MALL_CONFIG: the HUBP is not lit"));
            }
            s.mall[p] = value;
        } else {
            return s.refuse(format!("{value:#010x} to {byte:#x}, no register of the idle path"));
        }
        s.log.push(Access::W(byte, value));
        true
    }
}
