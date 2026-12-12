//! Wave 58 (DI): the DMUB's command channel as Linux 7.3.1's `dmub_srv` runs it on DCN 4.0.1: inbox1, the ring of
//! 128 entries of 64 bytes in the mailbox window the stage `dmub` set up (`dmubfw::RB_SIZE`, DMUB address
//! 0x64000000), and GPINT. One command with Linux's WAIT (`dc_dmub_srv_cmd_run`, dc_dmub_srv.c:313-317) is:
//!
//! 1. the queue (`dmub_srv_fb_cmd_queue`, dmub_srv.c:998-1017): the software pointers checked against the ring's
//!    capacity, the ring not full (one entry always free, `dmub_rb_full` dmub_cmd.h:8114), the entry copied in at the
//!    write pointer, which moves on by 64 and wraps;
//! 2. the execute (`dmub_srv_fb_cmd_execute` :1020-1044): every entry queued since the last execute read back in
//!    8-byte words (`dmub_rb_flush_pending` dmub_cmd.h:8310, the write-combined window flushed), then
//!    DMCUB_INBOX1_WPTR written (`dmub_dcn401_set_inbox1_wptr`, dmub_dcn401.c:289);
//! 3. one read of DMCUB_INBOX1_RPTR (`dmub_srv_update_inbox_status` :1510-1532, a pointer past the capacity is a
//!    hardware failure), then the wait (`dmub_srv_wait_for_idle` :1157-1178): at most `MAX_WAIT_US` rounds of a
//!    read and a microsecond until the read pointer reaches the write pointer. Like Linux's the bound counts rounds,
//!    not time: each round is an MMIO read and a 1 us delay, so a DMUB that never answers holds the caller (and the
//!    idle path's lock) for more than 100 ms, once: the fault stops the path, and every later call returns at once.
//!
//! A GPINT word (`dmub_srv_send_gpint_command` :1184-1213): DMCUB_GPINT_DATAIN1 written, then at most 30 rounds of a
//! microsecond and a read until it reads the word with status 0. Linux logs a timeout and goes on
//! (`dc_dmub_srv_handle_failure`); here every fault is the caller's to stop on (the task's rule: a DMUB answer that is
//! not Linux's stops the idle path). A word not taken in time stays in DATAIN1 as Linux leaves it: the DMUB may take
//! it later, which only tells it the lit pipes again; no CAB command follows it in this boot. Nothing but
//! `dmubcmd`'s allowed entries goes into the ring, and nothing but the lit pipes' stream mask into GPINT (`idleio`).

use super::dmubfw::RB_SIZE;
use alloc::format;
use alloc::string::String;
use rdna4_core::dmubcmd::{self, RB_CMD_SIZE, Verdict};

/// `MAX_WAIT_US` of dc_dmub_srv.c:44 (the WAIT's bound) and the stream mask's 30 us (`dc_wake_and_execute_gpint`
/// with DM_DMUB_WAIT_TYPE_WAIT, dc_dmub_srv.c:1450-1488).
pub const MAX_WAIT_US: u32 = 100_000;
pub const GPINT_WAIT_US: u32 = 30;
const ENTRY: u32 = RB_CMD_SIZE as u32;

/// What the channel reaches of the card: the three registers and inbox1's bytes (offsets from its start).
pub trait InboxIo {
    fn rptr(&mut self) -> Option<u32>;
    fn set_wptr(&mut self, v: u32) -> bool;
    fn gpint(&mut self) -> Option<u32>;
    fn set_gpint(&mut self, v: u32) -> bool;
    /// The entry at `off` (64-aligned, inside the ring), as Linux's byte copy into the write-combined window.
    fn put(&mut self, off: u32, e: &[u8; RB_CMD_SIZE]) -> bool;
    /// One 8-byte read at `off` (the flush's `READ_ONCE`).
    fn read64(&mut self, off: u32) -> Option<u64>;
    fn delay_us(&mut self, us: u64);
}

/// Why a command or a GPINT word did not end as Linux's does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The entry is not one the verdict allows (nothing went out).
    Refused(&'static str),
    /// DMUB_STATUS_QUEUE_FULL with every command waited for: the DMUB never moved its read pointer.
    Full { rptr: u32, wptr: u32 },
    /// DMUB_STATUS_HW_FAILURE: the read pointer past the ring's capacity.
    Rptr(u32),
    /// A register or the window did not answer.
    Bus(&'static str),
    /// The wait's bound passed: the read pointer stayed behind.
    Timeout { wptr: u32, rptr: u32, reads: u32 },
    /// The GPINT word was not taken within its 30 us.
    Gpint { word: u32, last: u32 },
}

impl Fault {
    pub fn text(&self) -> String {
        match self {
            Fault::Refused(why) => format!("refused before it went out: {why}"),
            Fault::Full { rptr, wptr } => format!("the inbox is full (read pointer {rptr:#x}, write pointer {wptr:#x})"),
            Fault::Rptr(r) => format!("DMCUB_INBOX1_RPTR read {r:#x}, past the ring's {RB_SIZE:#x} bytes"),
            Fault::Bus(what) => format!("{what} did not answer"),
            Fault::Timeout { wptr, rptr, reads } => format!("the DMUB did not take the command within Linux's {MAX_WAIT_US} us: DMCUB_INBOX1_RPTR stayed {rptr:#x} under WPTR {wptr:#x} over {reads} reads"),
            Fault::Gpint { word, last } => format!("the GPINT word {word:#010x} was not taken within {GPINT_WAIT_US} us (DMCUB_GPINT_DATAIN1 {last:#010x})"),
        }
    }
}

/// The ring's software side (`struct dmub_rb` of inbox1 and `inbox1_last_wptr`): both pointers start at 0 as the
/// stage `dmub` wrote them (`dmub_dcn401_reset`), and as `dmub_srv_hw_init` sets its own (dmub_srv.c:938-944).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ring {
    pub rptr: u32,
    pub wrpt: u32,
    last_wptr: u32,
    /// `inbox1.num_submitted`.
    pub submitted: u64,
}

