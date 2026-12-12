//! Wave 58 (DI): the DMUB's commands of DC's idle optimisation on DCN 4.0.1, as bytes, and the verdict that lets
//! nothing else into the inbox. Linux 7.3.1 sends exactly one command at a static desktop on this card,
//! `DMUB_CMD__CAB_FOR_SS` (`dcn401_apply_idle_power_optimizations`, dc/hwss/dcn401/dcn401_hwseq.c:1260-1334), and at
//! every commit one GPINT word, the stream mask (`dc_dmub_srv_notify_stream_mask`, dc/dc_dmub_srv.c:342). The bytes
//! are `dmub_cmd.h`'s: `struct dmub_cmd_header` (:2070-2079) and `struct dmub_rb_cmd_cab_for_ss` (:2188-2192) under
//! `#pragma pack(push, 1)` (:2065-8023), so the command is 6 bytes and its payload 2; a ring entry is
//! `DMUB_RB_CMD_SIZE` (64, :1818) with the rest zero (Linux's `memset`). The GPINT word is `union
//! dmub_gpint_data_register` (:1474-1481).
//!
//! The verdict (`verdict`) is the inbox's never list (as `refuse::smu_verdict` is the SMU's): CAB_FOR_SS with sub
//! type NO_IDLE_OPTIMIZATION, DCN_SS_FIT_IN_CAB (ways at most the cache's 16) or DCN_SS_NOT_FIT_IN_CAB, every other
//! byte of the entry as Linux builds it, is allowed; NO_DCN_REQ is never (a plane scans: Linux's own rule,
//! `dcn401_check_no_memory_request_for_cab` :1214), and so is every command of the features this card does not run
//! here (IPS's IDLE_OPT, FAMS and DRR, PSR, Replay, ABM, the VBIOS and AUX tables, the hardware lock); anything else
//! is not reviewed and refused as well.
//!
//! The CAB's size (`cab_ways`) is Linux's arithmetic: DML2's surface size in the MALL for one linear plane
//! (`CalculateSurfaceSizeInMall`, dml2_core_dcn4_calcs.c:4630-4680, viewport not stationary as
//! dml21_translation_helper.c:489 sets it; the macro tile of a linear surface is 256 bytes by one line,
//! `CalculateBytePerPixelAndBlockSizes` :660-760), the MALL's bytes from the channel count
//! (`dcn401_calc_num_avail_chans_for_mall`, dcn401_resource.c:1449-1470, times 4 MiB, :2080-2089 and :1786) and
//! `dcn32_calculate_mall_ways_from_bytes` (dcn32_resource.c:2198-2222).

/// `DMUB_RB_CMD_SIZE`: one entry of the inbox ring.
pub const RB_CMD_SIZE: usize = 64;
/// `DMUB_CMD__CAB_FOR_SS`.
pub const CAB_FOR_SS: u8 = 75;
/// `sizeof(struct dmub_rb_cmd_cab_for_ss) - sizeof(struct dmub_cmd_header)` under pack(1).
pub const CAB_PAYLOAD: u8 = 2;
/// `DMUB_GPINT__IDLE_OPT_NOTIFY_STREAM_MASK`.
pub const GPINT_STREAM_MASK: u16 = 8;
/// `dc->caps.cache_num_ways`, `cache_line_size`, `mall_size_per_mem_channel` (dcn401_resource.c:2080-2083).
pub const CACHE_NUM_WAYS: u32 = 16;
pub const CACHE_LINE: u32 = 64;
pub const MALL_MB_PER_CHANNEL: u32 = 4;
/// `GC_12_0_1_A0`, `GC_12_0_0_A0` (dal_asic_id.h:289-295): where the ASICREV ranges of the clamp start, compared with
/// `hw_internal_rev` (`devinfo::external_rev`); that the second equals the external revision's offset is chance.
const GC_12_0_1_A0: u32 = 0x40;
const GC_12_0_0_A0: u32 = 0x50;
/// `USE_MALL_SEL` 2 of `dcn32_update_mall_sel`: the HUBP fetches the static screen from the MALL; 0: it does not.
pub const MALL_SEL_STATIC_SCREEN: u32 = 2;
pub const MALL_SEL_NONE: u32 = 0;

/// `enum dmub_cmd_cab_type` (dmub_cmd.h:2166-2183).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cab {
    NoIdleOptimization = 0,
    NoDcnReq = 1,
    FitInCab = 2,
    NotFitInCab = 3,
}

/// `struct dmub_cmd_header`: type 0-7, sub_type 8-15, ret_status 16, multi_cmd_pending 17, is_reg_based 18, reserved0
/// 19-23, payload_bytes 24-29, reserved1 30-31.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: u8,
    pub sub_type: u8,
    pub ret_status: bool,
    pub multi_cmd_pending: bool,
    pub is_reg_based: bool,
    pub payload_bytes: u8,
}

impl Header {
    pub fn word(&self) -> u32 {
        u32::from(self.kind)
            | u32::from(self.sub_type) << 8
            | u32::from(self.ret_status) << 16
            | u32::from(self.multi_cmd_pending) << 17
            | u32::from(self.is_reg_based) << 18
            | (u32::from(self.payload_bytes) & 0x3f) << 24
    }

