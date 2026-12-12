//! The OTG's timing as the waits and the vblank clock use it, and its frame counter extended to 64 bits.

/// The OTG's timing as the waits and the vblank clock use it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// One line in picoseconds (H_TOTAL / pixel clock).
    pub line_ps: u64,
    pub v_total: u32,
    /// OTG_V_BLANK_START: the first line of vertical blanking.
    pub vblank_start: u32,
}

impl Timing {
    /// From totals, pixel clock (Hz) and the blank start; None if any is zero.
    pub fn new(h_total: u32, v_total: u32, pixel_hz: u64, vblank_start: u32) -> Option<Timing> {
        if h_total == 0 || v_total == 0 || pixel_hz == 0 {
            return None;
        }
        let line_ps = u64::from(h_total).checked_mul(1_000_000_000_000)? / pixel_hz;
        (line_ps != 0).then_some(Timing { line_ps, v_total, vblank_start: vblank_start % v_total })
    }
    pub fn period_ns(&self) -> u64 {
        self.line_ps * u64::from(self.v_total) / 1000
    }
    pub fn refresh_mhz(&self) -> u32 {
        let p = self.period_ns();
        if p == 0 { 0 } else { (1_000_000_000_000 / p).min(u64::from(u32::MAX)) as u32 }
    }
    /// Nanoseconds since the last vblank start, for the OTG on `line`.
    pub fn since_vblank_ns(&self, line: u32) -> u64 {
        let lines = (u64::from(line) + u64::from(self.v_total) - u64::from(self.vblank_start)) % u64::from(self.v_total);
        lines * self.line_ps / 1000
    }
}

/// The 64-bit frame count after `old` for a 24-bit counter reading `c24` taken after `old` was stored: a low
/// part below the stored one is a wrap.
pub fn extend_from(old: u64, c24: u32) -> u64 {
    const M: u64 = 0xFF_FFFF;
    let c = u64::from(c24) & M;
    let v = (old & !M) | c;
    if c < old & M { v + (1 << 24) } else { v }
}