impl Ring {
    pub const fn new() -> Ring {
        Ring { rptr: 0, wrpt: 0, last_wptr: 0, submitted: 0 }
    }

    /// The DMUB took every entry queued (the read pointer at the write pointer).
    pub fn settled(&self) -> bool {
        self.rptr == self.wrpt
    }

    /// The ring as the card's pointers hold it once the DMUB took everything up to `wptr` (the Reload's way out when
    /// the software side's holder stopped mid-command): the wait as Linux's, bounded the same.
    pub fn settled_at(io: &mut dyn InboxIo, wptr: u32) -> Result<Ring, Fault> {
        if wptr >= RB_SIZE || !wptr.is_multiple_of(ENTRY) {
            return Err(Fault::Rptr(wptr));
        }
        let mut r = Ring { rptr: 0, wrpt: wptr, last_wptr: wptr, submitted: 0 };
        for reads in 1..=MAX_WAIT_US {
            r.update(io)?;
            if r.settled() {
                return Ok(r);
            }
            if reads < MAX_WAIT_US {
                io.delay_us(1);
            }
        }
        Err(Fault::Timeout { wptr, rptr: r.rptr, reads: MAX_WAIT_US })
    }

    fn full(&self) -> bool {
        let used = if self.wrpt >= self.rptr { self.wrpt - self.rptr } else { RB_SIZE - (self.rptr - self.wrpt) };
        used == RB_SIZE - ENTRY
    }

    fn queue(&mut self, io: &mut dyn InboxIo, e: &[u8; RB_CMD_SIZE]) -> Result<(), Fault> {
        if self.rptr > RB_SIZE || self.wrpt > RB_SIZE {
            return Err(Fault::Rptr(self.rptr.max(self.wrpt)));
        }
        if self.full() {
            return Err(Fault::Full { rptr: self.rptr, wptr: self.wrpt });
        }
        if !io.put(self.wrpt, e) {
            return Err(Fault::Bus("inbox1's window"));
        }
        self.wrpt = (self.wrpt + ENTRY) % RB_SIZE;
        self.submitted += 1;
        Ok(())
    }

    fn execute(&mut self, io: &mut dyn InboxIo) -> Result<(), Fault> {
        let mut at = self.last_wptr;
        while at != self.wrpt {
            for q in 0..ENTRY / 8 {
                io.read64(at + 8 * q).ok_or(Fault::Bus("inbox1's window"))?;
            }
            at = (at + ENTRY) % RB_SIZE;
        }
        if !io.set_wptr(self.wrpt) {
            return Err(Fault::Bus("DMCUB_INBOX1_WPTR"));
        }
        self.last_wptr = self.wrpt;
        Ok(())
    }

    fn update(&mut self, io: &mut dyn InboxIo) -> Result<(), Fault> {
        let r = io.rptr().ok_or(Fault::Bus("DMCUB_INBOX1_RPTR"))?;
        if r > RB_SIZE {
            return Err(Fault::Rptr(r));
        }
        self.rptr = r;
        Ok(())
    }

    /// One allowed entry with Linux's WAIT. Ok: how many times DMCUB_INBOX1_RPTR was read.
    pub fn run(&mut self, io: &mut dyn InboxIo, e: &[u8; RB_CMD_SIZE]) -> Result<u32, Fault> {
        match dmubcmd::verdict(e) {
            Verdict::Allowed(_) => {}
            Verdict::Never(why) => return Err(Fault::Refused(why)),
            Verdict::NotReviewed => return Err(Fault::Refused("a DMUB command nobody reviewed")),
        }
        self.queue(io, e)?;
        self.execute(io)?;
        self.update(io)?;
        let mut reads = 1;
        for _ in 0..MAX_WAIT_US {
            self.update(io)?;
            reads += 1;
            if self.settled() {
                return Ok(reads);
            }
            io.delay_us(1);
        }
        Err(Fault::Timeout { wptr: self.wrpt, rptr: self.rptr, reads })
    }
}

/// The stream mask of the pipes `lit` (one bit per lit HUBP). Ok: how many reads it took.
pub fn stream_mask(io: &mut dyn InboxIo, lit: u16) -> Result<u32, Fault> {
    let word = dmubcmd::gpint(dmubcmd::GPINT_STREAM_MASK, lit);
    if !io.set_gpint(word) {
        return Err(Fault::Bus("DMCUB_GPINT_DATAIN1"));
    }
    let mut last = word;
    for n in 1..=GPINT_WAIT_US {
        io.delay_us(1);
        last = io.gpint().ok_or(Fault::Bus("DMCUB_GPINT_DATAIN1"))?;
        if last == dmubcmd::gpint_acked(word) {
            return Ok(n);
        }
    }
    Err(Fault::Gpint { word, last })
}
