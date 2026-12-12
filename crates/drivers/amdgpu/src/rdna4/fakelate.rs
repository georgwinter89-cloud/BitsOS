//! Wave 50: the model's face for Linux's late init and for GFXOFF (`latestage`, `gfxoff`). It answers the late
//! section's registers as the card answered Linux (init.txt 9823-9950) and refuses every write Linux would not
//! make there:
//!
//! - the graphics block's gating registers only inside the RLC's safe mode, each only with Linux's change of what
//!   it holds (`cg12`), the safe mode entered with 3 and left with 1 (its CMD bit reads 1 once, then clears);
//! - HDP's memory power only while its clock override is on; LSDMA's off before on; the self-ring aperture's
//!   control only after both halves of its base; MMHUB's and ATHUB's gating only as Linux's change;
//! - AllowGfxOff only after the late stage's power gating and not while allowed, DisallowGfxOff only while
//!   allowed.
//!
//! **While GFXOFF is allowed no GC register may be read or written** (`refuses_asleep`): the model's rule for
//! "the block may be powered down"; a read answers nothing, a write is refused. GC's registers are all that
//! gc_12_0_0's header names (`cg12::GFXOFF_SEG_END`), the copy engines' and GFXHUB's fault registers among them
//! (row `gfxoff-gc-access`). A doorbell is no register: the job half rings them as Linux does.

use super::fakemodel::Model;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use rdna4_core::cg12 as c;
use rdna4_core::regmap::Reg;
use rdna4_core::smu14::msg;
use rdna4_core::{gc12ring, ipfacts};

