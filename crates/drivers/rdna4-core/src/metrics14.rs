//! Wave 44: the PMFW's metrics table as Linux reads a temperature from it (`smu_v14_0_2_read_sensor`,
//! `P:` pm/swsmu/smu14/smu_v14_0_2_ppt.c:801-880, over `smu_v14_0_2_get_smu_metrics_data` P:624-720): one
//! TransferTableSmu2Dram of table 5 (`TABLE_SMU_METRICS`, pm/swsmu/inc/pmfw_if/smu14_driver_if_v14_0.h:1867,
//! mapped by P:227-239) into the driver table (`smu_cmn_update_table`, pm/swsmu/smu_cmn.c:1109-1160), then
//! `sizeof(SmuMetricsExternal_t)` bytes copied out of it, and `AvgTemperature[TEMP_x] * 1000` (P:690-710).
//!
//! The offsets are the C compiler's for Linux's headers (`tests/pptable_offsets.rs` holds them so). Stricter
//! than Linux: a buffer shorter than the table is an error (Linux's memcpy cannot fail), and the parse says when
//! the three temperatures are all 0 (a table nothing wrote reads 0 degrees).

use crate::pptable14::{TEMP_EDGE, TEMP_HOTSPOT, TEMP_MEM};

/// `TABLE_SMU_METRICS`.
pub const TABLE_SMU_METRICS: u32 = 5;
/// TransferTableSmu2Dram's argument for it: `((argument & 0xFFFF) << 16) | table_id` with argument 0
/// (smu_cmn.c:1140, from `smu_cmn_get_metrics_table` :1209-1213). The trace's late init sends exactly this
/// (init.txt lines 9904 and 9954).
pub const TRANSFER_ARG: u32 = TABLE_SMU_METRICS;
/// `sizeof(SmuMetricsExternal_t)`: what Linux copies out of the driver table.
pub const METRICS_BYTES: usize = 412;
/// `sizeof(SmuMetrics_t)`, the part in front of the spare words.
pub const SMU_METRICS_BYTES: usize = 260;
/// `offsetof(SmuMetrics_t, MetricsCounter)`.
pub const METRICS_COUNTER: usize = 104;
/// `offsetof(SmuMetrics_t, AvgTemperature)`, an array of `TEMP_COUNT` u16 in degrees Celsius.
pub const AVG_TEMPERATURE: usize = 140;
pub const TEMP_COUNT: usize = 12;
/// `offsetof(SmuMetrics_t, AvgTemperatureFanIntake)`.
pub const AVG_TEMPERATURE_FAN_INTAKE: usize = 164;

/// Wave 46: the fields `smu_v14_0_2_get_smu_metrics_data` reads for INFO's sensors (P:640-716):
/// `offsetof(SmuMetrics_t, CurrClock)`, an array of `PPCLK_COUNT` u32 in MHz by `PPCLK_e`.
pub const CURR_CLOCK: usize = 0;
pub const PPCLK_COUNT: usize = 11;
/// `PPCLK_UCLK` (smu14_driver_if_v14_0.h's `PPCLK_e`).
pub const PPCLK_UCLK: usize = 2;
/// `AverageGfxclkFrequencyPreDs`, `AverageGfxclkFrequencyPostDs` (MHz).
pub const AVG_GFXCLK_PRE_DS: usize = 46;
pub const AVG_GFXCLK_POST_DS: usize = 48;
/// `AvgVoltage[SVI_PLANE_COUNT]` (mV), `SVI_PLANE_VDD_GFX` its first.
pub const AVG_VOLTAGE: usize = 108;
pub const SVI_PLANE_VDD_GFX: usize = 0;
/// `AverageGfxActivity`, `AverageUclkActivity` (%), `AverageSocketPower` (W).
pub const AVG_GFX_ACTIVITY: usize = 124;
pub const AVG_UCLK_ACTIVITY: usize = 126;
pub const AVG_SOCKET_POWER: usize = 136;
/// `SMU_14_0_2_BUSY_THRESHOLD` (P:623): at or below it the clock after deep sleep is the one reported.
pub const BUSY_THRESHOLD: u16 = 5;

