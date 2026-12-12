//! Wave 58 (DI): the one writer of DC's idle optimisation, the narrowest bus it needs (as `dcnflipbus::Listed` is the
//! flip's): DMCUB_INBOX1_RPTR (read), DMCUB_INBOX1_WPTR and DMCUB_GPINT_DATAIN1, the lit HUBPs' DCHUBP_MALL_CONFIG,
//! and the 0x2000 bytes of inbox1 in the DMUB's memory (the mailbox window `dmub` laid out, `dmubfw::W_MAILBOX`).
//! Anything else is refused before it reaches the card and counted: a write pointer off the ring, a GPINT word that
//! is not the stream mask of the lit pipes (`dmubcmd::gpint_verdict`), the MALL configuration of a HUBP that is not
//! lit, an inbox entry that is neither the plan's allow nor the disallow (as the display mailbox's gate pins each
//! message, `dalgate`). This list is the idle path's only register write list (it is no stage, so `guard` has no entry for it). Under it the card's BAR5 (`runhw::RegIo`: the
//! kept owner's mapping, the fake ring in the tests) and VRAM through the owner's write-combined window
//! (`vramio::Vram`).
//!
//! Write-combined stores are posted: Linux reads the queued entries back before it writes the write pointer
//! (`dmub_rb_flush_pending`), and so does the ring (`dmubinbox`); the store fence before the pointer write
//! (`Vram::drain`) is the CPU's own and no access of the bus.

use super::dmubfw::{RB_SIZE, W_MAILBOX};
use super::dmubinbox::InboxIo;
use super::dmubregs::DmubRegs;
use super::dmubstage::State as DmubState;
use super::runhw::RegIo;
use super::vramio::Vram;
use crate::gpucore::disc::Discovery;
use core::ops::Deref;
use dcn401_regs::dcn_4_1_0::{self as d, f};
use rdna4_core::dmubcmd::{self, RB_CMD_SIZE};
use rdna4_core::ipfacts::hw;

/// The HUBPs of DCN 4.0.1 (HUBP0..3): one bit each in the lit mask.
pub const HUBPS: usize = 4;

/// The registers' BAR5 bytes and inbox1's VRAM offset, placed once at the attach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Places {
    pub rptr: u32,
    pub wptr: u32,
    pub gpint: u32,
    /// HUBPn_DCHUBP_MALL_CONFIG of HUBP 0..3.
    pub mall: [u32; HUBPS],
    /// The lit HUBPs (bit n: HUBP n), the only ones whose MALL configuration is written.
    pub lit: u16,
    /// inbox1's first byte as a VRAM offset.
    pub inbox: u64,
}

/// The card's registers and inbox1 behind the idle path's rule.
pub struct Bus<R, V> {
    regs: R,
    vram: V,
    at: Places,
    /// The plan's one allow (`dcnidle::Plan::allow`): with `dcnidle::off` the only entries that go into the ring.
    allow: [u8; RB_CMD_SIZE],
    /// Accesses refused since the attach (the journal's `Report`).
    refused: u32,
    /// The time the delays passed (the fake's clock in the tests).
    delay: fn(u64),
}

/// Linux's `REG_UPDATE_2(DCHUBP_MALL_CONFIG, ...)`'s two values (`hubp401_update_mall_sel`, dcn401_hubp.c:240-249):
/// USE_MALL_SEL and USE_MALL_FOR_CURSOR first, MALL_PREF_CMD_TYPE 1 and MALL_PREF_MODE 0 second.
fn mall_first(v: u32, mall_sel: u32, cursor: bool) -> u32 {
    let v = f::HUBP0_DCHUBP_MALL_CONFIG__USE_MALL_SEL.put(v, mall_sel);
    f::HUBP0_DCHUBP_MALL_CONFIG__USE_MALL_FOR_CURSOR.put(v, u32::from(cursor))
}

fn mall_second(v: u32) -> u32 {
    f::HUBP0_DCHUBP_MALL_CONFIG__MALL_PREF_MODE.put(f::HUBP0_DCHUBP_MALL_CONFIG__MALL_PREF_CMD_TYPE.put(v, 1), 0)
}

/// The lit mask of `hubps` (bit n: HUBP n), the stream mask's pipes.
pub fn lit_of(hubps: impl IntoIterator<Item = usize>) -> u16 {
    hubps.into_iter().fold(0u16, |m, h| m | 1 << h)
}

impl Places {
    /// The places on this card: inbox1 at the start of the mailbox window of the DMUB's memory (`dmub_srv_hw_init`,
    /// dmub_srv.c:886-927).
    pub fn of(disc: &Discovery, dmub: &DmubState, lit: u16) -> Option<Places> {
        let inbox = dmub.bo.as_ref()?.start + u64::from(dmub.layout?.base[W_MAILBOX]);
        Places::at(disc, lit, inbox)
    }

