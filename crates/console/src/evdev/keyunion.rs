//! The held-key union over every input device (V1: a key counts as released only when every keyboard released it).

use super::{EV_KEY, InputEvent};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Which devices hold which keys. A key is held while any device holds it; a device's release ends the union
/// only when no other device still holds the key (V1: "a key counts as released only when every keyboard
/// released it"). A holder is (device number, injected): MCP injection never shares a holder with a real
/// device, whatever number it uses.
#[derive(Clone, Debug, Default)]
pub struct KeyUnion {
    by_key: BTreeMap<u16, Vec<(u32, bool)>>,
}

impl KeyUnion {
    pub const fn new() -> Self {
        KeyUnion { by_key: BTreeMap::new() }
    }
    /// Takes one event; `Some(true)` when the union of its key went from released to held, `Some(false)` when
    /// it went back, `None` otherwise (other kinds, repeats, a key another device holds too).
    pub fn apply(&mut self, ev: &InputEvent) -> Option<bool> {
        if ev.kind != EV_KEY || ev.value == 2 {
            return None;
        }
        if ev.value == 0 {
            let holders = self.by_key.get_mut(&ev.code)?;
            let before = holders.len();
            holders.retain(|&h| h != (ev.device, ev.injected));
            if holders.len() == before || !holders.is_empty() {
                return None;
            }
            self.by_key.remove(&ev.code);
            return Some(false);
        }
        let holders = self.by_key.entry(ev.code).or_default();
        if holders.contains(&(ev.device, ev.injected)) {
            return None;
        }
        holders.push((ev.device, ev.injected));
        (holders.len() == 1).then_some(true)
    }
    pub fn held(&self, code: u16) -> bool {
        self.by_key.contains_key(&code)
    }
    pub fn held_physical(&self, code: u16) -> bool {
        self.by_key.get(&code).is_some_and(|h| h.iter().any(|(_, injected)| !injected))
    }
    pub fn keys(&self) -> Vec<u16> {
        self.by_key.keys().copied().collect()
    }
    /// The keys `device` holds, each with the holder's injected flag.
    pub fn holders_of(&self, device: u32) -> Vec<(u16, bool)> {
        let mut v = Vec::new();
        for (&k, h) in &self.by_key {
            for &(d, inj) in h {
                if d == device {
                    v.push((k, inj));
                }
            }
        }
        v
    }
}