/// Wave 50: what `smu_v14_0_2_get_gpu_metrics` (P:2165-2240) reads besides, for the idle power in the journal.
/// `PPCLK_GFXCLK`, `PPCLK_SOCCLK`, `PPCLK_FCLK`, `PPCLK_DCFCLK` (`PPCLK_e`).
pub const PPCLK_GFXCLK: usize = 0;
pub const PPCLK_SOCCLK: usize = 1;
pub const PPCLK_FCLK: usize = 3;
pub const PPCLK_DCFCLK: usize = 9;
/// `AverageGfxclkFrequencyTarget`, `AverageFclkFrequencyPostDs`, `AverageMemclkFrequencyPreDs`, `..PostDs` (MHz).
pub const AVG_GFXCLK_TARGET: usize = 44;
pub const AVG_FCLK_POST_DS: usize = 52;
pub const AVG_MEMCLK_PRE_DS: usize = 54;
pub const AVG_MEMCLK_POST_DS: usize = 56;
/// `AverageVcn0ActivityPercentage` (%), `AverageTotalBoardPower` (W).
pub const AVG_VCN0_ACTIVITY: usize = 128;
pub const AVG_TOTAL_BOARD_POWER: usize = 138;
/// `PcieRate`, `PcieWidth`, `AvgFanPwm` (u8 each), `AvgFanRpm` (u16).
pub const PCIE_RATE: usize = 166;
pub const PCIE_WIDTH: usize = 167;
pub const AVG_FAN_PWM: usize = 168;
pub const AVG_FAN_RPM: usize = 170;
/// `ThrottlingPercentage[THROTTLER_COUNT]`, one u8 per throttler (`THROTTLER_*_BIT`, D:195-216).
pub const THROTTLING_PERCENTAGE: usize = 172;
pub const THROTTLER_COUNT: usize = 21;

/// Linux's millidegrees (`SMU_TEMPERATURE_UNITS_PER_CENTIGRADES`, pm/swsmu/inc/amdgpu_smu.h:37).
pub const MILLI: u32 = 1000;

/// The temperatures of one read, degrees Celsius (moving averages of the PMFW, not instant values).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Temps {
    pub edge: u16,
    pub hotspot: u16,
    pub mem: u16,
    /// Every entry of `AvgTemperature`, in `TEMP_e`'s order.
    pub all: [u16; TEMP_COUNT],
    pub counter: u32,
}

impl Temps {
    /// What `read_sensor` answers for AMDGPU_PP_SENSOR_HOTSPOT_TEMP.
    pub const fn hotspot_milli(&self) -> u32 {
        self.hotspot as u32 * MILLI
    }

    /// The three Linux's handler and hwmon read are all 0: a table nobody wrote, most likely.
    pub const fn all_zero(&self) -> bool {
        self.edge == 0 && self.hotspot == 0 && self.mem == 0
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

/// The documented fields out of the bytes Linux copies.
pub fn parse(b: &[u8]) -> Result<Temps, &'static str> {
    if b.len() < METRICS_BYTES {
        return Err("the metrics table is shorter than SmuMetricsExternal_t");
    }
    let mut all = [0u16; TEMP_COUNT];
    for (i, t) in all.iter_mut().enumerate() {
        *t = u16_at(b, AVG_TEMPERATURE + 2 * i);
    }
    Ok(Temps { edge: all[TEMP_EDGE], hotspot: all[TEMP_HOTSPOT], mem: all[TEMP_MEM], all, counter: u32_at(b, METRICS_COUNTER) })
}

/// Wave 46: what INFO's sensors read of one table besides the temperatures (Linux's units: MHz, %, W, mV).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    pub temps: Temps,
    pub uclk_now: u32,
    pub gfxclk_pre_ds: u16,
    pub gfxclk_post_ds: u16,
    pub gfx_activity: u16,
    pub uclk_activity: u16,
    pub socket_power: u16,
    pub vddgfx: u16,
    /// Wave 50 (P:2165-2240, for the journal).
    pub gfxclk_now: u32,
    pub socclk_now: u32,
    pub fclk_now: u32,
    pub dcfclk_now: u32,
    pub gfxclk_target: u16,
    pub fclk_post_ds: u16,
    pub memclk_pre_ds: u16,
    pub memclk_post_ds: u16,
    pub vcn_activity: u16,
    pub board_power: u16,
    pub pcie_rate: u8,
    pub pcie_width: u8,
    pub fan_pwm: u8,
    pub fan_rpm: u16,
    /// `smu_v14_0_2_get_throttler_status` (P:611-621): bit i set when throttler i holds the card back at all.
    pub throttle: u32,
}