    /// The registers' places: the DMUB's by its own table (`dmubregs`), the HUBPs' by the DMU base; inbox1 at the
    /// VRAM offset `inbox` (the fake ring's own window starts at 0).
    pub(super) fn at(disc: &Discovery, lit: u16, inbox: u64) -> Option<Places> {
        let regs = DmubRegs::from(disc)?;
        let bases = &disc.find(hw::DMU, 0)?.bases;
        let hubps = [d::HUBP0_DCHUBP_MALL_CONFIG, d::HUBP1_DCHUBP_MALL_CONFIG, d::HUBP2_DCHUBP_MALL_CONFIG, d::HUBP3_DCHUBP_MALL_CONFIG];
        let mall = [hubps[0].bar5_byte(bases)?, hubps[1].bar5_byte(bases)?, hubps[2].bar5_byte(bases)?, hubps[3].bar5_byte(bases)?];
        Some(Places { rptr: regs.byte(d::DMCUB_INBOX1_RPTR)?, wptr: regs.byte(d::DMCUB_INBOX1_WPTR)?, gpint: regs.byte(d::DMCUB_GPINT_DATAIN1)?, mall, lit, inbox })
    }
}

impl<R: Deref<Target: RegIo>, V: Deref<Target: Vram>> Bus<R, V> {
    pub fn new(regs: R, vram: V, at: Places, allow: [u8; RB_CMD_SIZE], delay: fn(u64)) -> Bus<R, V> {
        Bus { regs, vram, at, allow, refused: 0, delay }
    }

    fn refuse(&mut self) -> bool {
        self.refused = self.refused.saturating_add(1);
        false
    }

    /// Accesses refused since the attach.
    pub fn refused(&self) -> u32 {
        self.refused
    }

    /// DMCUB_INBOX1_WPTR as the card holds it (the Reload's way out when the ring's holder stopped mid-command).
    pub fn wptr(&mut self) -> Option<u32> {
        self.regs.read32(self.at.wptr)
    }

    /// `hubp401_update_mall_sel(hubp, mall_sel, cursor)` on lit HUBP `p`: two read-modify-writes, each written back
    /// also when nothing changes (Linux's REG_UPDATE_2). False when the HUBP is not lit or an access failed.
    pub fn update_mall_sel(&mut self, p: usize, mall_sel: u32, cursor: bool) -> bool {
        if p >= HUBPS || self.at.lit & 1 << p == 0 || mall_sel > 3 {
            return self.refuse();
        }
        let b = self.at.mall[p];
        let Some(v) = self.regs.read32(b) else { return false };
        if !self.regs.write32(b, mall_first(v, mall_sel, cursor)) {
            return false;
        }
        let Some(v) = self.regs.read32(b) else { return false };
        self.regs.write32(b, mall_second(v))
    }
}

impl<R: Deref<Target: RegIo>, V: Deref<Target: Vram>> InboxIo for Bus<R, V> {
    fn rptr(&mut self) -> Option<u32> {
        self.regs.read32(self.at.rptr)
    }
    fn set_wptr(&mut self, v: u32) -> bool {
        if !v.is_multiple_of(RB_CMD_SIZE as u32) || v >= RB_SIZE {
            return self.refuse();
        }
        self.vram.drain();
        self.regs.write32(self.at.wptr, v)
    }
    fn gpint(&mut self) -> Option<u32> {
        self.regs.read32(self.at.gpint)
    }
    fn set_gpint(&mut self, v: u32) -> bool {
        if dmubcmd::gpint_verdict(v, self.at.lit).is_err() {
            return self.refuse();
        }
        self.regs.write32(self.at.gpint, v)
    }
    fn put(&mut self, off: u32, e: &[u8; RB_CMD_SIZE]) -> bool {
        if *e != self.allow && *e != super::dcnidle::off() {
            return self.refuse();
        }
        if !off.is_multiple_of(RB_CMD_SIZE as u32) || off + RB_CMD_SIZE as u32 > RB_SIZE {
            return self.refuse();
        }
        self.vram.write(self.at.inbox + u64::from(off), e)
    }
    fn read64(&mut self, off: u32) -> Option<u64> {
        if !off.is_multiple_of(8) || off + 8 > RB_SIZE {
            self.refuse();
            return None;
        }
        self.vram.read64(self.at.inbox + u64::from(off))
    }
    fn delay_us(&mut self, us: u64) {
        (self.delay)(us)
    }
}
