//! Wave 63: the JPEG thumbnails: the scale and the memory a decode takes (the memory figure handed in, never read
//! from this host), the thumbnails' bookkeeping (how many decode at once, none twice, which go, which bitscomp
//! gets), and that the looks name them only where they are shown.

use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use super::*;
use crate::files_look::Mode;
use crate::files_test_fix as fix;

/// A JPEG of the reader's corpus (61 x 43, progressive).
pub(crate) fn jpeg() -> Vec<u8> {
    let c = crate::icon_jpeg::tests::corpus::CASES.iter().find(|c| c.name == "progressive").unwrap();
    crate::icon_jpeg::tests::bytes(c.jpeg)
}

fn key(name: &str) -> Key {
    (PathBuf::from("/data/Bilder").join(name), UNIX_EPOCH + Duration::from_secs(9), 7)
}

fn img() -> Argb {
    Argb { w: 2, h: 1, px: vec![0xff11_2233, 0xff44_5566] }
}

/// A photo far larger than the thumbnail is decoded at an eighth, a small one whole, never larger than itself;
/// the memory figure decides from the header: too little, and the file is refused with both numbers
#[test]
fn the_scale_and_the_memory_follow_from_the_header() {
    let photo = jpeg::Header { w: 4032, h: 3024, progressive: false, sampling: vec![(2, 2), (1, 1), (1, 1)] };
    assert_eq!(scale_for(&photo, (352, 264)), Scale::Eighth);
    let small = jpeg::Header { w: 640, h: 480, ..photo.clone() };
    assert_eq!(scale_for(&small, (352, 264)), Scale::Full, "an eighth (80x60) would not cover 352x264");
    let tiny = jpeg::Header { w: 61, h: 43, ..photo.clone() };
    assert_eq!(scale_for(&tiny, (352, 264)), Scale::Full);
    let b = jpeg();
    let t = thumbnail(&b, (352, 264), 1 << 30).unwrap();
    assert_eq!((t.w, t.h), (61, 43), "a small picture keeps its size");
    let t = thumbnail(&b, (30, 30), 1 << 30).unwrap();
    assert_eq!((t.w, t.h), (30, 21), "fitted into the box, the ratio kept");
    let need = jpeg::need(&jpeg::header(&b).unwrap(), Scale::Full) + b.len() as u64;
    assert!(thumbnail(&b, (352, 264), need).is_ok(), "exactly enough");
    let e = thumbnail(&b, (352, 264), need - 1).unwrap_err();
    assert!(e.contains("MB"), "{e}");
    // A header that claims a huge picture is refused before anything is allocated.
    let mut huge = b.clone();
    let sof = huge.windows(2).position(|w| w == [0xFF, 0xC2]).unwrap();
    huge[sof + 5..sof + 9].copy_from_slice(&[0xEA, 0x60, 0xEA, 0x60]);
    let e = thumbnail(&huge, (352, 264), 100 << 20).unwrap_err();
    assert!(e.contains("60000x60000") && e.contains("frei sind 100 MB"), "{e}");
    assert!(thumbnail(b"kein Bild", (352, 264), 1 << 30).is_err());
}

/// At most as many decode at once as there are threads; a decoded one or a refused one is not decoded again; the
/// kept ones beyond three times the wanted go, the least recently wanted first; bitscomp gets each once
#[test]
fn the_bookkeeping_decodes_each_once_and_keeps_three_screens() {
    let mut t = Thumbs::default();
    let wanted: Vec<Key> = (0..5).map(|i| key(&format!("{i}.jpg"))).collect();
    let first = t.plan(&wanted, 2);
    assert_eq!(first, wanted[..2], "two threads: two at once");
    assert!(t.plan(&wanted, 2).is_empty(), "both still running");
    t.done(wanted[0].clone(), Ok(img()));
    t.done(wanted[1].clone(), Err("kaputt".into()));
    assert_eq!(t.plan(&wanted, 2), wanted[2..4], "the decoded and the refused one are not tried again");
    let id = t.ask(wanted[0].clone()).expect("decoded");
    assert_eq!(t.ask(wanted[1].clone()), None, "refused: the icon stays");
    assert_eq!(t.take_asked(), wanted[..2], "what the look asked for, each once");
    assert!(t.take_asked().is_empty());
    let sent = t.to_send([id].into());
    assert_eq!(sent.len(), 1);
    assert_eq!(*sent[0].1, img());
    assert!(t.to_send([id].into()).is_empty(), "bitscomp holds it already");
    assert!(t.to_send(HashSet::new()).is_empty());
    assert_eq!(t.to_send([id].into()).len(), 1, "a look without it let bitscomp drop it: it goes again");
    // Twelve decoded, then a pass that wants one of them: three stay (three times what is wanted), that one among
    // them; then a pass that wants three others keeps those.
    let mut t = Thumbs::default();
    let many: Vec<Key> = (0..12).map(|i| key(&format!("m{i}.jpg"))).collect();
    assert_eq!(t.plan(&many, 12).len(), 12);
    for k in &many {
        t.done(k.clone(), Ok(img()));
    }
    t.plan(&many[5..6], 12);
    assert_eq!(t.kept.len(), 3);
    assert!(t.kept.contains_key(&many[5]), "the wanted one stays");
    let left: Vec<Key> = t.kept.keys().cloned().collect();
    assert!(t.plan(&left, 12).is_empty(), "nothing to decode");
    assert_eq!(t.kept.len(), 3);
}