impl Metrics {
    /// `METRICS_AVERAGE_GFXCLK` (P:663-667): the clock after deep sleep while the engine is nearly idle.
    pub const fn gfxclk(&self) -> u16 {
        if self.gfx_activity <= BUSY_THRESHOLD { self.gfxclk_post_ds } else { self.gfxclk_pre_ds }
    }

    /// gpu_metrics' `average_uclk_frequency` (P:2206-2209), from the memory clock's two averages.
    pub const fn memclk(&self) -> u16 {
        if self.uclk_activity <= BUSY_THRESHOLD { self.memclk_post_ds } else { self.memclk_pre_ds }
    }
}

/// `smu_v14_0_2_get_throttler_status`: the throttlers whose percentage is not 0, as bits.
pub fn throttler_status(b: &[u8]) -> u32 {
    b[THROTTLING_PERCENTAGE..THROTTLING_PERCENTAGE + THROTTLER_COUNT].iter().enumerate().fold(0, |s, (i, p)| if *p != 0 { s | 1 << i } else { s })
}

/// Linux's names of the throttlers (`THROTTLER_*_BIT`, D:195-216), in bit order.
pub const THROTTLER_NAMES: [&str; THROTTLER_COUNT] = [
    "TEMP_EDGE", "TEMP_HOTSPOT", "TEMP_HOTSPOT_GFX", "TEMP_HOTSPOT_SOC", "TEMP_MEM", "TEMP_VR_GFX", "TEMP_VR_SOC", "TEMP_VR_MEM0", "TEMP_VR_MEM1", "TEMP_LIQUID0", "TEMP_LIQUID1",
    "TEMP_PLX", "TDC_GFX", "TDC_SOC", "PPT0", "PPT1", "PPT2", "PPT3", "FIT", "GFX_APCC_PLUS", "GFX_DVO",
];

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// `parse` and the sensors' fields of the same bytes.
pub fn parse_metrics(b: &[u8]) -> Result<Metrics, &'static str> {
    let temps = parse(b)?;
    Ok(Metrics {
        temps,
        uclk_now: u32_at(b, CURR_CLOCK + 4 * PPCLK_UCLK),
        gfxclk_pre_ds: u16_at(b, AVG_GFXCLK_PRE_DS),
        gfxclk_post_ds: u16_at(b, AVG_GFXCLK_POST_DS),
        gfx_activity: u16_at(b, AVG_GFX_ACTIVITY),
        uclk_activity: u16_at(b, AVG_UCLK_ACTIVITY),
        socket_power: u16_at(b, AVG_SOCKET_POWER),
        vddgfx: u16_at(b, AVG_VOLTAGE + 2 * SVI_PLANE_VDD_GFX),
        gfxclk_now: u32_at(b, CURR_CLOCK + 4 * PPCLK_GFXCLK),
        socclk_now: u32_at(b, CURR_CLOCK + 4 * PPCLK_SOCCLK),
        fclk_now: u32_at(b, CURR_CLOCK + 4 * PPCLK_FCLK),
        dcfclk_now: u32_at(b, CURR_CLOCK + 4 * PPCLK_DCFCLK),
        gfxclk_target: u16_at(b, AVG_GFXCLK_TARGET),
        fclk_post_ds: u16_at(b, AVG_FCLK_POST_DS),
        memclk_pre_ds: u16_at(b, AVG_MEMCLK_PRE_DS),
        memclk_post_ds: u16_at(b, AVG_MEMCLK_POST_DS),
        vcn_activity: u16_at(b, AVG_VCN0_ACTIVITY),
        board_power: u16_at(b, AVG_TOTAL_BOARD_POWER),
        pcie_rate: b[PCIE_RATE],
        pcie_width: b[PCIE_WIDTH],
        fan_pwm: b[AVG_FAN_PWM],
        fan_rpm: u16_at(b, AVG_FAN_RPM),
        throttle: throttler_status(b),
    })
}

