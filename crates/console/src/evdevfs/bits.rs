//! The capability bitmaps of EVIOCGBIT as `bits_to_user` copies them.

use super::EV_REP;
use crate::evdev::{Caps, EV_ABS, EV_KEY, EV_LED, EV_MSC, EV_REL, EV_SYN};
use alloc::vec;
use alloc::vec::Vec;

/// `bits_to_user`'s length for `maxbit`: BITS_TO_LONGS(maxbit) longs.
pub fn bits_len(maxbit: u32) -> usize {
    (maxbit as usize).div_ceil(64) * 8
}

/// A Linux bitmap of `maxbit` bits with `set` on, as the bytes `bits_to_user` copies (at most `size`).
pub fn bitmap(set: impl IntoIterator<Item = u32>, maxbit: u32, size: usize) -> Vec<u8> {
    let mut b = vec![0u8; bits_len(maxbit)];
    for n in set {
        // Codes up to the bitmap's end (Linux sizes the bitmaps *_CNT bits; the copy is BITS_TO_LONGS(*_MAX)).
        if let Some(x) = b.get_mut(n as usize / 8) {
            *x |= 1 << (n % 8);
        }
    }
    b.truncate(size);
    b
}

/// `evbit` as the input core sets it: EV_SYN always, then the kinds the device has.
pub fn evbits(caps: &Caps) -> Vec<u32> {
    let mut v = vec![EV_SYN as u32];
    if !caps.keys.is_empty() {
        v.push(EV_KEY as u32);
    }
    if !caps.rel.is_empty() {
        v.push(EV_REL as u32);
    }
    if !caps.abs.is_empty() {
        v.push(EV_ABS as u32);
    }
    if !caps.msc.is_empty() {
        v.push(EV_MSC as u32);
    }
    if !caps.leds.is_empty() {
        v.push(EV_LED as u32);
    }
    if caps.repeat {
        v.push(EV_REP as u32);
    }
    v
}
