//! Wave 60: the selection rules as Explorer has them.

use std::ffi::{OsStr, OsString};

use super::*;

fn names() -> Vec<OsString> {
    ["a", "b", "c", "d", "e"].iter().map(OsString::from).collect()
}

fn refs(n: &[OsString]) -> Vec<&OsStr> {
    n.iter().map(OsString::as_os_str).collect()
}

fn set(s: &Sel) -> Vec<String> {
    s.set.iter().map(|n| n.to_string_lossy().into_owned()).collect()
}

/// A click selects one; Strg+click adds or takes one away; Umschalt+click selects from the anchor; Strg+Umschalt
/// adds that range to what was selected.
#[test]
fn clicks_with_strg_and_umschalt() {
    let n = names();
    let r = refs(&n);
    let mut s = Sel::default();
    s.click(&r, 1, false, false);
    assert_eq!(set(&s), ["b"]);
    s.click(&r, 3, true, false);
    assert_eq!(set(&s), ["b", "d"]);
    s.click(&r, 1, true, false);
    assert_eq!(set(&s), ["d"], "Strg+click takes a selected one away");
    s.click(&r, 0, false, true);
    assert_eq!(set(&s), ["a", "b"], "the range from the anchor (the last Strg+click, b)");
    s.click(&r, 4, false, false);
    s.click(&r, 3, false, true);
    assert_eq!(set(&s), ["d", "e"]);
    s.click(&r, 0, false, false);
    s.click(&r, 4, true, true);
    assert_eq!(set(&s), ["a", "b", "c", "d", "e"], "Strg+Umschalt adds the range");
    assert_eq!(s.focus.as_deref(), Some(OsStr::new("e")));
}

/// The arrows move the focus and select it; with Umschalt the range from the anchor; with Strg only the focus
/// moves and Strg+Leertaste toggles it; the ends hold.
#[test]
fn the_arrows_move_and_extend() {
    let n = names();
    let r = refs(&n);
    let mut s = Sel::default();
    s.step(&r, 1, false, false);
    assert_eq!(set(&s), ["a"], "the first step from nothing selects the first");
    s.step(&r, 2, false, false);
    assert_eq!(set(&s), ["c"]);
    s.step(&r, 1, true, false);
    s.step(&r, 1, true, false);
    assert_eq!(set(&s), ["c", "d", "e"]);
    s.step(&r, 10, true, false);
    assert_eq!(set(&s), ["c", "d", "e"], "the end holds");
    s.step(&r, -4, true, false);
    assert_eq!(set(&s), ["a", "b", "c"], "the range turns at the anchor");
    s.step(&r, 2, false, true);
    assert_eq!(set(&s), ["a", "b", "c"], "Strg moves the focus alone");
    assert_eq!(s.focus.as_deref(), Some(OsStr::new("c")));
    s.toggle_focus();
    assert_eq!(set(&s), ["a", "b"]);
    let mut e = Sel::default();
    e.step(&r, -1, false, false);
    assert_eq!(set(&e), ["e"], "up from nothing: the last");
    e.step(&[], 1, false, false);
}

/// Strg+A selects all; the frame selects what it touches, with Strg what it touches toggles against what was
/// selected when it began; a listing read again keeps only what is still there.
#[test]
fn all_the_frame_and_a_new_listing() {
    let n = names();
    let r = refs(&n);
    let mut s = Sel::default();
    s.all(&r);
    assert_eq!(s.len(), 5);
    let base = s.set.clone();
    s.frame(&base, &[OsStr::new("b"), OsStr::new("c")], true);
    assert_eq!(set(&s), ["a", "d", "e"]);
    s.frame(&base, &[OsStr::new("b"), OsStr::new("c")], false);
    assert_eq!(set(&s), ["b", "c"]);
    assert_eq!(s.anchor.as_deref(), Some(OsStr::new("b")));
    s.keep_only(&[OsStr::new("c"), OsStr::new("x")]);
    assert_eq!(set(&s), ["c"]);
    assert_eq!(s.anchor, None, "the anchor was taken away");
    assert_eq!(s.focus.as_deref(), Some(OsStr::new("c")));
    s.clear();
    assert!(s.set.is_empty() && s.focus.is_some(), "clearing keeps the keyboard's place");
}
