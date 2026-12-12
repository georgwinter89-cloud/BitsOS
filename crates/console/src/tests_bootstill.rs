//! AS-4: the boot screen's still picture of the chosen animation set: where the choice comes from, that only that
//! set's picture is ever taken, why one is missing, and that the kernel's screen over absicht's picture is today's.
extern crate std;

use crate::bootdraw::{self, Ground, SCENE_H, SCENE_W, Scene, View};
use crate::bootsteps::Steps;
use crate::bootstill::{DEFAULT, DIR, KEY, Missing, chosen, decode, for_screen, path, take};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use display::RamFrame;

/// A newc archive of `(name, regular file data)` entries.
fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut put = |name: &str, mode: u32, body: &[u8]| {
        let hdr = alloc::format!("070701{:08x}{mode:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}", 1, 0, 0, 1, 0, body.len(), 0, 0, 0, 0, name.len() + 1, 0);
        out.extend_from_slice(hdr.as_bytes());
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        while out.len() % 4 != 0 {
            out.push(0);
        }
        out.extend_from_slice(body);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    };
    for (n, d) in files {
        put(n, 0o100644, d);
    }
    put("TRAILER!!!", 0, b"");
    out
}

fn still_png(set: &str, list: bool, w: u32) -> Vec<u8> {
    let text = bitspng::still::text(set, list, "0");
    bitspng::encode_rgb_text(w, SCENE_H, usize::MAX, &[(bitspng::still::KEY, &text)], |_, b| b.fill(0x22)).unwrap()
}

/// No CONFIG value is the default set; a value that is no set name is said, never used.
#[test]
fn no_choice_is_the_default_and_a_bad_value_is_said() {
    let none = |_: &str| None;
    assert_eq!(chosen(&none), Ok(DEFAULT.to_string()));
    let empty = |k: &str| (k == KEY).then(|| String::from("  "));
    assert_eq!(chosen(&empty), Ok(DEFAULT.to_string()));
    let abs = |k: &str| (k == KEY).then(|| String::from(" absicht\r"));
    assert_eq!(chosen(&abs), Ok("absicht".to_string()));
    let bad = |k: &str| (k == KEY).then(|| String::from("../licht"));
    let m = chosen(&bad).unwrap_err();
    assert_eq!(m, Missing::BadName("../licht".to_string()));
    assert_eq!((m.word(), m.detail()), ("bad_name", "../licht"));
    assert_eq!(m.line(""), "Startbild fehlt: „../licht“ in CONFIG.TXT (animset) ist kein Set-Name.");
}

/// The kernel's choice and folder are bitscomp's (`animsetid::DEFAULT`, `animsetid::DIR`, one crate for both): the
/// picture's path is that folder in the archive, which names its paths without the leading slash.
#[test]
fn the_default_and_the_folder_are_bitscomps() {
    assert_eq!(path("licht"), "bitsos/share/animsets/licht/boot.png");
    assert_eq!(alloc::format!("/{}", path(DEFAULT)), alloc::format!("{DIR}/{DEFAULT}/boot.png"));
}

/// Only the chosen set's own file is taken: with absicht's picture in the image, licht chosen has none.
#[test]
fn only_the_chosen_sets_picture_is_taken() {
    let abs = still_png("absicht", true, SCENE_W);
    let cpio = archive(&[("bitsos/share/animsets/absicht/boot.png", &abs), ("bitsos/share/animsets/absicht/set.json", b"{}")]);
    assert_eq!(take(Some(&cpio), "absicht").unwrap(), abs);
    assert_eq!(take(Some(&cpio), "licht"), Err(Missing::NotInImage));
    assert_eq!(take(None, "absicht"), Err(Missing::NoInitramfs));
    assert_eq!(take(Some(&cpio[..40]), "absicht"), Err(Missing::BadArchive));
    assert_eq!(Missing::NotInImage.line("licht"), "Startbild von „licht“ fehlt: nicht im Startabbild.");
}

/// The picture is copied out of the initramfs only for a boot screen that starts: no frame or one smaller than the
/// scene takes nothing (the kernel heap keeps no copy for the whole uptime); a larger screen shows it centred.
#[test]
fn the_picture_is_taken_only_when_the_screen_starts() {
    let abs = still_png("absicht", true, SCENE_W);
    let cpio = archive(&[("bitsos/share/animsets/absicht/boot.png", &abs)]);
    let set: Result<String, Missing> = Ok("absicht".to_string());
    assert_eq!(for_screen(None, &set, Some(&cpio)), None, "no frame");
    assert_eq!(for_screen(Some((1920, 1080)), &set, Some(&cpio)), None, "a screen smaller than the scene");
    assert_eq!(for_screen(Some((2560, 1439)), &set, Some(&cpio)), None, "one row short");
    assert_eq!(for_screen(Some((SCENE_W, SCENE_H)), &set, Some(&cpio)), Some(Ok(abs.clone())));
    assert_eq!(for_screen(Some((3840, 2160)), &set, Some(&cpio)), Some(Ok(abs)));
    let bad = Err(Missing::BadName("x/y".to_string()));
    assert_eq!(for_screen(Some((SCENE_W, SCENE_H)), &bad, Some(&cpio)), Some(Err(Missing::BadName("x/y".to_string()))), "a bad name is said on the screen");
    assert_eq!(for_screen(Some((SCENE_W, SCENE_H)), &set, None), Some(Err(Missing::NoInitramfs)));
}