    /// The header of a word, and its reserved bits (0 in every command Linux builds).
    pub fn of(word: u32) -> (Header, u32) {
        let h = Header {
            kind: word as u8,
            sub_type: (word >> 8) as u8,
            ret_status: word >> 16 & 1 != 0,
            multi_cmd_pending: word >> 17 & 1 != 0,
            is_reg_based: word >> 18 & 1 != 0,
            payload_bytes: (word >> 24 & 0x3f) as u8,
        };
        (h, word & (0x1f << 19 | 0b11 << 30))
    }
}

/// The ring entry of `dcn401_apply_idle_power_optimizations`: the header, `cab_alloc_ways` (only FIT_IN_CAB sets
/// it), `debug_bits` 0, the rest of the entry 0.
pub fn cab(sub: Cab, ways: u8) -> [u8; RB_CMD_SIZE] {
    let h = Header { kind: CAB_FOR_SS, sub_type: sub as u8, ret_status: false, multi_cmd_pending: false, is_reg_based: false, payload_bytes: CAB_PAYLOAD };
    let mut e = [0u8; RB_CMD_SIZE];
    e[..4].copy_from_slice(&h.word().to_le_bytes());
    e[4] = if sub == Cab::FitInCab { ways } else { 0 };
    e
}

/// `union dmub_gpint_data_register` as `dmub_srv_send_gpint_command` sets it: status 1, the command, the parameter.
pub fn gpint(command: u16, param: u16) -> u32 {
    1 << 28 | u32::from(command & 0xfff) << 16 | u32::from(param)
}

/// What the DATAIN1 register reads once the DMUB took `word` (`dmub_dcn401_is_gpint_acked`, dmub_dcn401.c:345-355:
/// the same word with status 0).
pub fn gpint_acked(word: u32) -> u32 {
    word & !(0xf << 28)
}

/// The commands that may go into the inbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// CAB_FOR_SS NO_IDLE_OPTIMIZATION: `dc_allow_idle_optimizations(false)`.
    NoIdle,
    /// CAB_FOR_SS DCN_SS_FIT_IN_CAB with this many ways: `dc_allow_idle_optimizations(true)`.
    Fit(u8),
    /// CAB_FOR_SS DCN_SS_NOT_FIT_IN_CAB: the same when the surface needs more ways than the cache has.
    NotFit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed(Sent),
    Never(&'static str),
    NotReviewed,
}

/// `enum dmub_cmd_type` (dmub_cmd.h) of the commands this card's idle path never sends.
pub const QUERY_FEATURE_CAPS: u8 = 6;
pub const PSR: u8 = 64;
pub const MALL: u8 = 65;
pub const ABM: u8 = 66;
pub const HW_LOCK: u8 = 69;
pub const DP_AUX_ACCESS: u8 = 70;
pub const IDLE_OPT: u8 = 72;
pub const CLK_MGR: u8 = 73;
pub const FW_ASSISTED_MCLK_SWITCH: u8 = 76;
pub const REPLAY: u8 = 83;
pub const PSP: u8 = 88;
pub const IPS: u8 = 91;

/// The command types Linux has that this card's idle path never sends, with why.
const NEVER: [(u8, &str); 12] = [
    (QUERY_FEATURE_CAPS, "QUERY_FEATURE_CAPS: only FAMS reads its answer, and FAMS is not run"),
    (PSR, "PSR: an external monitor has no panel self refresh (DC PSR version unsupported)"),
    (MALL, "MALL: the cursor's MALL commands of DCN 3.x"),
    (ABM, "ABM: the backlight of an eDP panel"),
    (HW_LOCK, "HW_LOCK: the DMUB's hardware lock of FAMS2 (row flip-lock)"),
    (DP_AUX_ACCESS, "DP_AUX_ACCESS: the link is the firmware's"),
    (IDLE_OPT, "IDLE_OPT: IPS, which DCN 4.0.1 does not have (no caps.ips_support in dcn401_resource.c)"),
    (CLK_MGR, "CLK_MGR: the DMUB's clock manager commands"),
    (FW_ASSISTED_MCLK_SWITCH, "FW_ASSISTED_MCLK_SWITCH: FAMS and DRR need a VRR mode BitsOS does not set"),
    (REPLAY, "REPLAY: panel replay, an eDP feature"),
    (PSP, "PSP: the secure processor through the DMUB"),
    (IPS, "IPS: DCN 4.0.1 has no IPS"),
];

