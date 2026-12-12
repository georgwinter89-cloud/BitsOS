//! CONFIG values of the watchdog (pure; host-tested). The watchdog runs wherever the chip is found (QEMU has none;
//! a ktest runs the whole path on a fake register block there).
//!
//! - `watchdog_timeout=<s>`: the chip's count, default 30 s (V1 used 60 s, `V1:hw/watchdog.asm:17`; the brief of
//!   RB-3 asks for 30: with the 10 s liveness window a hang resets after about 40 s and the NMI report of a
//!   stalled CPU still has 30 s to reach the mirror). 5..=65535.
//! - `watchdog_alive=<s>`: the liveness window, default 10 s. 2..=600, and at most timeout - 3 s.
//! - `watchdog_grace=<s>`: the count set before a reboot (`V1:hw/watchdog.asm:18`, WDT_GRACE), default 240 s.
//!
//! R-6 (Georg 05.12.): a Reload no longer stops it; it runs through the jump and the next kernel serves it from its
//! Subsys level with its own `watchdog_timeout` (`system::reload`).

pub const DEFAULT_TIMEOUT_S: u32 = 30;
pub const DEFAULT_ALIVE_S: u32 = 10;
pub const DEFAULT_GRACE_S: u32 = 240;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub timeout_s: u32,
    pub alive_s: u32,
    pub grace_s: u32,
}

impl Config {
    /// The longest count this configuration loads: what a crumb writes when there is no crumb range
    /// (`crumb::count`).
    pub fn longest_s(&self) -> u32 {
        self.timeout_s.max(self.grace_s)
    }
}

fn num(v: Option<&str>, lo: u32, hi: u32, default: u32, key: &'static str, problem: &mut Option<&'static str>) -> u32 {
    match v.map(str::trim) {
        None | Some("") => default,
        Some(s) => match s.trim_end_matches('s').parse::<u32>() {
            Ok(n) if (lo..=hi).contains(&n) => n,
            _ => {
                problem.get_or_insert(key);
                default
            }
        },
    }
}

/// Values as CONFIG gives them (None = key missing). Returns the config and the first key that was bad (its
/// default is used).
pub fn parse(timeout: Option<&str>, alive: Option<&str>, grace: Option<&str>) -> (Config, Option<&'static str>) {
    let mut problem = None;
    let timeout_s = num(timeout, 5, crate::regs::MAX_SECONDS, DEFAULT_TIMEOUT_S, "watchdog_timeout", &mut problem);
    let mut alive_s = num(alive, 2, 600, DEFAULT_ALIVE_S, "watchdog_alive", &mut problem);
    if alive_s + 3 > timeout_s {
        problem.get_or_insert("watchdog_alive");
        alive_s = (timeout_s - 3).max(2);
    }
    let grace_s = num(grace, 30, crate::regs::MAX_SECONDS, DEFAULT_GRACE_S, "watchdog_grace", &mut problem);
    (Config { timeout_s, alive_s, grace_s }, problem)
}