/// A picture that is not the set's still picture is broken, with the reason the build's rule gives.
#[test]
fn a_wrong_picture_is_broken_with_its_reason() {
    let abs = still_png("absicht", true, SCENE_W);
    let (rgb, list) = decode(&abs, "absicht").unwrap();
    assert_eq!((rgb.len(), list), ((SCENE_W * SCENE_H * 3) as usize, true));
    assert_eq!(decode(&still_png("licht", false, SCENE_W), "licht").unwrap().1, false);
    assert_eq!(decode(&abs, "licht"), Err(Missing::Broken("the picture of another set")));
    assert_eq!(decode(&still_png("absicht", true, 1920), "absicht"), Err(Missing::Broken("not 2560x1440")));
    let mut cut = abs.clone();
    cut.truncate(abs.len() - 20);
    assert_eq!(decode(&cut, "absicht"), Err(Missing::Broken("cut off")));
    let m = Missing::Broken("not 2560x1440");
    assert_eq!((m.word(), m.detail(), m.line("absicht").as_str()), ("broken", "not 2560x1440", "Startbild von „absicht“ ist beschädigt."));
}

fn rgb_of(f: &RamFrame) -> Vec<u8> {
    f.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect()
}

/// absicht's still picture is today's scene bare of its live parts (examples/boot_still.rs); the kernel's screen
/// over it, the list drawn on top, is today's whole picture, also after a change.
#[test]
fn the_kernels_screen_over_absichts_picture_is_todays() {
    let bare = {
        let mut f = RamFrame::new(SCENE_W, SCENE_H);
        Scene::with(SCENE_W, SCENE_H, Ground::Scene, false).unwrap().draw_all(&mut f, &View::of(&Steps::new()));
        rgb_of(&f)
    };
    let mut s = Steps::new();
    s.feed("[    0.120000] I kernel start version=0.1.0 generation=7");
    s.feed("[    0.140000] I mm frames free_mb=30000 total_mb=32000");
    let (before, v1) = (s, View::of(&s));
    s.feed("[    0.300000] I smp done cpus=16 failed=0");
    let v2 = View::of(&s);
    let today = |v: &View| {
        let mut f = RamFrame::new(SCENE_W, SCENE_H);
        Scene::new(SCENE_W, SCENE_H).unwrap().draw_all(&mut f, v);
        f
    };
    let over = Scene::with(SCENE_W, SCENE_H, Ground::Picture(&bare), true).unwrap();
    let mut f = RamFrame::new(SCENE_W, SCENE_H);
    over.draw_all(&mut f, &v1);
    assert!(f.pixels() == today(&v1).pixels(), "the first picture over absicht's still is today's");
    over.draw_changes(&mut f, &v1, &v2);
    assert!(f.pixels() == today(&v2).pixels(), "a change over the still is today's whole picture");
    assert_ne!(View::of(&before), v2);
    // A picture of a set drawn alone (no list over it) is the picture, nothing else.
    let alone = Scene::with(SCENE_W, SCENE_H, Ground::Picture(&bare), false).unwrap();
    let mut g = RamFrame::new(SCENE_W, SCENE_H);
    alone.draw_all(&mut g, &v2);
    assert!(rgb_of(&g) == bare, "a set's picture without its list is drawn as it is");
    assert!(Scene::with(SCENE_W, SCENE_H, Ground::Picture(&bare[3..]), true).is_none(), "a picture of the wrong size is no ground");
}

/// No picture: the plain ground with the line in the title's place, the list as ever, and nothing of a set's picture
/// (the ring's core is the sunken ground, not the accent).
#[test]
fn a_missing_picture_is_said_over_a_plain_ground_with_the_list() {
    let mut s = Steps::new();
    s.feed("[    0.120000] I kernel start version=0.1.0 generation=7");
    let line = Missing::NotInImage.line("licht");
    let v = View::of(&s);
    let mut f = RamFrame::new(SCENE_W, SCENE_H);
    Scene::with(SCENE_W, SCENE_H, Ground::Plain(&line), true).unwrap().draw_all(&mut f, &v);
    let at = |x: i32, y: i32| f.pixels()[(y as u32 * SCENE_W + x as u32) as usize];
    let (cx, cy) = bootdraw::RING_CENTRE;
    assert_eq!(at(cx, cy), bootdraw::SUNKEN, "no ring, no other set's picture");
    let title = bootdraw::px(664);
    let red = (title..title + bootdraw::px(84)).flat_map(|y| (600..1960).map(move |x| (x, y))).filter(|&(x, y)| (at(x, y) >> 16) & 0xFF > 0xC0).count();
    assert!(red > 50, "the line is drawn in the warning colour: {red}");
    let row = bootdraw::row_top(0);
    let lit = (row..bootdraw::row_top(1)).flat_map(|y| (176..330).map(move |x| (x, y))).filter(|&(x, y)| (at(x, y) >> 8) & 0xFF > 0x60).count();
    assert!(lit > 20, "the list is drawn: {lit}");
}