/// The values the card answered Linux before the late section (init.txt 9908-9950).
const BEFORE: [(Reg, u32); 13] = [
    (c::HDP_CLK_CNTL, 0x0000_000F),
    (c::HDP_MEM_POWER_CTRL, 0x9F50_9F50),
    (c::DAGB0_CNTL_MISC2, 0x0000_0040),
    (c::DAGB1_CNTL_MISC2, 0x0000_0040),
    (c::ATHUB_MISC_CNTL, 0x5383_15C8),
    (c::RLC_CGTT_MGCG_OVERRIDE, 0x0000_07FF),
    (c::RLC_CGCG_CGLS_CTRL, 0x0001_003C),
    (c::RLC_CGCG_CGLS_CTRL_3D, 0x0000_003C),
    (c::CP_RB_WPTR_POLL_CNTL, 0x0040_0000),
    (c::SDMA0_RLC_CGCG_CTRL, 0x0040_0000),
    (c::SDMA1_RLC_CGCG_CTRL, 0x0040_0000),
    (c::LSDMA_MEM_POWER_CTRL, 0),
    (c::SELFRING_CNTL, 0),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Safe {
    #[default]
    Off,
    /// Entered; the next read still shows CMD.
    Asked,
    On,
}

#[derive(Default)]
pub struct FakeLate {
    vals: BTreeMap<u32, u32>,
    safe: Safe,
    /// Both halves of the self-ring base were written.
    base: [bool; 2],
    /// LSDMA's memory power was written off since the last on.
    lsdma_off: bool,
    /// The last change of RLC_CGTT_MGCG_OVERRIDE Linux makes was written: the gating stands.
    pub cg_done: bool,
    /// LSDMA's power gating went on (the late stage's last write).
    pub pg_done: bool,
    /// AllowGfxOff was taken and no Disallow since.
    pub allowed: bool,
    pub allows: u32,
    pub disallows: u32,
    /// GC accesses refused while GFXOFF was allowed.
    pub asleep_refused: u32,
    /// Tests: the RLC keeps its safe mode's CMD bit (it never ends the handshake).
    pub safe_stuck: bool,
    /// Tests: this late register's write is refused (a card that does not take it).
    pub refuse_byte: Option<u32>,
}

impl FakeLate {
    pub fn new(n: &super::nbregs::NbRegs) -> FakeLate {
        let mut vals = BTreeMap::new();
        for (r, v) in BEFORE {
            vals.insert(n.byte(r).expect("the measured table places the late registers"), v);
        }
        FakeLate { vals, ..FakeLate::default() }
    }
}

impl Model {
    fn late_byte(&self, r: Reg) -> Option<u32> {
        self.nb.n.byte(r)
    }

    fn late_is(&self, byte: u32, r: Reg) -> bool {
        self.late_byte(r) == Some(byte)
    }

    /// A GC register the model refuses while GFXOFF is allowed (see the file's head).
    pub(super) fn refuses_asleep(&mut self, byte: u32) -> bool {
        if !self.late.allowed {
            return false;
        }
        let dw = byte / 4;
        let Some(gc) = ipfacts::find(&ipfacts::TABLE, ipfacts::hw::GC, 0) else { return false };
        let gated = (0..2).any(|i| (gc.bases[i]..gc.bases[i] + c::GFXOFF_SEG_END[i]).contains(&dw));
        if gated {
            self.late.asleep_refused += 1;
            self.refused.push(format!("byte {byte:#x}: a GC register while GFXOFF is allowed (no hold took it back)"));
            return true;
        }
        false
    }

    pub(super) fn late_read(&mut self, byte: u32) -> Option<u32> {
        if self.late_is(byte, c::RLC_CNTL) {
            // A test's answer (`late_poke`) before the model's own.
            return Some(self.late.vals.get(&byte).copied().unwrap_or(u32::from(self.gc_awake()) * c::RLC_ENABLE_F32));
        }
        if self.late_is(byte, c::RLC_SAFE_MODE) {
            return Some(match self.late.safe {
                Safe::Asked => {
                    self.late.safe = Safe::On;
                    c::SAFE_MODE_ENTER
                }
                Safe::On if self.late.safe_stuck => c::SAFE_MODE_ENTER,
                Safe::On => c::SAFE_MODE_ENTER & !c::SAFE_MODE_CMD,
                Safe::Off => 0,
            });
        }
        if self.late_is(byte, c::CP_INT_CNTL) {
            return Some(self.cp.val(&self.nb.n, gc12ring::CP_INT_CNTL_RING0));
        }
        self.late.vals.get(&byte).copied()
    }

    /// A write of a late register: `Some(reached)`, or `None` for any other byte.
    pub(super) fn late_write(&mut self, byte: u32, v: u32) -> Option<bool> {
        let ring0 = self.late_is(byte, gc12ring::CP_INT_CNTL_RING0);
        if ring0 && self.late.safe != Safe::On {
            return None;
        }
        let known = self.late.vals.contains_key(&byte) || [c::RLC_SAFE_MODE, c::CP_INT_CNTL, c::SELFRING_BASE_LOW, c::SELFRING_BASE_HIGH].iter().any(|r| self.late_is(byte, *r)) || ring0;
        if !known {
            return None;
        }
        let name = self.regs.reg_at(byte).map(|r| r.name).or_else(|| super::linuxseq::name_of(byte / 4)).unwrap_or("a late register");
        if self.late.refuse_byte == Some(byte) {
            return Some(self.refuse(format!("{name} written {v:#x}: the test's card takes no write there")));
        }
        Some(match self.late_judge(byte, v) {
            Ok(()) => true,
            Err(why) => self.refuse(format!("{name} written {v:#x}: {why}")),
        })
    }

    fn late_judge(&mut self, byte: u32, v: u32) -> Result<(), String> {
        let is = |m: &Model, r| m.late_is(byte, r);
        let cur = self.late.vals.get(&byte).copied().unwrap_or(0);
        if is(self, c::RLC_SAFE_MODE) {
            return match (v, self.late.safe) {
                (c::SAFE_MODE_ENTER, Safe::Off) if self.gc_awake() => {
                    self.late.safe = Safe::Asked;
                    Ok(())
                }
                (c::SAFE_MODE_CMD, Safe::On) => {
                    self.late.safe = Safe::Off;
                    Ok(())
                }
                _ => Err(String::from("Linux enters the RLC's safe mode with 3 once the RLC runs and leaves it with 1 (gfx_v12_0.c:4031-4052)")),
            };
        }
        let gc_cg = c::GC_CG.iter().any(|r| is(self, *r)) || is(self, gc12ring::CP_INT_CNTL_RING0);
        if gc_cg && self.late.safe != Safe::On {
            return Err(String::from("the graphics block's gating outside the RLC's safe mode (gfx_v12_0.c:4344-4370)"));
        }
        if is(self, c::RLC_CGTT_MGCG_OVERRIDE) {
            let linux = core::iter::once(c::coarse_override as fn(u32) -> u32).chain(c::OVERRIDE_STEPS).any(|f| f(cur) == v && v != cur);
            if !linux {
                return Err(format!("not one of Linux's changes of {cur:#x} (cg12::coarse_override, OVERRIDE_STEPS; Linux writes only a change)"));
            }
            self.late.cg_done |= v == c::perf_override(v) && v == c::sram_override(v) && v == c::repeater_override(v) && v == c::mgcg_override(v) && v == c::coarse_override(v);
        } else if is(self, c::RLC_CGCG_CGLS_CTRL) || is(self, c::RLC_CGCG_CGLS_CTRL_3D) {
            want(c::cgcg_ctrl(cur), v, cur, true)?;
        } else if is(self, c::CP_RB_WPTR_POLL_CNTL) {
            want(c::POLL_CNTL, v, cur, true)?;
        } else if is(self, c::SDMA0_RLC_CGCG_CTRL) || is(self, c::SDMA1_RLC_CGCG_CTRL) {
            want(c::sdma_cgcg(cur), v, cur, false)?;
        } else if is(self, c::CP_INT_CNTL) || is(self, gc12ring::CP_INT_CNTL_RING0) {
            let ring = self.cp.val(&self.nb.n, gc12ring::CP_INT_CNTL_RING0);
            want(c::gui_idle(ring), v, ring, false)?;
            if let Some(b) = self.late_byte(gc12ring::CP_INT_CNTL_RING0) {
                self.cp.vals.insert(b, v);
            }
            return Ok(());
        } else if is(self, c::HDP_CLK_CNTL) {
            if v != cur | c::HDP_RC_MEM_CLK_SOFT_OVERRIDE && v != cur & !c::HDP_RC_MEM_CLK_SOFT_OVERRIDE {
                return Err(String::from("Linux only switches RC_MEM_CLK_SOFT_OVERRIDE here (hdp_v7_0.c:45-48, :107-109)"));
            }
        } else if is(self, c::HDP_MEM_POWER_CTRL) {
            let clk = self.late_byte(c::HDP_CLK_CNTL).and_then(|b| self.late.vals.get(&b)).copied().unwrap_or(0);
            if clk & c::HDP_RC_MEM_CLK_SOFT_OVERRIDE == 0 {
                return Err(String::from("HDP's memory power changed without the clock override on (hdp_v7_0.c:43-48)"));
            }
            if v != c::hdp_mem_off(cur) && v != c::hdp_mem_sd(cur) {
                return Err(String::from("not Linux's all-off or SD of what it holds (hdp_v7_0.c:51-104)"));
            }
        } else if is(self, c::DAGB0_CNTL_MISC2) || is(self, c::DAGB1_CNTL_MISC2) {
            want(c::dagb_gated(cur), v, cur, true)?;
        } else if is(self, c::ATHUB_MISC_CNTL) {
            if v != c::athub_mgcg(cur) && v != c::athub_ls(cur) || v == cur {
                return Err(String::from("not Linux's change of CG_ENABLE or CG_MEM_LS_ENABLE (athub_v4_1_0.c:57-90)"));
            }
        } else if is(self, c::LSDMA_MEM_POWER_CTRL) {
            match (v == c::lsdma_off(cur), v == c::lsdma_on(cur), self.late.lsdma_off) {
                (true, _, _) => self.late.lsdma_off = true,
                (false, true, true) => {
                    self.late.lsdma_off = false;
                    self.late.pg_done = self.late.cg_done;
                }
                _ => return Err(String::from("Linux writes MEM_POWER_CTRL_EN off, then on (lsdma_v7_0.c:104-115)")),
            }
        } else if is(self, c::SELFRING_BASE_LOW) || is(self, c::SELFRING_BASE_HIGH) {
            self.late.base[usize::from(is(self, c::SELFRING_BASE_HIGH))] = true;
        } else if is(self, c::SELFRING_CNTL) && (v != c::SELFRING_ON || self.late.base != [true; 2]) {
            return Err(String::from("Linux enables the aperture (EN, MODE) right after both halves of its base (nbif_v6_3_1.c:319-339)"));
        }
        self.late.vals.insert(byte, v);
        Ok(())
    }

    /// A message of `refuse::SMU_POWER` with its argument, as the late model takes it, or why Linux would not
    /// have sent it now.
    pub(super) fn late_power(&mut self, m: u16, arg: u32) -> Result<(), String> {
        let l = &mut self.late;
        match m {
            msg::ALLOW_GFXOFF if arg == 0 && l.pg_done && !l.allowed => {
                (l.allowed, l.allows) = (true, l.allows + 1);
                Ok(())
            }
            msg::ALLOW_GFXOFF => Err(String::from("AllowGfxOff before the late stage's gating, while allowed, or with an argument")),
            msg::DISALLOW_GFXOFF if arg == 0 && l.allowed => {
                (l.allowed, l.disallows) = (false, l.disallows + 1);
                Ok(())
            }
            msg::DISALLOW_GFXOFF => Err(String::from("DisallowGfxOff while not allowed, or with an argument")),
            _ => Err(format!("message {m:#x} argument {arg:#x}: no power message of Linux's in this order")),
        }
    }
}

/// `v` is Linux's change `linux` of `cur`; `changed`: Linux writes only when it changes something (`def != data`).
fn want(linux: u32, v: u32, cur: u32, changed: bool) -> Result<(), String> {
    if v != linux || (changed && v == cur) {
        return Err(format!("Linux writes {linux:#x} over {cur:#x}{}", if changed { " and only when that changes it" } else { "" }));
    }
    Ok(())
}

impl Model {
    /// What the late model holds for this byte (the tests' look).
    pub fn late_peek(&self, byte: u32) -> Option<u32> {
        self.late.vals.get(&byte).copied()
    }

    /// A card whose register held another value before the late stage (the tests' answers).
    pub fn late_poke(&mut self, byte: u32, v: u32) {
        self.late.vals.insert(byte, v);
    }
}