/// `synthetic` with the sensors' fields as well.
pub fn synthetic_metrics(m: &Metrics, out: &mut [u8]) {
    synthetic(&m.temps, out);
    out[CURR_CLOCK + 4 * PPCLK_UCLK..CURR_CLOCK + 4 * PPCLK_UCLK + 4].copy_from_slice(&m.uclk_now.to_le_bytes());
    for (at, v) in [(PPCLK_GFXCLK, m.gfxclk_now), (PPCLK_SOCCLK, m.socclk_now), (PPCLK_FCLK, m.fclk_now), (PPCLK_DCFCLK, m.dcfclk_now)] {
        out[CURR_CLOCK + 4 * at..CURR_CLOCK + 4 * at + 4].copy_from_slice(&v.to_le_bytes());
    }
    for (at, v) in [
        (AVG_GFXCLK_PRE_DS, m.gfxclk_pre_ds),
        (AVG_GFXCLK_POST_DS, m.gfxclk_post_ds),
        (AVG_GFX_ACTIVITY, m.gfx_activity),
        (AVG_UCLK_ACTIVITY, m.uclk_activity),
        (AVG_SOCKET_POWER, m.socket_power),
        (AVG_VOLTAGE + 2 * SVI_PLANE_VDD_GFX, m.vddgfx),
        (AVG_GFXCLK_TARGET, m.gfxclk_target),
        (AVG_FCLK_POST_DS, m.fclk_post_ds),
        (AVG_MEMCLK_PRE_DS, m.memclk_pre_ds),
        (AVG_MEMCLK_POST_DS, m.memclk_post_ds),
        (AVG_VCN0_ACTIVITY, m.vcn_activity),
        (AVG_TOTAL_BOARD_POWER, m.board_power),
        (AVG_FAN_RPM, m.fan_rpm),
    ] {
        out[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    (out[PCIE_RATE], out[PCIE_WIDTH], out[AVG_FAN_PWM]) = (m.pcie_rate, m.pcie_width, m.fan_pwm);
    for (i, p) in out[THROTTLING_PERCENTAGE..THROTTLING_PERCENTAGE + THROTTLER_COUNT].iter_mut().enumerate() {
        *p = u8::from(m.throttle & 1 << i != 0);
    }
}

/// A table as a PMFW would write it, for the fakes: the temperatures and the counter, zeros elsewhere.
pub fn synthetic(t: &Temps, out: &mut [u8]) {
    let mut all = t.all;
    (all[TEMP_EDGE], all[TEMP_HOTSPOT], all[TEMP_MEM]) = (t.edge, t.hotspot, t.mem);
    for (i, v) in all.iter().enumerate() {
        out[AVG_TEMPERATURE + 2 * i..AVG_TEMPERATURE + 2 * i + 2].copy_from_slice(&v.to_le_bytes());
    }
    out[METRICS_COUNTER..METRICS_COUNTER + 4].copy_from_slice(&t.counter.to_le_bytes());
}
