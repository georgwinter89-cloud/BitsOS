//! Drive letters and the ids that keep a stick's or a disk's letter.

use std::fmt;

/// The first letter a stick or a further disk gets (A and B are Windows' floppy letters, C and D are fixed).
const FIRST_VOLUME: u8 = b'E';
/// The last one: Z is never a drive, because Wine's own `z:` is the whole Linux root and a program that knows
/// Wine takes Z: for it.
const LAST_VOLUME: u8 = b'Y';
/// How many letters sticks and further disks can hold: E..Y.
pub(crate) const VOLUME_LETTERS: usize = (LAST_VOLUME - FIRST_VOLUME + 1) as usize;

/// A drive letter, upper case A..Z; the type makes any other letter (and so any other dosdevices name) impossible.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Letter(u8);

impl Letter {
    pub const C: Letter = Letter(b'C');
    pub const D: Letter = Letter(b'D');

    /// `c` in either case; None for anything but a-z and A-Z.
    pub fn new(c: char) -> Option<Letter> {
        c.is_ascii_alphabetic().then(|| Letter(c.to_ascii_uppercase() as u8))
    }

    pub fn as_char(self) -> char {
        self.0 as char
    }

    /// Wine's name of the drive in `dosdevices` ("d:").
    pub fn dos_name(self) -> String {
        format!("{}:", self.0.to_ascii_lowercase() as char)
    }

    /// The letters sticks and further disks get, in the order they are given: E..Y.
    pub fn for_volumes() -> impl Iterator<Item = Letter> {
        (FIRST_VOLUME..=LAST_VOLUME).map(Letter)
    }

    pub fn is_for_volumes(self) -> bool {
        (FIRST_VOLUME..=LAST_VOLUME).contains(&self.0)
    }
}

impl fmt::Display for Letter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:", self.as_char())
    }
}

/// What keeps a volume's letter across boots (device names like msd0 change, these do not). The kind is part of the
/// id, so a FAT serial can never equal a uuid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DriveId {
    /// The FAT volume serial (linux-7.3.1/fs/fat/inode.c `fat32_vol_id` :61, `fat16_vol_id` :55).
    FatSerial(u32),
    /// A GPT partition's unique GUID, the 16 bytes in the order of its text (block/partitions/efi.c :744).
    PartUuid([u8; 16]),
    /// A file system's uuid (ext4's `s_uuid`, fs/ext4/super.c :7022).
    FsUuid([u8; 16]),
}

impl DriveId {
    /// The kind's word in the letters file.
    pub fn kind(&self) -> &'static str {
        match self {
            DriveId::FatSerial(_) => "fat",
            DriveId::PartUuid(_) => "partuuid",
            DriveId::FsUuid(_) => "fsuuid",
        }
    }

    /// The value's one text form, as blkid prints it: `1A2B-3C4D` for a FAT serial, lower-case 8-4-4-4-12 hex for
    /// a uuid.
    pub fn value(&self) -> String {
        match self {
            DriveId::FatSerial(s) => format!("{:04X}-{:04X}", s >> 16, s & 0xffff),
            DriveId::PartUuid(b) | DriveId::FsUuid(b) => {
                let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
                format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
            }
        }
    }

    /// The id from its kind and value, only in the one text form `value` writes (so two spellings of one id
    /// cannot become two drives).
    pub fn parse(kind: &str, value: &str) -> Option<DriveId> {
        match kind {
            "fat" => fat_serial(value).map(DriveId::FatSerial),
            "partuuid" => uuid(value).map(DriveId::PartUuid),
            "fsuuid" => uuid(value).map(DriveId::FsUuid),
            _ => None,
        }
    }
}

impl fmt::Display for DriveId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.kind(), self.value())
    }
}

fn fat_serial(v: &str) -> Option<u32> {
    let b = v.as_bytes();
    let upper_hex = |c: &u8| c.is_ascii_digit() || (b'A'..=b'F').contains(c);
    if b.len() != 9 || b[4] != b'-' || !b[..4].iter().chain(&b[5..]).all(upper_hex) {
        return None;
    }
    u32::from_str_radix(&format!("{}{}", &v[..4], &v[5..]), 16).ok()
}

fn uuid(v: &str) -> Option<[u8; 16]> {
    let b = v.as_bytes();
    if b.len() != 36 || [8, 13, 18, 23].iter().any(|&i| b[i] != b'-') {
        return None;
    }
    let hex: Vec<u8> = b.iter().copied().filter(|&c| c != b'-').collect();
    let lower_hex = |c: &u8| c.is_ascii_digit() || (b'a'..=b'f').contains(c);
    if hex.len() != 32 || !hex.iter().all(lower_hex) {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, pair) in hex.chunks(2).enumerate() {
        out[i] = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}
