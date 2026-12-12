//! AS-4: the chosen animation set's still start picture for the boot screen (plan/spec/animation-sets.md §5, Georg's
//! A-3: every set brings its own start screen). The choice is CONFIG.TXT's `animset=` (the one file the kernel can
//! read when its boot screen starts, before any disk is mounted); none is the setting's default.
//! Open (spec 7.12): nothing writes `animset=` yet. Until Georg decides how the setting `desktop.animset` reaches
//! CONFIG.TXT, the kernel shows `DEFAULT` and bitscomp moves the start into the stored set when settingsd answers
//! (`boot::restyle`). The picture is `boot.png` of that set's folder in the initramfs, read
//! from the module's raw archive before `vfs::init` (so it is up as early as the screen) and checked by the rule the
//! build wrote it with (`bitspng::still`). A picture that is missing or wrong is never replaced by another set's:
//! the boot screen says why in one line over a plain ground and goes on with the step list.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The CONFIG key.
pub const KEY: &str = "animset";
/// The set without a choice, and the sets' folder: bitscomp's and settingsd's (`animsetid`).
pub use animsetid::{DEFAULT, DIR};

/// Why the boot screen has no still picture of the chosen set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missing {
    /// CONFIG's value is no set name.
    BadName(String),
    /// The kernel was started without an initramfs (QEMU's `-kernel` without one, a broken loader).
    NoInitramfs,
    /// The initramfs has no picture of the set: no such set, or one built without its picture.
    NotInImage,
    /// The initramfs cannot be read up to the picture.
    BadArchive,
    /// The picture is there but not a still picture of the set (`bitspng::still::check`, the decoder).
    Broken(&'static str),
    NoMemory,
}

impl Missing {
    /// The journal's word.
    pub fn word(&self) -> &'static str {
        match self {
            Missing::BadName(_) => "bad_name",
            Missing::NoInitramfs => "no_initramfs",
            Missing::NotInImage => "not_in_image",
            Missing::BadArchive => "bad_archive",
            Missing::Broken(_) => "broken",
            Missing::NoMemory => "no_memory",
        }
    }

    /// The journal's detail (the decoder's reason, the bad value).
    pub fn detail(&self) -> &str {
        match self {
            Missing::BadName(v) => v,
            Missing::Broken(why) => why,
            _ => "",
        }
    }

    /// The one plain line on the screen.
    pub fn line(&self, set: &str) -> String {
        match self {
            Missing::BadName(v) => format!("Startbild fehlt: „{v}“ in CONFIG.TXT (animset) ist kein Set-Name."),
            Missing::NoInitramfs | Missing::BadArchive => format!("Startbild von „{set}“ fehlt: das Startabbild ist nicht lesbar."),
            Missing::NotInImage => format!("Startbild von „{set}“ fehlt: nicht im Startabbild."),
            Missing::Broken(_) => format!("Startbild von „{set}“ ist beschädigt."),
            Missing::NoMemory => format!("Startbild von „{set}“ fehlt: kein Speicher dafür."),
        }
    }
}

/// The chosen set from CONFIG (`get`): its value, or `DEFAULT` without one. Err: the value is no set name.
pub fn chosen(get: &dyn Fn(&str) -> Option<String>) -> Result<String, Missing> {
    match get(KEY).map(|v| String::from(v.trim())) {
        None => Ok(String::from(DEFAULT)),
        Some(v) if v.is_empty() => Ok(String::from(DEFAULT)),
        Some(v) if animsetid::id_ok(&v) => Ok(v),
        Some(v) => Err(Missing::BadName(v.chars().take(40).collect())),
    }
}

/// The set's picture file as the initramfs names it (its paths have no leading slash).
pub fn path(set: &str) -> String {
    format!("{}/{set}/{}", DIR.trim_start_matches('/'), bitspng::still::FILE)
}

/// The picture's bytes of `set`, copied out of the initramfs (its module is released after `vfs::init`, so nothing
/// may point into it later). Only `set`'s own file is ever looked at.
pub fn take(initramfs: Option<&[u8]>, set: &str) -> Result<Vec<u8>, Missing> {
    let data = initramfs.ok_or(Missing::NoInitramfs)?;
    let png = vfs::cpio::find(data, &path(set)).map_err(|_| Missing::BadArchive)?.ok_or(Missing::NotInImage)?;
    if png.len() > bitspng::still::MOST_BYTES {
        return Err(Missing::Broken("larger than 12 MiB"));
    }
    let mut v = Vec::new();
    v.try_reserve_exact(png.len()).map_err(|_| Missing::NoMemory)?;
    v.extend_from_slice(png);
    Ok(v)
}

/// The chosen set's picture bytes for a boot screen on a `size` frame (None: no frame), or why there are none; None
/// when no boot screen starts there (no frame, smaller than the scene): then the initramfs is not even searched and
/// nothing is copied out of it.
pub fn for_screen(size: Option<(u32, u32)>, chosen: &Result<String, Missing>, initramfs: Option<&[u8]>) -> Option<Result<Vec<u8>, Missing>> {
    let (w, h) = size?;
    crate::bootdraw::Scene::new(w, h)?;
    Some(chosen.clone().and_then(|set| take(initramfs, &set)))
}

/// The decoded ground (2560x1440 RGB rows) and whether the step list is drawn over it.
pub fn decode(png: &[u8], set: &str) -> Result<(Vec<u8>, bool), Missing> {
    let (p, facts) = bitspng::still::check(png, set).map_err(Missing::Broken)?;
    let rgb = p.rgb().map_err(|e| if e == bitspng::decode::NO_MEMORY { Missing::NoMemory } else { Missing::Broken(e) })?;
    Ok((rgb, facts.list))
}