/// Whether the ring entry `e` is one Linux sends on this card's idle path, byte for byte.
pub fn verdict(e: &[u8; RB_CMD_SIZE]) -> Verdict {
    let (h, reserved) = Header::of(u32::from_le_bytes([e[0], e[1], e[2], e[3]]));
    if let Some((_, why)) = NEVER.iter().find(|(k, _)| *k == h.kind) {
        return Verdict::Never(why);
    }
    if h.kind != CAB_FOR_SS {
        return Verdict::NotReviewed;
    }
    if h.sub_type == Cab::NoDcnReq as u8 {
        return Verdict::Never("CAB_FOR_SS NO_DCN_REQ: a plane scans (dcn401_check_no_memory_request_for_cab)");
    }
    let plain = reserved == 0 && !h.ret_status && !h.multi_cmd_pending && !h.is_reg_based && h.payload_bytes == CAB_PAYLOAD;
    if !plain || e[5] != 0 || e[6..].iter().any(|b| *b != 0) {
        return Verdict::Never("CAB_FOR_SS with a header, debug bits or bytes past the payload that Linux does not set");
    }
    const NO_IDLE: u8 = Cab::NoIdleOptimization as u8;
    const FIT: u8 = Cab::FitInCab as u8;
    const NOT_FIT: u8 = Cab::NotFitInCab as u8;
    match (h.sub_type, e[4]) {
        (NO_IDLE, 0) => Verdict::Allowed(Sent::NoIdle),
        (FIT, 0) => Verdict::Never("CAB_FOR_SS FIT_IN_CAB with no ways: a plane that scans takes at least one"),
        (FIT, w) if fits(u32::from(w)) => Verdict::Allowed(Sent::Fit(w)),
        (FIT, _) => Verdict::Never("CAB_FOR_SS FIT_IN_CAB with more ways than the cache's 16"),
        (NOT_FIT, 0) => Verdict::Allowed(Sent::NotFit),
        _ => Verdict::Never("CAB_FOR_SS with a sub type or ways Linux does not send"),
    }
}

/// Whether `word` is the stream mask of the pipes `lit` (one bit per pipe with a stream, `get_stream_mask`,
/// dc/core/dc.c:2195-2206).
pub fn gpint_verdict(word: u32, lit: u16) -> Result<(), &'static str> {
    if word != gpint(GPINT_STREAM_MASK, lit) {
        return Err("a GPINT word that is not the stream mask of the lit pipes");
    }
    Ok(())
}

/// `dcn401_calc_num_avail_chans_for_mall`: the channels as a power of two, even, clamped by the ASIC's revision
/// (`hw_internal_rev`, Linux's `external_rev_id`: `devinfo::external_rev`).
pub fn mall_channels(num_chans: u32, hw_internal_rev: u32) -> u32 {
    let (mut n, mut avail) = (num_chans, 1u32);
    while n > 1 {
        avail <<= 1;
        n >>= 1;
    }
    avail &= !1;
    if (GC_12_0_0_A0..0xff).contains(&hw_internal_rev) {
        avail.min(16)
    } else if (GC_12_0_1_A0..GC_12_0_0_A0).contains(&hw_internal_rev) {
        avail.min(8)
    } else {
        avail
    }
}

/// `dc->caps.max_cab_allocation_bytes`.
pub fn max_cab_bytes(num_chans: u32, hw_internal_rev: u32) -> u32 {
    mall_channels(num_chans, hw_internal_rev) * MALL_MB_PER_CHANNEL * 1024 * 1024
}

/// DML2's `SurfaceSizeInMALL` of one linear plane of `width` x `height` at `bytes_per_pixel`, its viewport the whole
/// surface (not stationary): the width up to the macro tile's `256 / Bpp` pixels, the height to its one line.
pub fn linear_mall_bytes(width: u32, height: u32, bytes_per_pixel: u32) -> Option<u32> {
    let tile_w = 256 / bytes_per_pixel.max(1);
    width.checked_next_multiple_of(tile_w)?.checked_mul(height)?.checked_mul(bytes_per_pixel)
}

/// `dcn32_calculate_mall_ways_from_bytes`; `u32::MAX` without a MALL, as Linux's 0xffffffff.
pub fn mall_ways(bytes: u32, max_cab: u32) -> u32 {
    if bytes == 0 {
        return 0;
    }
    if max_cab == 0 {
        return u32::MAX;
    }
    let lines = bytes / CACHE_LINE + 2;
    let per_way = max_cab / CACHE_LINE / CACHE_NUM_WAYS;
    lines.div_ceil(per_way.max(1))
}

/// `ways <= dc->caps.cache_num_ways`: the picture fits in the CAB (Linux's one test, for the command and the HUBPs).
pub fn fits(ways: u32) -> bool {
    ways <= CACHE_NUM_WAYS
}

/// The allow command for `ways` (`dcn401_apply_idle_power_optimizations`' enable branch with a plane that scans, no
/// stereo and no TMZ, which `dcnscan::plan` holds).
pub fn allow_for(ways: u32) -> [u8; RB_CMD_SIZE] {
    match u8::try_from(ways) {
        Ok(w) if fits(ways) => cab(Cab::FitInCab, w),
        _ => cab(Cab::NotFitInCab, 0),
    }
}

/// `dcn32_update_mall_sel`'s USE_MALL_SEL for a picture of `ways`.
pub fn mall_sel(ways: u32) -> u32 {
    if fits(ways) { MALL_SEL_STATIC_SCREEN } else { MALL_SEL_NONE }
}
