//! AS-4: the boot screen's still picture of an animation set (`boot.png` in the set's folder): the one rule the build
//! that writes it (`cargo xtask animset-stills`) and the kernel's boot screen that draws it check, so the two cannot
//! disagree. 2560x1440, 8-bit RGB (the picture is opaque), at most `MOST_BYTES`, and one tEXt chunk `KEY` that names
//! the set it belongs to, whether the kernel draws its step list over it, and the build's stamp of its inputs.

use crate::decode::{Png, parse};
use alloc::format;
use alloc::string::String;

pub const WIDTH: u32 = 2560;
pub const HEIGHT: u32 = 1440;
/// The largest file taken: the raw picture is 11 MB, a PNG of noise a little more.
pub const MOST_BYTES: usize = 12 << 20;
/// The tEXt keyword of the picture's facts.
pub const KEY: &str = "bitsos-still";
pub const FILE: &str = "boot.png";

/// What the picture's text says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts<'a> {
    pub set: &'a str,
    /// The kernel draws its step list over the picture (a set whose start screen stands, `still` in set.json: the
    /// picture is that screen without its live rows).
    pub list: bool,
    /// The build's hash of what made the picture (the kernel does not read it).
    pub stamp: &'a str,
}

/// The text of `KEY` for a picture of `set`.
pub fn text(set: &str, list: bool, stamp: &str) -> String {
    format!("v1 set={set} list={} stamp={stamp}", u8::from(list))
}

fn facts(t: &str) -> Option<Facts<'_>> {
    let mut w = t.split(' ');
    if w.next()? != "v1" {
        return None;
    }
    let set = w.next()?.strip_prefix("set=")?;
    let list = match w.next()?.strip_prefix("list=")? {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    let stamp = w.next()?.strip_prefix("stamp=")?;
    w.next().is_none().then_some(Facts { set, list, stamp })
}

/// Checks the still picture `png` of the set `set` without inflating it: (its chunks, its facts). Err: why it is
/// no still picture of that set.
pub fn check<'a>(png: &'a [u8], set: &str) -> Result<(Png<'a>, Facts<'a>), &'static str> {
    if png.len() > MOST_BYTES {
        return Err("larger than 12 MiB");
    }
    let p = parse(png)?;
    if (p.width, p.height) != (WIDTH, HEIGHT) {
        return Err("not 2560x1440");
    }
    let f = p.text(KEY).and_then(facts).ok_or("no bitsos-still text of format v1")?;
    if f.set != set {
        return Err("the picture of another set");
    }
    Ok((p, f))
}