/// The looks name a JPEG's thumbnail where it is shown: the Windows look's large icons and tiles, not its details;
/// the BitsOS look's Symbole and its information panel, not Kompakt; never another picture type
#[test]
fn the_looks_name_thumbnails_where_they_are_shown() {
    let mut v = fix::in_bilder();
    let e = v.entries.iter().find(|e| e.name.shown == "Sonnenuntergang.jpg").unwrap().clone();
    let k: Key = (e.path.clone(), e.modified, e.size);
    let thumb = |v: &crate::files_model::View| match v.look().unwrap().content {
        crate::files_look::Content::Items(it) => it.items.iter().find(|i| i.name == "Sonnenuntergang.jpg").map(|i| i.thumb),
        _ => None,
    };
    v.set_mode(Mode::Details);
    v.thumbs.take_asked();
    assert_eq!(thumb(&v), Some(None));
    assert!(v.thumbs.take_asked().is_empty(), "the details ask for none");
    for m in [Mode::Icons, Mode::Tiles] {
        v.set_mode(m);
        assert_eq!(thumb(&v), Some(None), "{m:?}: not decoded yet");
        let asked = v.thumbs.take_asked();
        assert!(asked.contains(&k), "{m:?} asks for it");
        assert!(asked.iter().all(|a| is_jpeg(&a.0.to_string_lossy())), "only JPEGs: {asked:?}");
    }
    v.thumbs.plan(std::slice::from_ref(&k), 1);
    v.thumbs.done(k.clone(), Ok(img()));
    let id = thumb(&v).flatten().expect("named once decoded");
    assert!(ids_of(&v.look().unwrap()).contains(&id));
    let mut b = crate::files_bits_test_fix::view();
    b.sel.only("Sonnenuntergang.jpg".as_ref());
    b.b_mut().info = true;
    let bits_e = b.entries.iter().find(|e| e.name.shown == "Sonnenuntergang.jpg").unwrap().clone();
    let bk: Key = (bits_e.path.clone(), bits_e.modified, bits_e.size);
    b.bits_look();
    assert!(b.thumbs.take_asked().contains(&bk), "Symbole and the information panel ask for it");
    b.thumbs.plan(std::slice::from_ref(&bk), 1);
    b.thumbs.done(bk.clone(), Ok(img()));
    let l = b.bits_look().unwrap();
    let id = l.info.as_ref().and_then(|i| i.thumb).expect("the information panel's preview");
    assert!(l.panes[0].items.items.iter().any(|i| i.thumb == Some(id)), "and the item's frame");
    assert_eq!(ids_of_bits(&l), [id].into());
    b.set_mode(Mode::Tiles);
    let l = b.bits_look().unwrap();
    assert!(l.panes[0].items.items.iter().all(|i| i.thumb.is_none()), "Kompakt keeps its small icons");
    assert!(is_jpeg("a.JPG") && is_jpeg("b.jpeg") && is_jpeg("c.jfif") && !is_jpeg("d.png") && !is_jpeg(".jpg") && !is_jpeg("jpg"));
}

/// "Beide vergleichen" names both sides' pictures where they are JPEGs, once decoded; without the comparison open
/// it asks for none
#[test]
fn the_comparison_names_both_pictures() {
    let mut v = fix::in_bilder();
    let id = fix::asking(&mut v);
    v.thumbs.take_asked();
    let q = |v: &crate::files_model::View| v.look().unwrap().copy.unwrap().question.unwrap();
    assert_eq!(q(&v).pictures, (None, None));
    assert!(v.thumbs.take_asked().is_empty(), "no comparison: nothing asked");
    v.jobs.iter_mut().find(|j| j.id == id).unwrap().compare = true;
    assert_eq!(q(&v).pictures, (None, None), "not decoded yet");
    let asked = v.thumbs.take_asked();
    assert_eq!(asked.len(), 2, "the target's and the source's: {asked:?}");
    v.thumbs.plan(&asked, 2);
    for k in asked {
        v.thumbs.done(k, Ok(img()));
    }
    let (a, b) = q(&v).pictures;
    assert!(a.is_some() && b.is_some() && a != b);
    assert_eq!(ids_of(&v.look().unwrap()), [a.unwrap(), b.unwrap()].into());
}
