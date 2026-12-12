//! Wave 46 (DF, plan/spec/gpu-rdna4.md piece 16): the RX 9070 XT's page flip, DCN 4.0.1's sequences for the
//! scanout pair (`scanout::Scanout` over `flip::Seq`), as Linux 7.3.1 runs kwin's steady-state flip
//! (`linuxseq/dcn/flip.txt`, 100.0088 s: `commit_planes_for_stream` with UPDATE_TYPE_FAST, dc/core/dc.c):
//! - the OTG lock of the top pipe, `dcn20_pipe_control_lock` (hwss/dcn20/dcn20_hwseq.c:1392; no flip-immediate
//!   wait, no GSL) with `optc3_lock` (optc/dcn30/dcn30_optc.c:119): LOCK_SEL by a read-modify-write that writes
//!   even an unchanged value (REG_UPDATE), LOCK = 1, UPDATE_LOCK_STATUS polled;
//! - GSL off on every pipe first, `dcn20_set_flip_control_gsl` -> `hubp2_set_flip_control_surface_gsl`
//!   (dc.c:5154-5170, hubp/dcn20/dcn20_hubp.c:920), then per pipe `dcn20_update_plane_addr` ->
//!   `hubp401_program_surface_flip_and_addr` (dc.c:5199, hubp/dcn401/dcn401_hubp.c:482-537): FLIP_TYPE, VMID,
//!   both stereo fields, the TMZ bit, the address's high half before its low half ("order matters!");
//! - `optc1_unlock` (optc/dcn10/dcn10_optc.c:683), then the manual trigger once per OTG,
//!   `optc2_program_manual_trigger` (dc.c:5280-5296, optc/dcn20/dcn20_optc.c:474);
//! - landed = not `hubp2_is_flip_pending` (dcn20_hubp.c:927-953: PENDING, then the in-use address low and high,
//!   all three read before either is judged) on each pipe until the first one still pending, as
//!   `is_flip_pending_in_pipes` (dc.c:2672) walks them; the vblank counter `optc1_get_vblank_counter` (:656), the
//!   line `optc1_get_position` (:693), the CRC's result `optc1_get_crc` (:1578, read only).
//!
//! Every REG_UPDATE is a read and a write of the value read with the one field changed, so read-only bits read
//! (FLIP_CONTROL's lock status and pending delay) go back as read, and every write goes out even when nothing
//! changes, as in the trace; the 780M's `flip` skips unchanged writes and reads its lock back, Linux does neither.
//!
//! Not here, each with its reason (spec section 6, "The flip on the firmware's mode"):
//! - the DMUB's hardware lock around the flip in the trace (`dcn401_dmub_hw_control_lock`, hwss/dcn401/
//!   dcn401_hwseq.c:1569-1588) is taken only with FAMS2 or cursor offload on (Linux's FAMS2 default,
//!   dcn401_resource.c:799-805); BitsOS starts neither, so this is Linux's path with both off (row `flip-lock`),
//!   and the flip needs no DMUB at all: one that never said ready (`dmubstage::State::not_ready`, row `dmub-stop`)
//!   changes nothing here;
//! - the reads before the lock (`dcn10_wait_for_pipe_update_if_needed`, hwss/dcn10/dcn10_hwseq.c:103) run only
//!   after a full update, which BitsOS never makes;
//! - interrupts: vupdate and pflip are not enabled (their registers are no flip's), so landing is polled.
//!
//! An all-ones answer of a flip register is taken as unread, as the take-over takes it: nothing is written from it.
//!
//! Only Linux's vsync flip is here (SURFACE_FLIP_TYPE 0, the one flip.txt shows). An immediate flip is another
//! sequence in Linux (GSL enabled per pipe, `dcn20_pipe_control_lock`'s wait for no pending flip before the lock, the
//! GSL group of a split), with writes no flip.txt holds: `dcnscan::plan` refuses a lit HUBP whose type is not 0, and
//! an order to put back a found type that is not 0 (`Types::Found`) is refused before any access.

use super::dcnflipmap::{FlipMap, HubpAt, OTGS};
use crate::attach::{Pipe, Regs};
use crate::dcn::DcnError;
use crate::flip::{FlipError, LOCK_READS, Ordered, Rw, Seq, Types};
use dcn401_regs::Field;
use dcn401_regs::dcn_4_1_0::f;

