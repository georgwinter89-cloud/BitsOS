//! Wave 46 (DU): the fake card's DMUB, a register file seeded with the answers of Linux's trace (init.txt lines
//! 1961-1973: held in reset after the secure processor's load, the windows' tops as the load left them) that
//! refuses what Linux's start would not do: a write before the secure processor loaded the DMUB's program, a
//! release with a window, a mailbox or a boot option missing or with the wrong bytes in its memory, anything that
//! is a DMUB command (a mailbox's pointer, a GPINT word), any write once it runs, and a window, mailbox or boot
//! option of another value than Linux's for the loaded file (`fakedmubvals`). After the release SCRATCH0
//! answers as the trace shows the real one: 0 for 31 reads, then 0x80 for 11, then 0x83.

use super::dmubregs::{self, DmubRegs, TOP_ENABLE as ENABLE, TOP_MASK as MASK};
use super::fakemodel::{MC_BASE, Model};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use dcn401_regs::{Reg, dcn_4_1_0 as d};

/// What SCRATCH0 says after the release, read by read: (reads, value), the last for ever (the trace's `seen`).
pub const READY: [(u32, u32); 3] = [(31, 0), (11, 0x80), (u32::MAX, 0x83)];

/// The DMUB's registers by BAR5 byte and how far its start came.
pub struct FakeDmub {
    pub regs: DmubRegs,
    pub vals: BTreeMap<u32, u32>,
    /// The secure processor took LOAD_IP_FW 51 (`fakecmd`).
    pub psp_loaded: bool,
    /// What window 3 must hold at the release.
    pub vbios: Vec<u8>,
    /// The loaded program's meta sizes (`fakedmubvals`): the fake file's until a load says otherwise.
    pub meta: super::fakedmubvals::Meta,
    /// SCRATCH0's reads since the release.
    pub reads: u32,
    /// Tests: never ready (SCRATCH0 stays 0), or only half (stays 0x80).
    pub silent: bool,
    pub partial: bool,
    /// Which registers were written (by name) at least once: the release asks for them.
    pub written: Vec<&'static str>,
    /// The stage's registers by BAR5 byte (CC_DC_PIPE_DIS left to the display file).
    by_byte: BTreeMap<u32, Reg>,
}

impl FakeDmub {
    pub fn new(regs: DmubRegs, vbios: Vec<u8>) -> FakeDmub {
        let by_byte = dmubregs::written().into_iter().filter_map(|r| Some((regs.byte(r)?, r))).collect();
        let vals = Self::held(&regs);
        FakeDmub { regs, vals, psp_loaded: false, vbios, meta: super::fakedmubvals::Meta::of(&super::fakefiles::dmcub()), reads: 0, silent: false, partial: false, written: Vec::new(), by_byte }
    }

    /// The registers as the secure processor's load leaves them (assumed the same at every load).
    fn held(regs: &DmubRegs) -> BTreeMap<u32, u32> {
        let mut vals = BTreeMap::new();
        for (r, v) in [
            (d::DMCUB_CNTL, 0x0008_00c6),
            (d::DMCUB_CNTL2, 1),
            (d::DMCUB_REGION3_CW3_TOP_ADDRESS, 0x8301_ffff),
            (d::DMCUB_REGION3_CW4_TOP_ADDRESS, 0x8400_ffff),
            (d::DMCUB_REGION3_CW5_TOP_ADDRESS, 0x8503_ffff),
            (d::DMCUB_REGION3_CW6_TOP_ADDRESS, 0x8601_ffff),
            (d::DMCUB_REGION3_CW7_TOP_ADDRESS, 0x8700_0c88),
        ] {
            if let Some(b) = regs.byte(r) {
                vals.insert(b, v);
            }
        }
        vals
    }

    /// LOAD_IP_FW 51 (`fakecmd`): the program in place, the DMUB held in reset, its start to come.
    pub fn psp_load(&mut self) {
        (self.vals, self.psp_loaded, self.reads) = (Self::held(&self.regs), true, 0);
        self.written.clear();
    }

    /// LOAD_IP_FW 51 of `image`: its meta's sizes are what the release must show.
    pub fn psp_load_of(&mut self, image: &[u8]) {
        self.meta = super::fakedmubvals::Meta::of(image);
        self.psp_load();
    }

    fn val(&self, r: Reg) -> u32 {
        self.regs.byte(r).and_then(|b| self.vals.get(&b)).copied().unwrap_or(0)
    }

    fn enabled(&self) -> bool {
        self.val(d::DMCUB_CNTL) & (1 << 16) != 0
    }

    /// Enabled and out of its soft reset.
    pub fn running(&self) -> bool {
        self.enabled() && self.val(d::DMCUB_CNTL2) & 1 == 0
    }

    /// A DMUB the VBIOS left running (no load of the secure processor put it in reset).
    pub fn left_running(&mut self) {
        for (r, v) in [(d::DMCUB_CNTL, 0x0009_00c6), (d::DMCUB_CNTL2, 0)] {
            if let Some(b) = self.regs.byte(r) {
                self.vals.insert(b, v);
            }
        }
    }

    fn scratch0(&mut self) -> u32 {
        if !self.running() {
            return self.val(d::DMCUB_SCRATCH0);
        }
        self.reads = self.reads.saturating_add(1);
        if self.silent {
            return 0;
        }
        let mut left = self.reads;
        for (n, v) in READY {
            if left <= n || (self.partial && v == 0x80) {
                return v;
            }
            left -= n;
        }
        0x83
    }
}

