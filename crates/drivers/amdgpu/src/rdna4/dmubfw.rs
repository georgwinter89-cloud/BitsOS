//! Wave 46 (DU): the DMUB's firmware file as Linux reads it for the DMUB's start, and the twelve windows Linux lays
//! out in the DMUB's memory from it (`dm_dmub_sw_init`, amdgpu_dm_dmub.c:486-697; `dmub_srv_calc_region_info`,
//! dmub_srv.c:681-736). Pure: no card, no memory. Only the documented layout is read: the common header and
//! `dmcub_firmware_header_v1_0` (amdgpu_ucode.h:30-41, :425-429) and the meta block (`dmub_fw_meta_info`,
//! dmub_cmd.h:1023-1044). The instruction part itself is the secure processor's (stage `fwrest`, LOAD_IP_FW 51).

use crate::gpucore::ucode::{self, Why, le32};
use core::ops::Range;

/// `PSP_HEADER_BYTES_256` and `PSP_FOOTER_BYTES_256` (dmub_srv.h:76-77).
pub const PSP_HEADER: u32 = 0x100;
pub const PSP_FOOTER: u32 = 0x100;
/// `DMUB_FW_META_MAGIC`, `DMUB_FW_META_OFFSET` (dmub_cmd.h:994-997); `union dmub_fw_meta` is 64 bytes.
pub const META_MAGIC: u32 = 0x444D_5542;
pub const META_OFFSET: u32 = 0x24;
const META_BYTES: u32 = 64;

/// Linux's sizes without a meta (dmub_srv.c:684-686, :66, dmub_srv.h:74) and its fixed ones (dmub_srv.c:57-75,
/// dmub_cmd.h:1392, :1818-1828). The three `sizeof`s were compiled from Linux 7.3.1's headers: `struct
/// dmub_fams2_config_v2` 3148, the shared state 6 x 256, `struct dmub_cursor_offload_v1` 14232.
pub const FW_STATE_DEFAULT: u32 = 64 << 10;
pub const TRACE_DEFAULT: u32 = 64 << 10;
pub const SHARED_STATE_MIN: u32 = 6 * 256;
pub const STACK: u32 = (128 << 10) + (512 << 10);
pub const RB_SIZE: u32 = 64 * 128;
pub const MAILBOX: u32 = 2 * RB_SIZE;
pub const SCRATCH_MEM: u32 = 1024;
pub const IB_MEM: u32 = 3148;
pub const LSDMA: u32 = 64 << 10;
pub const CURSOR_OFFLOAD: u32 = 14232;

/// The windows by Linux's number (`enum dmub_window_id`, dmub_srv.h:100-115).
pub const INST_CONST: usize = 0;
pub const W_STACK: usize = 1;
pub const BSS: usize = 2;
pub const VBIOS: usize = 3;
pub const W_MAILBOX: usize = 4;
pub const TRACE: usize = 5;
pub const FW_STATE: usize = 6;
pub const SHARED_STATE: usize = 9;
pub const WINDOWS: usize = 12;

/// Each window lies under its own 16 MiB of the DMUB's address space (`DMUB_CW3_BASE` 0x63000000 to
/// `DMUB_CW6_BASE` 0x66000000): a bound against a hostile file, which Linux does not check.
pub const WINDOW_MAX: u32 = 1 << 24;

/// What the DMUB's start takes from the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fw {
    pub version: u32,
    pub inst_const_bytes: u32,
    /// The BSS part's bytes in the file (none in this card's file).
    pub bss: Range<usize>,
    /// `fw_meta_info_params.inst_const_size` after Linux's search: the PSP's header and one footer (two when the
    /// meta was found only on the second try) taken off. Window 0 and `dm.fw_inst_size` are this size.
    pub inst_size: u32,
    pub meta: Option<Meta>,
}

/// `struct dmub_fw_meta_info` (dmub_cmd.h:1023-1034).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    /// Byte offset of the block in the file.
    pub at: usize,
    pub fw_region_size: u32,
    pub trace_buffer_size: u32,
    pub fw_version: u32,
    pub dal_fw: u8,
    pub shared_state_size: u32,
}

/// Why the file is not taken, before anything of the card is touched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bad {
    Header(Why),
    /// Fewer bytes than the PSP's header and footer, which Linux takes off without a check.
    InstConst(u32),
}

/// The common header (Linux's size check), version 1.0 of `dmcub_firmware_header_v1_0`, its two fields inside the
/// header the file declares, both parts inside the file.
pub fn parse(b: &[u8]) -> Result<Fw, Bad> {
    let h = ucode::header(b).map_err(Bad::Header)?;
    if (h.header_major, h.header_minor) != (1, 0) {
        return Err(Bad::Header(Why::Version { kind: ucode::Kind::Dmcub, major: h.header_major, minor: h.header_minor }));
    }
    if h.header_size_bytes < 40 {
        return Err(Bad::Header(Why::HeaderSize { header: h.header_size_bytes, need: 40 }));
    }
    let field = |at| ucode::le32_in(b, at).map_err(Bad::Header);
    let (inst, bss) = (field(32)?, field(36)?);
    let array = u64::from(h.ucode_array_offset_bytes);
    ucode::part(b.len(), array, u64::from(inst), "dmcub inst const").map_err(Bad::Header)?;
    let bss = ucode::part(b.len(), array + u64::from(inst), u64::from(bss), "dmcub bss data").map_err(Bad::Header)?;
    if inst < PSP_HEADER + PSP_FOOTER {
        return Err(Bad::InstConst(inst));
    }
    let blob = array as usize + PSP_HEADER as usize;
    let (meta, inst_size) = meta(b, blob, inst - PSP_HEADER, &bss);
    Ok(Fw { version: h.ucode_version, inst_const_bytes: inst, bss, inst_size, meta })
}

