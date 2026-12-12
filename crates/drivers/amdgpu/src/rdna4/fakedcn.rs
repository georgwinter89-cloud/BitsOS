//! Wave 45 (DR): the fake card's display, a DCN 4.0.1 register file that answers the take-over's reads as the real
//! card answered Linux: the trace's first reads before Linux changed anything (`linuxseq/dcn/lit.txt`, made by
//! host/gaming-pc/gx-trace-dcn.py), plus the values no read of the trace holds, each declared below with its
//! reason and the row of plan/spec/gpu-rdna4.md section 7 the hardware round checks it by. Any other display
//! register answers 0 (the base fake's rule). It takes no write: the model refuses every write to a display
//! register as one it does not know (`fakehw`), and keeps it in its write log, which the tests hold empty.

use super::dcnmap::{DcnMap, inst as i, one};
use crate::gpucore::disc::Discovery;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use dcn401_regs::Reg;

/// The trace's first reads of the display (in the kernel too: the fake card's ktests read it).
pub const LIT: &str = include_str!("linuxseq/dcn/lit.txt");

/// The firmware's mode as assumed where the trace is silent: VESA CVT 1.2 reduced blanking 2560x1440 at 60 Hz
/// (total 2720 x 1481, 241.5 MHz). Its horizontal timing (blank 2672..112, sync 32) and its vertical blank
/// (1478..38, sync 5) are exactly the trace's reads; its vertical total and pixel clock are in no read.
pub const ASSUMED_PIXEL_HZ: u32 = 241_500_000;
/// The DTO's modulo, assumed to be the 720 MHz reference kwin's modeset wrote (DP_DTO0_MODULO 0x2aea5400, trace-load).
pub const ASSUMED_MODULO: u32 = 720_000_000;
/// The firmware's picture at VRAM offset 0 (the model's `picture`), at the card's MC base.
pub const ASSUMED_SURFACE_HIGH: u32 = (super::fakemodel::MC_BASE >> 32) as u32;

/// (register, value, the row of section 7, why it is assumed).
pub fn assumed() -> [(Reg, u32, &'static str, &'static str); 21] {
    const RATE: &str = "display-rate";
    const SURF: &str = "display-surface";
    const PATH: &str = "display-path";
    const DMUB: &str = "display-dmub";
    [
        (i::OTG_H_TOTAL[0], 2720 - 1, RATE, "CVT-RB's horizontal total; the trace's H blank and sync are its, H_TOTAL is only written (by kwin, 0xa9f)"),
        (i::OTG_V_TOTAL[0], 1481 - 1, RATE, "CVT-RB's vertical total: the trace shows the blank's start 1478, the total is in no read"),
        (i::DTO_PHASE[0], ASSUMED_PIXEL_HZ, RATE, "CVT-RB's 241.5 MHz with DPDTO0_INT 0 (the trace's OTG_PIXEL_RATE_DIV); PHASE is only written"),
        (i::DTO_MODULO[0], ASSUMED_MODULO, RATE, "the 720 MHz reference kwin's modeset wrote; MODULO is only written"),
        (i::ADDRESS_HIGH[0], ASSUMED_SURFACE_HIGH, SURF, "the GOP's picture at VRAM offset 0, MC 0x80_0000_0000; HUBP0's address is read only after Linux reset it"),
        (i::ADDRESS[0], 0, SURF, "as the high half"),
        (i::PITCH[0], 2560 - 1, SURF, "a pitch of 2560 pixels, the GOP's stride (pitch - 1, hubp401_program_size)"),
        (i::SURFACE_CONFIG[0], super::dcnlit::ARGB8888, SURF, "32 bits a pixel, SURFACE_PIXEL_FORMAT 8 (ARGB8888 class, hubp2_program_pixel_format)"),
        (i::TILING[0], 0, SURF, "linear (SW_MODE 0), as a UEFI framebuffer the CPU writes must be"),
        (i::VIEWPORT[0], 1440 << 16 | 2560, SURF, "the whole 2560x1440 picture"),
        (i::VIEWPORT_START[0], 0, SURF, "from its top left corner"),
        (i::SURFACE_CONTROL[0], 0, SURF, "no DCC, no TMZ"),
        (i::FLIP_CONTROL[0], 0, SURF, "no flip pending, no update lock"),
        (i::INUSE_HIGH[0], ASSUMED_SURFACE_HIGH, SURF, "the in-use address is the requested one (no flip under way); Linux reads it only in kwin's flips"),
        (i::INUSE[0], 0, SURF, "as the high half"),
        (i::VMID[0], 0, SURF, "VMID 0, the firmware's physical view"),
        (i::OTG_LOCK[0], 0, SURF, "the OTG's master update lock not held (the trace reads it only after Linux took it)"),
        (i::MPCC_TOP[0], 0, SURF, "MPCC0 blends DPP0 (Linux's pipe k = HUBP k = DPP k = MPCC k); TOP_SEL is only written (MPCC1-3 are idle, OPP_ID 0xf: not read)"),
        (i::DP_LINK[0], 0x10, PATH, "DP_LINK_TRAINING_COMPLETE: the monitor shows the picture; DP0_DP_LINK_CNTL is first read after Linux's own training (init 8325)"),
        (one::DMCUB_CNTL, 0x0008_00c6, DMUB, "Linux's first read, after the secure processor's DMUB load (init 1961); the VBIOS's state before it is in no read (it answered GPINT at init 294-313, so it ran)"),
        (one::DMCUB_CNTL2, 1, DMUB, "the same read (init 1962): soft reset"),
    ]
}

/// The display's registers by BAR5 byte, and the bytes the take-over asked for.
pub struct FakeDcn {
    pub regs: BTreeMap<u32, u32>,
    pub reads: Vec<u32>,
}

impl FakeDcn {
    /// The display of the measured card: the trace's reads, then the declared assumptions.
    pub fn measured(disc: &Discovery) -> FakeDcn {
        let map = DcnMap::from_disc(disc).expect("the measured table has a display");
        let mut regs = BTreeMap::new();
        for (dword, value) in lit_lines() {
            regs.insert(dword * 4, value);
        }
        for (r, v, _, _) in assumed() {
            if let Some(b) = map.byte(r) {
                regs.insert(b, v);
            }
        }
        FakeDcn { regs, reads: Vec::new() }
    }

    /// A register of the display file, logged; None for any other byte (the rest of the model answers it).
    pub fn read(&mut self, byte: u32) -> Option<u32> {
        let v = *self.regs.get(&byte)?;
        self.reads.push(byte);
        Some(v)
    }

    pub fn set(&mut self, map: &DcnMap, r: Reg, v: u32) {
        if let Some(b) = map.byte(r) {
            self.regs.insert(b, v);
        }
    }
}

/// (dword, value) of each line of `LIT`: `<where> R NAME 0xdword 0xvalue <rule> t=<s>`.
pub fn lit_lines() -> impl Iterator<Item = (u32, u32)> {
    LIT.lines().filter(|l| !l.starts_with('#')).filter_map(|l| {
        let mut t = l.split_whitespace().skip(3);
        let hex = |s: Option<&str>| s.and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok());
        Some((hex(t.next())?, hex(t.next())?))
    })
}