impl Model {
    /// A card whose DMUB is fused off (CC_DC_PIPE_DIS's DC_DMCUB_ENABLE 0, in the display's file): the stage
    /// `dmub` passes with nothing written, as Linux's "DMUB unsupported on ASIC".
    pub fn fuse_dmub_off(&mut self) {
        if let Some(b) = self.dmub.regs.byte(d::CC_DC_PIPE_DIS) {
            self.dcn.regs.insert(b, 0);
        }
    }

    /// A DMUB register (CC_DC_PIPE_DIS stays the display file's), `None` for any other byte.
    pub(super) fn dmub_read(&mut self, byte: u32) -> Option<u32> {
        let r = *self.dmub.by_byte.get(&byte)?;
        Some(if r == d::DMCUB_SCRATCH0 { self.dmub.scratch0() } else { self.dmub.val(r) })
    }

    pub(super) fn dmub_write(&mut self, byte: u32, value: u32) -> Option<bool> {
        let r = *self.dmub.by_byte.get(&byte)?;
        Some(match self.dmub_refused(r, value) {
            Some(why) => self.refuse(format!("{} {value:#010x}: {why}", r.name)),
            None => {
                self.dmub.vals.insert(byte, value);
                if !self.dmub.written.contains(&r.name) {
                    self.dmub.written.push(r.name);
                }
                true
            }
        })
    }

    fn dmub_refused(&self, r: Reg, value: u32) -> Option<String> {
        let m = &self.dmub;
        if !m.psp_loaded {
            return Some(String::from("the DMUB written before the secure processor loaded its program (LOAD_IP_FW 51): Linux starts it only after that load"));
        }
        if m.running() {
            return Some(String::from("a write while the DMUB runs: Linux's start ends with the release"));
        }
        // The mailboxes' six pointers and GPINT: Linux's reset writes them 0 (dmub_dcn401.c:117-123); any other
        // value moves a mailbox, which is a DMUB command or the DMUB's own side of one.
        if (dmubregs::POINTERS.contains(&r) || r == d::DMCUB_GPINT_DATAIN1) && value != 0 {
            return Some(String::from("a DMUB command: Linux's start sends none"));
        }
        if r == d::DMCUB_CNTL && value & (1 << 16) != 0 && !m.enabled() {
            return self.dmub_unready().or_else(|| self.dmub_values_wrong());
        }
        if r == d::DMCUB_CNTL2 && value & 1 == 0 && !m.enabled() {
            return Some(String::from("the soft reset released on a DMUB that is not enabled (dmub_dcn401_reset_release enables it first)"));
        }
        None
    }

    /// Why the DMUB cannot be released yet: Linux sets every window, mailbox and boot option first, with the VBIOS
    /// in window 3 and zeros where the DMUB keeps its state.
    fn dmub_unready(&self) -> Option<String> {
        let m = &self.dmub;
        let need = dmubregs::written().into_iter().filter(|r| ![d::DMCUB_CNTL, d::DMCUB_CNTL2].contains(r)).find(|r| !m.written.contains(&r.name));
        if let Some(r) = need {
            return Some(format!("the release before {} was written", r.name));
        }
        let tops = dmubregs::TOPS[1..5].iter().chain([&dmubregs::REGION5[2], &dmubregs::REGION6[2]]);
        if let Some(t) = tops.clone().find(|t| m.val(**t) & ENABLE == 0) {
            return Some(format!("the release with {} not enabled", t.name));
        }
        // (offset pair, DMUB base or none, top): each window's place in VRAM and its bytes.
        let at = |lo: Reg, hi: Reg| u64::from(m.val(lo)) | u64::from(m.val(hi)) << 32;
        let cw = |i: usize| (at(dmubregs::CW[i][0], dmubregs::CW[i][1]), u64::from((m.val(dmubregs::TOPS[i + 1]) & MASK).saturating_sub(m.val(dmubregs::CW[i][2]) & MASK)));
        let region6 = (at(dmubregs::REGION6[0], dmubregs::REGION6[1]), u64::from(m.val(dmubregs::REGION6[2]) & MASK) + 1);
        let (vbios, mailbox, trace, state) = (cw(0), cw(1), cw(2), cw(3));
        for (what, (mc, bytes)) in [("the VBIOS window", vbios), ("the mailbox", mailbox), ("the trace buffer", trace), ("the firmware state", state), ("the shared state", region6)] {
            if !self.in_vram(mc, bytes) || mc.checked_sub(MC_BASE).is_some_and(|o| o < self.picture.end) {
                return Some(format!("{what} at mc {mc:#x} ({bytes:#x} bytes) is not free VRAM"));
            }
        }
        if vbios.1 != m.vbios.len() as u64 {
            return Some(format!("the VBIOS window holds {:#x} bytes, the VBIOS {:#x}", vbios.1, m.vbios.len()));
        }
        let mut got = alloc::vec![0u8; m.vbios.len()];
        self.peek(vbios.0 - MC_BASE, &mut got);
        if got != m.vbios {
            return Some(String::from("window 3 does not hold the VBIOS's bytes (amdgpu_dm_dmub.c:217-218)"));
        }
        for (what, (mc, bytes)) in [("the mailbox", mailbox), ("the trace buffer", trace), ("the firmware state", state), ("the shared state", region6)] {
            let mut z = alloc::vec![0u8; bytes as usize];
            self.peek(mc - MC_BASE, &mut z);
            if z.iter().any(|b| *b != 0) {
                return Some(format!("{what} is not zeroed (amdgpu_dm_dmub.c:221-232)"));
            }
        }
        None
    }
}
