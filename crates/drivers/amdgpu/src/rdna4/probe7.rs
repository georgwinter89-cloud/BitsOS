//! Round 7 (Georg 11.12.2026, a debug build): the idle CP reads at MC address 0 in VMID 0 after each job, from no
//! packet of ours. The gfx MQD's address fields BitsOS leaves at 0, as Linux does, each get an address of their
//! own at one of the GART's last pages, which stay unbound (`gart12::PROBE_PAGES`): a CP access through a field
//! faults at its page and so names the field, while address 0 stays empty.

use alloc::vec::Vec;

/// (name, MQD dword of the low half, of the high half) of each field, in the order of the probe pages.
pub const FIELDS: [(&str, usize, usize); 5] = [
    ("reserved_2_3", 2, 3),
    ("task_shader_control_buf_addr", 104, 105),
    ("task_shader_read_rptr", 106, 107),
    ("task_shader_ring_buffer_addr", 110, 111),
    ("dfwx_client_data_addr", 274, 275),
];

/// The gfx MQD `words` with each field at its probe address `at[i]`.
pub fn patch(words: &mut [u32], at: &[u64]) {
    for (&(_, lo, hi), &a) in FIELDS.iter().zip(at) {
        words[lo] = a as u32;
        words[hi] = (a >> 32) as u32;
    }
}

/// "name=0x..." for the journal, one per field.
pub fn named(at: &[u64]) -> Vec<alloc::string::String> {
    FIELDS.iter().zip(at).map(|(&(name, _, _), a)| alloc::format!("{name}={a:#x}")).collect()
}
