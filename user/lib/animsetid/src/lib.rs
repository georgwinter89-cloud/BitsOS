//! The animation sets' names that every side must agree on (plan/spec/animation-sets.md §7.2): the setting, its
//! default, the sets' folder and the rules of a set's id and names. One place for the three sides: bitscomp, which
//! reads the set folder and sends settingsd the usable sets; settingsd, which keeps the setting and checks that list;
//! and the kernel's boot screen (crates/console), which reads the chosen set's still picture before either runs. If
//! they differed, settingsd would refuse bitscomp's whole list, or the kernel would show another set than bitscomp.
//! `no_std`: the kernel links it.

#![no_std]

/// The setting that names the chosen set.
pub const KEY: &str = "desktop.animset";
/// The set chosen while the setting names none (A-1: "Licht und Glas").
pub const DEFAULT: &str = "licht";
/// Where the image puts the sets (user/packaging/manifest.txt: the initramfs, beside the kernel, so the kernel's boot
/// screen and bitscomp read the same folder before any disk is mounted).
pub const DIR: &str = "/bitsos/share/animsets";

/// The longest German or English name of a set, in characters.
pub const NAME_MOST: usize = 64;
/// The longest reason of a refused set that the list carries, in characters.
pub const REASON_MOST: usize = 300;

/// A set's id (its folder's name) and a variant's name: `[a-z0-9-]{1,32}`.
pub fn id_ok(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A set's name, trimmed: 1 to `NAME_MOST` characters, no control characters.
pub fn name_ok(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && t.chars().count() <= NAME_MOST && !t.chars().any(char::is_control)
}
