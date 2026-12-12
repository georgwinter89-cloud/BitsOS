//! A FAT volume's label and id as blkid reports them (util-linux libblkid/src/superblocks/vfat.c), and the name of
//! the folder a stick is mounted at below /media (udisks names it after the label). Linux 7.3.1 itself shows
//! neither label nor serial anywhere but the device's bytes; BitsOS makes no block device nodes, so the kernel
//! publishes them (`block::mounted`, read at `/sys/class/block/<dev>/{label,id}`; spec/linux7-differences.md).
//!
//! One difference from blkid, BitsOS's rule: label bytes above ASCII are read as code page 437, where blkid hands
//! on the raw bytes (and udev/udisks escape what is not UTF-8). The label is an 8.3 entry, and Linux's own vfat
//! reads those through its default code page 437 (CONFIG_FAT_DEFAULT_CODEPAGE), as DOS and Windows show them; so
//! the label, the /media folder and the file names on the stick read alike (linux7-differences row 74).

use crate::vol::Volume;
use alloc::format;
use alloc::string::String;

/// The label mkfs.fat writes when it is given none; blkid reports it as no label.
const NO_NAME: &[u8; 11] = b"NO NAME    ";
/// The folder name of a stick without a usable label, and of one whose label is taken (a plain name, numbered).
pub const PLAIN: &str = "USB-Stick";

/// blkid's label: the root directory's label entry, else the boot sector's; "NO NAME" in the first counts as
/// none and falls to the second. Trailing blanks (and NULs some formatters pad with) go; bytes above ASCII are
/// code page 437 (the module text says why). An empty result is no label.
pub fn label(volume: &[u8; 11], boot: &[u8; 11]) -> Option<String> {
    let raw = if volume != NO_NAME { volume } else if boot != NO_NAME { boot } else { return None };
    let end = raw.iter().rposition(|&b| b != b' ' && b != 0).map_or(0, |p| p + 1);
    (end > 0).then(|| raw[..end].iter().map(|&b| crate::name::oem_char(b)).collect())
}

/// blkid's UUID of a FAT volume: its serial as `%04X-%04X`; a serial of 0 is none (blkid reports no UUID then).
pub fn id(serial: u32) -> Option<String> {
    (serial != 0).then(|| format!("{:04X}-{:04X}", serial >> 16, serial & 0xffff))
}

/// The folder name below /media for a volume labelled `label`: the label made safe as one path component (no `/`,
/// no control character, not starting with a dot, so never `.` or `..`); without a label, or when the name is
/// `taken`, the plain name `USB-Stick`, then `USB-Stick 2`, `USB-Stick 3` ... (the first that is not taken).
pub fn mount_name(label: Option<&str>, taken: impl Fn(&str) -> bool) -> String {
    let safe: Option<String> = label.map(|l| l.chars().enumerate().map(|(i, c)| if c == '/' || c.is_control() || (i == 0 && c == '.') { '_' } else { c }).collect());
    if let Some(n) = safe.filter(|n| !n.trim().is_empty() && !taken(n)) {
        return n;
    }
    let mut i = 1u32;
    loop {
        let n = if i == 1 { String::from(PLAIN) } else { format!("{PLAIN} {i}") };
        if !taken(&n) {
            return n;
        }
        i += 1;
    }
}

impl block::mounted::Facts for Volume {
    fn label(&self) -> Option<String> {
        label(&self.label, &self.geo.label)
    }
    fn id(&self) -> Option<String> {
        id(self.geo.serial)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(s: &[u8]) -> [u8; 11] {
        let mut b = [b' '; 11];
        b[..s.len()].copy_from_slice(s);
        b
    }

    /// A FAT label is read as blkid picks it (padding trimmed, NO NAME as none), its bytes above ASCII as code page 437.
    #[test]
    fn the_label_follows_blkid_and_reads_high_bytes_as_code_page_437() {
        assert_eq!(label(&l(b"MEIN STICK"), &l(b"NO NAME")).as_deref(), Some("MEIN STICK"), "trailing pad trimmed, inner blank kept");
        assert_eq!(label(&l(b"NO NAME"), &l(b"NO NAME")), None, "mkfs.fat's default is no label");
        assert_eq!(label(&l(b"NO NAME"), &l(b"BOOTLABEL")).as_deref(), Some("BOOTLABEL"), "NO NAME in the root falls to the boot sector");
        assert_eq!(label(&l(b"ROOTLABEL"), &l(b"BOOTLABEL")).as_deref(), Some("ROOTLABEL"), "the root's entry wins");
        assert_eq!(label(&l(b""), &l(b"X")), None, "an all-blank label is none");
        let mut nul = l(b"ZERO");
        nul[4..].fill(0);
        assert_eq!(label(&nul, &l(b"NO NAME")).as_deref(), Some("ZERO"), "NUL padding goes too");
        assert_eq!(label(&l(b"Kleiner"), &l(b"NO NAME")).as_deref(), Some("Kleiner"), "lower case as written");
        assert_eq!(label(&l(&[b'F', 0x81, b'R']), &l(b"NO NAME")).as_deref(), Some("FüR"), "code page 437 (BitsOS's rule, not blkid's raw bytes)");
    }

    /// A FAT serial is printed as blkid prints it (1A2B-3C4D).
    #[test]
    fn the_id_is_the_serial_as_blkid_prints_it() {
        assert_eq!(id(0x1a2b_3c4d).as_deref(), Some("1A2B-3C4D"));
        assert_eq!(id(0), None, "blkid reports no UUID for a zero serial");
        assert_eq!(id(0xffff_0001).as_deref(), Some("FFFF-0001"));
    }

    /// A label becomes one safe path component below /media (no slash, no dot names), else "USB-Stick".
    #[test]
    fn the_folder_name_is_one_safe_component() {
        let none = |_: &str| false;
        assert_eq!(mount_name(Some("MEIN STICK"), none), "MEIN STICK");
        assert_eq!(mount_name(Some("A/B"), none), "A_B");
        assert_eq!(mount_name(Some(".."), none), "_.");
        assert_eq!(mount_name(Some(".x"), none), "_x");
        assert_eq!(mount_name(Some("a\u{7}b"), none), "a_b");
        assert_eq!(mount_name(Some("FüR"), none), "FüR");
        assert_eq!(mount_name(None, none), "USB-Stick");
        assert_eq!(mount_name(Some("   "), none), "USB-Stick", "a blank name is no name");
    }

    /// A taken folder name below /media gets the next plain number ("USB-Stick 2").
    #[test]
    fn a_taken_name_gets_the_plain_numbered_one() {
        let taken = |names: &'static [&'static str]| move |n: &str| names.contains(&n);
        assert_eq!(mount_name(Some("DATEN"), taken(&["DATEN"])), "USB-Stick");
        assert_eq!(mount_name(Some("DATEN"), taken(&["DATEN", "USB-Stick"])), "USB-Stick 2");
        assert_eq!(mount_name(None, taken(&["USB-Stick", "USB-Stick 2"])), "USB-Stick 3");
    }
}