/// The flip's sequences over the card's register places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dcn401 {
    pub map: FlipMap,
}

fn rd(r: &impl Regs, b: u32) -> Result<u32, FlipError> {
    r.read(b).filter(|v| *v != u32::MAX).ok_or(FlipError::Read(b))
}

/// The guard's refusal (`Listed`: not on the list, nothing went out) apart from a write the bus failed.
fn wr(r: &impl Rw, b: u32, v: u32) -> Result<(), FlipError> {
    r.write(b, v, 0).map_err(|e| match e {
        DcnError::OutOfRange => FlipError::Refused(b),
        _ => FlipError::Write(b),
    })
}

/// REG_UPDATE: the register read, one field set, written back whole.
fn update(r: &impl Rw, b: u32, field: Field, v: u32) -> Result<(), FlipError> {
    let old = rd(r, b)?;
    wr(r, b, field.put(old, v))
}

impl Dcn401 {
    fn lock(&self, r: &impl Rw, k: u32) -> Result<bool, FlipError> {
        let o = self.map.otg_at(k);
        update(r, o.control2, f::OTG0_OTG_GLOBAL_CONTROL2__OTG_MASTER_UPDATE_LOCK_SEL, k)?;
        wr(r, o.lock, f::OTG0_OTG_MASTER_UPDATE_LOCK__OTG_MASTER_UPDATE_LOCK.put(0, 1))?;
        // Linux's REG_WAIT: 10 reads 1 us apart, going on either way; an uncached read takes about that long.
        for _ in 0..LOCK_READS {
            if f::OTG0_OTG_MASTER_UPDATE_LOCK__UPDATE_LOCK_STATUS.get(rd(r, o.lock)?) != 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn unlock(&self, r: &impl Rw, k: u32) -> Result<(), FlipError> {
        wr(r, self.map.otg_at(k).lock, 0)
    }

    fn hubp(&self, p: &Pipe) -> &HubpAt {
        self.map.hubp_at(p.hubp)
    }

    /// `hubp401_program_surface_flip_and_addr` with `flip_immediate` false, `address->type`
    /// PLN_ADDR_TYPE_GRAPHICS, VMID 0, no TMZ.
    fn program(&self, r: &impl Rw, p: &Pipe, addr: u64) -> Result<(), FlipError> {
        let h = self.hubp(p);
        update(r, h.flip, f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_TYPE, 0)?;
        update(r, h.vmid, f::HUBPREQ0_VMID_SETTINGS_0__VMID, 0)?;
        update(r, h.flip, f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_MODE_FOR_STEREOSYNC, 0)?;
        update(r, h.flip, f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_IN_STEREOSYNC, 0)?;
        if addr == 0 {
            return Ok(());
        }
        update(r, h.surface, f::HUBPREQ0_DCSURF_SURFACE_CONTROL__PRIMARY_SURFACE_TMZ, 0)?;
        wr(r, h.addr_high, f::HUBPREQ0_DCSURF_PRIMARY_SURFACE_ADDRESS_HIGH__PRIMARY_SURFACE_ADDRESS_HIGH.put(0, (addr >> 32) as u32))?;
        wr(r, h.addr, f::HUBPREQ0_DCSURF_PRIMARY_SURFACE_ADDRESS__PRIMARY_SURFACE_ADDRESS.put(0, addr as u32))
    }

    fn locked_section(&self, r: &impl Rw, pipes: &[Pipe], addr: u64, otgs: u32, locked: &mut u32) -> Result<Ordered, FlipError> {
        let mut seen = true;
        for k in (0..OTGS as u32).filter(|k| otgs & (1 << k) != 0) {
            // Marked before the lock write: a write that fails half-way still gets its unlock.
            *locked |= 1 << k;
            seen &= self.lock(r, k)?;
        }
        for p in pipes {
            update(r, self.hubp(p).flip2, f::HUBPREQ0_DCSURF_FLIP_CONTROL2__SURFACE_GSL_ENABLE, 0)?;
        }
        for p in pipes {
            self.program(r, p, addr)?;
        }
        Ok(Ordered { lock_seen: seen })
    }

    /// `hubp2_is_flip_pending`: all three registers read, then judged.
    fn pending(&self, r: &impl Regs, p: &Pipe, addr: u64) -> Result<bool, FlipError> {
        let h = self.hubp(p);
        let fc = rd(r, h.flip)?;
        let lo = rd(r, h.inuse)?;
        let hi = rd(r, h.inuse_high)?;
        let inuse = u64::from(f::HUBPREQ0_DCSURF_SURFACE_EARLIEST_INUSE_HIGH__SURFACE_EARLIEST_INUSE_ADDRESS_HIGH.get(hi)) << 32
            | u64::from(f::HUBPREQ0_DCSURF_SURFACE_EARLIEST_INUSE__SURFACE_EARLIEST_INUSE_ADDRESS.get(lo));
        Ok(f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_PENDING.get(fc) != 0 || inuse != addr)
    }

    /// `optc1_get_crc` for CRC0: the CRC16s of red, green and blue packed `r << 32 | g << 16 | b`, None while the
    /// CRC is off. It is never switched on here: that takes `optc1_configure_crc`'s six writes, which no flip of
    /// Linux's makes (row `flip-crc`).
    pub fn crc_read(&self, r: &impl Regs, k: u32) -> Result<Option<u64>, FlipError> {
        let o = self.map.otg_at(k);
        if f::OTG0_OTG_CRC_CNTL__OTG_CRC_EN.get(rd(r, o.crc_cntl)?) == 0 {
            return Ok(None);
        }
        let rg = r.read(o.crc_rg).ok_or(FlipError::Read(o.crc_rg))?;
        let b = r.read(o.crc_b).ok_or(FlipError::Read(o.crc_b))?;
        let red = f::OTG0_OTG_CRC0_DATA_RG__CRC0_R_CR.get(rg);
        let green = f::OTG0_OTG_CRC0_DATA_RG__CRC0_G_Y.get(rg);
        Ok(Some(u64::from(red) << 32 | u64::from(green) << 16 | u64::from(f::OTG0_OTG_CRC0_DATA_B__CRC0_B_CB.get(b))))
    }
}

impl<R: Rw> Seq<R> for Dcn401 {
    /// The flip under each OTG's lock; the unlock runs on every path, the trigger only after a whole order.
    /// Allocates nothing (the Quiesce restore runs it with interrupts off).
    fn order(&self, r: &R, pipes: &[Pipe], addr: u64, types: Types) -> Result<Ordered, FlipError> {
        if let Some(p) = pipes.iter().find(|p| types == Types::Found && p.flip_type != 0) {
            return Err(FlipError::Refused(self.hubp(p).flip));
        }
        let otgs = pipes.iter().filter(|p| usize::from(p.otg) < OTGS).fold(0u32, |m, p| m | 1 << p.otg);
        let mut locked = 0u32;
        let res = self.locked_section(r, pipes, addr, otgs, &mut locked);
        let mut un = Ok(());
        for k in (0..OTGS as u32).rev().filter(|k| locked & (1 << k) != 0) {
            if let Err(e) = self.unlock(r, k) {
                un = un.and(Err(e));
            }
        }
        let ordered = res?;
        un?;
        for k in (0..OTGS as u32).filter(|k| otgs & (1 << k) != 0) {
            wr(r, self.map.otg_at(k).trigger, f::OTG0_OTG_TRIGA_MANUAL_TRIG__OTG_TRIGA_MANUAL_TRIG.put(0, 1))?;
        }
        Ok(ordered)
    }

    fn landed(&self, r: &R, pipes: &[Pipe], addr: u64) -> Result<bool, FlipError> {
        for p in pipes {
            if self.pending(r, p, addr)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn frame_count(&self, r: &R, k: u32) -> Result<u32, FlipError> {
        Ok(f::OTG0_OTG_STATUS_FRAME_COUNT__OTG_FRAME_COUNT.get(rd(r, self.map.otg_at(k).frame_count)?))
    }

    fn line(&self, r: &R, k: u32) -> Result<u32, FlipError> {
        Ok(f::OTG0_OTG_STATUS_POSITION__OTG_VERT_COUNT.get(rd(r, self.map.otg_at(k).position)?))
    }
}
