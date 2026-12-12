//! Wave 58 (DS): the display's mailbox to the PMFW as DCN 4.0.1's clock manager drives it. `H:` is Linux 7.3.1's
//! display/dc/clk_mgr/dcn401/dalsmc.h (the one `dcn401_clk_mgr_smu_msg.c` includes: the dcn30, dcn32 and dcn60
//! copies number the same messages otherwise), `I:` dcn401_smu14_driver_if.h there, `S:` dcn401_clk_mgr_smu_msg.c.
//! Its numbers are NOT the driver mailbox's (`smu14::msg`): 0x0E here is NumOfDisplays, there
//! SetDriverDramAddrHigh; 0x08 here TransferTableDram2Smu, there EnableAllSmuFeatures. The two never share a
//! table (`refuse::dal_verdict` beside `refuse::smu_verdict`). Facts and arithmetic only.

/// H:20-48.
pub mod msg {
    pub const GET_SMU_VERSION: u16 = 0x02;
    pub const GET_DRIVER_IF_VERSION: u16 = 0x03;
    pub const GET_MSG_HEADER_VERSION: u16 = 0x04;
    pub const SET_DAL_DRAM_ADDR_HIGH: u16 = 0x05;
    pub const SET_DAL_DRAM_ADDR_LOW: u16 = 0x06;
    pub const TRANSFER_TABLE_DRAM2SMU: u16 = 0x08;
    pub const SET_HARD_MIN_BY_FREQ: u16 = 0x09;
    pub const SET_HARD_MAX_BY_FREQ: u16 = 0x0A;
    pub const GET_DPM_FREQ_BY_INDEX: u16 = 0x0B;
    pub const GET_DC_MODE_MAX_DPM_FREQ: u16 = 0x0C;
    pub const SET_MIN_DEEP_SLEEP_DCFCLK: u16 = 0x0D;
    pub const NUM_OF_DISPLAYS: u16 = 0x0E;
    pub const BACO_AUDIO_D3PME: u16 = 0x10;
    pub const SET_WORST_CASE_UCLK_LATENCY: u16 = 0x13;
    pub const DCN_EXIT_RESET: u16 = 0x14;
    pub const RETURN_HARD_MIN_STATUS: u16 = 0x15;
    pub const ACTIVE_UCLK_FCLK: u16 = 0x18;
    pub const IDLE_UCLK_FCLK: u16 = 0x19;
    pub const SET_UCLK_PSTATE_ALLOW: u16 = 0x1A;
    pub const GET_NUM_UMC_CHANNELS: u16 = 0x1C;
}

/// H:49, `DALSMC_Message_Count`.
pub const MESSAGE_COUNT: u16 = 0x1D;

/// `PPCLK_e` (I:10-24): the clock ids of SetHardMinByFreq, GetDpmFreqByIndex and the hard-min status bits.
pub mod ppclk {
    pub const GFXCLK: u8 = 0;
    pub const SOCCLK: u8 = 1;
    pub const UCLK: u8 = 2;
    pub const FCLK: u8 = 3;
    pub const DISPCLK: u8 = 6;
    pub const DPPCLK: u8 = 7;
    pub const DPREFCLK: u8 = 8;
    pub const DCFCLK: u8 = 9;
    pub const DTBCLK: u8 = 10;
}

/// `TABLE_WATERMARKS` (I:57), the one table DC hands the PMFW.
pub const TABLE_WATERMARKS: u32 = 2;

/// `dcn401_smu_wait_for_response(clk_mgr, 10, 200000)` (S:37-53, :61, :73): one read, then 10 us, while
/// `max_retries--`, so at most 200001 reads 10 us apart.
pub const WAIT_READS: u32 = 200_001;
pub const WAIT_STEP_US: u64 = 10;

/// `dcn401_smu_wait_hard_min_status` (S:255-283): ReturnHardMinStatus again 500 us after an answer without the
/// clock's bit, until 1 s of waits are summed (each message's own polls counted, S:100-114).
pub const HARD_MIN_RETRY_US: u64 = 500;
pub const HARD_MIN_WAIT_US: u64 = 1_000_000;

/// The clock a hard minimum's or a clock question's argument names: `(clk << 16) | freq_mhz` (S:296-297).
pub const fn clock_of(arg: u32) -> u32 {
    arg >> 16
}

/// ReturnHardMinStatus's answer has the clock's bit: its hard minimum is in force (S:278).
pub const fn hard_min_done(answer: u32, clk: u8) -> bool {
    clk < 32 && answer & (1 << clk) != 0
}

/// `sizeof(WatermarksExternal_t)` (I:44-50): four rows of {WmSetting, Flags, Padding[2]}, Spare[16], MmHubPadding[8].
pub const WM_TABLE_BYTES: usize = 4 * 4 + 16 * 4 + 8 * 4;

/// `WATERMARKS_FLAGS_e` (I:32-37).
pub const WATERMARKS_CLOCK_RANGE: u8 = 0;
pub const WATERMARKS_DUMMY_PSTATE: u8 = 1;

/// The table `dcn401_notify_wm_ranges` (dcn401_clk_mgr.c:1366-1390) fills from `dcn401_build_wm_range_table`
/// (:183-215): zeroed, then row i = {i, wm_type} for each valid set: WM_A (0) a clock range, WM_1A (2,
/// inc/hw/clk_mgr.h:42) the dummy p-state (valid while `dummy_clock_change_latency_ns` is not 0x7FFFFFFF, and the
/// zeroed overrides make it 0); WM_B and WM_1B unused on DCN 4. No clock of it reaches the table.
pub fn wm_table() -> [u8; WM_TABLE_BYTES] {
    let mut t = [0u8; WM_TABLE_BYTES];
    for (set, kind) in [(0u8, WATERMARKS_CLOCK_RANGE), (2u8, WATERMARKS_DUMMY_PSTATE)] {
        let at = usize::from(set) * 4;
        t[at] = set;
        t[at + 1] = kind;
    }
    t
}

/// Whether Linux reads the argument register after an OK to this message: its caller passes `param_out`
/// (S:146-470: the versions, the clock tables, the hard minimums and their status, Active/IdleUclkFclk, the UMC
/// channels; not the addresses, the table, the deep-sleep clock, the display count or the p-state switch).
pub const fn wants_value(message: u16) -> bool {
    matches!(
        message,
        msg::GET_SMU_VERSION
            | msg::GET_DRIVER_IF_VERSION
            | msg::GET_MSG_HEADER_VERSION
            | msg::SET_HARD_MIN_BY_FREQ
            | msg::GET_DPM_FREQ_BY_INDEX
            | msg::GET_DC_MODE_MAX_DPM_FREQ
            | msg::RETURN_HARD_MIN_STATUS
            | msg::ACTIVE_UCLK_FCLK
            | msg::IDLE_UCLK_FCLK
            | msg::GET_NUM_UMC_CHANNELS
    )
}

/// The clock whose hard-minimum bit Linux waits for after this message (S:300, :356, :383), if it waits.
pub const fn waits_for(message: u16, arg: u32) -> Option<u8> {
    match message {
        msg::SET_HARD_MIN_BY_FREQ => Some(clock_of(arg) as u8),
        msg::ACTIVE_UCLK_FCLK | msg::IDLE_UCLK_FCLK => Some(ppclk::UCLK),
        _ => None,
    }
}