/// `dmub_get_fw_meta_info_from_blob` (dmub_srv.c:122-140).
fn from_blob(b: &[u8], blob: usize, size: u32, offset: u32) -> Option<Meta> {
    if size < META_BYTES + offset {
        return None;
    }
    let at = blob + (size - offset - META_BYTES) as usize;
    let w = |o| le32(b, at + o);
    if w(0)? != META_MAGIC {
        return None;
    }
    Some(Meta { at, fw_region_size: w(4)?, trace_buffer_size: w(8)?, fw_version: w(12)?, dal_fw: *b.get(at + 16)?, shared_state_size: w(20)? })
}

/// `dmub_get_fw_meta_info` (dmub_srv.c:142-165): the legacy place at the end of the BSS part, or the combined one
/// searched 16 times from the instruction part's end.
fn find(b: &[u8], blob: usize, size: u32, bss: &Range<usize>) -> Option<Meta> {
    if !bss.is_empty() {
        return from_blob(b, bss.start, bss.len() as u32, META_OFFSET);
    }
    (0..16).find_map(|i| from_blob(b, blob, size, i))
}

/// `dmub_srv_get_fw_meta_info_from_raw_fw` (dmub_srv.c:204-246, no custom footer): one footer off, then a second;
/// without a meta the size is one footer less and Linux goes on with its defaults.
fn meta(b: &[u8], blob: usize, size: u32, bss: &Range<usize>) -> (Option<Meta>, u32) {
    let once = size - PSP_FOOTER;
    if let Some(m) = find(b, blob, once, bss) {
        return (Some(m), once);
    }
    match once.checked_sub(PSP_FOOTER).and_then(|twice| Some((find(b, blob, twice, bss)?, twice))) {
        Some((m, twice)) => (Some(m), twice),
        None => (None, once),
    }
}

/// The windows in the DMUB's memory, as offsets from its start (`dmub_srv_calc_regions_for_memory_type`,
/// dmub_srv.c:660-678: every window in the framebuffer, `amdgpu_dm_dmub.c:499-512`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub base: [u32; WINDOWS],
    pub top: [u32; WINDOWS],
    /// The memory's size: the last top on a page.
    pub fb_size: u32,
}

impl Layout {
    pub fn size(&self, w: usize) -> u32 {
        self.top[w] - self.base[w]
    }
}

/// Why the windows cannot be laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutBad {
    /// A window above `WINDOW_MAX`: (window, bytes).
    Window(usize, u32),
    /// The trace buffer smaller than its 16-byte head and one entry: the outbox's size would wrap.
    Trace(u32),
}

fn align(v: u64, a: u64) -> u64 {
    v.next_multiple_of(a)
}

/// The window sizes (`dmub_srv_calc_region_info`, dmub_srv.c:707-718) for this file and a VBIOS of `vbios` bytes.
pub fn sizes(fw: &Fw, vbios: u32) -> [u32; WINDOWS] {
    let (fw_state, trace, shared) = fw.meta.map_or((FW_STATE_DEFAULT, TRACE_DEFAULT, SHARED_STATE_MIN), |m| (m.fw_region_size, m.trace_buffer_size, m.shared_state_size));
    let a64 = |v: u32| v.next_multiple_of(64);
    [fw.inst_size, STACK, fw.bss.len() as u32, vbios, MAILBOX, trace, fw_state, a64(SCRATCH_MEM), a64(IB_MEM), SHARED_STATE_MIN.max(shared), LSDMA, a64(CURSOR_OFFLOAD)]
}

pub fn layout(sizes: [u32; WINDOWS]) -> Result<Layout, LayoutBad> {
    if let Some((w, s)) = sizes.iter().enumerate().find(|(_, s)| **s >= WINDOW_MAX) {
        return Err(LayoutBad::Window(w, *s));
    }
    if sizes[TRACE] < 64 {
        return Err(LayoutBad::Trace(sizes[TRACE]));
    }
    let (mut base, mut top, mut at) = ([0u32; WINDOWS], [0u32; WINDOWS], 0u64);
    for (i, s) in sizes.iter().enumerate() {
        let b = align(at, 256);
        at = b + align(u64::from(*s), 64);
        (base[i], top[i]) = (b as u32, at as u32);
    }
    Ok(Layout { base, top, fb_size: align(at, 4096) as u32 })
}
