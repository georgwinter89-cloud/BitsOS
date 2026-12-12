//! Wave 62: the choice of a paste's conversion by the two rooms, the conversion of the bytes with the drive map
//! (built here as laufwerke builds it, no disk), a map that cannot be read, and the reading of a field's paste.

use std::io::Write;

use smithay::reexports::wayland_server::Display;

use laufwerke::{Built, Form, Layout, Letters, Map, Volume};

use super::*;
use crate::clip_read::{Limits, Piped, Why};

/// C:, D: and a stick E: at "/media/Mein Stick", as the Windows room has them.
fn built() -> bitsfiles::Result<Built> {
    let id = laufwerke::DriveId::FatSerial(0x1a2b_3c4d);
    let mut letters = Letters::default();
    letters.assign(&id).expect("a letter for the stick");
    let stick = Volume { mount: "/media/Mein Stick".into(), fstype: "vfat".into(), source: "/dev/msd1p1".into(), id: Some(id), label: None };
    Ok(Map::build(&Layout::bitsos(), &letters, &[stick]))
}

fn conv(form: Form, text: &str) -> String {
    String::from_utf8(convert(built(), form, text.as_bytes().to_vec())).expect("UTF-8 out")
}

/// Only a paste into the other room kind converts: the Linux form into a BitsOS room, the Windows form back.
#[test]
fn the_two_rooms_choose_the_form() {
    use RoomKind::{BitsOs, Windows};
    assert_eq!(paste_form(Some(Windows), Some(BitsOs)), Some(Form::Linux));
    assert_eq!(paste_form(Some(BitsOs), Some(Windows)), Some(Form::Windows));
    assert_eq!(paste_form(Some(BitsOs), Some(BitsOs)), None);
    assert_eq!(paste_form(Some(Windows), Some(Windows)), None);
    assert_eq!(paste_form(None, Some(Windows)), None, "bitscomp's own copy, or no window had the keyboard");
    assert_eq!(paste_form(Some(Windows), None), None, "a receiver in no room (the assistant's tree)");
}

/// A pasted text that is one path of the drive map is converted; a sentence, lines or no UTF-8 pass unchanged.
#[test]
fn a_path_is_converted_by_the_drive_map_and_the_rest_passes() {
    assert_eq!(conv(Form::Linux, "D:\\Bilder\\Hafen.jpg"), "/data/Bilder/Hafen.jpg");
    assert_eq!(conv(Form::Windows, "/data/home/1000/Bilder"), "D:\\home\\1000\\Bilder");
    assert_eq!(conv(Form::Linux, "E:\\Urlaub"), "/media/Mein Stick/Urlaub");
    assert_eq!(conv(Form::Linux, "\"D:\\Bilder\\Hafen.jpg\""), "\"/data/Bilder/Hafen.jpg\"");
    assert_eq!(conv(Form::Linux, "Siehe D:\\Bilder\\Hafen.jpg"), "Siehe D:\\Bilder\\Hafen.jpg");
    assert_eq!(conv(Form::Windows, "/data/a\n/data/b"), "/data/a\n/data/b");
    let odd = b"D:\\a\xffb".to_vec();
    assert_eq!(convert(built(), Form::Linux, odd.clone()), odd, "bytes that are no UTF-8 are no path");
}

/// A letters file that cannot be read: the event says so and the text passes as it was copied.
#[test]
fn a_drive_map_that_cannot_be_read_is_reported_and_the_text_passes() {
    let dir = std::env::temp_dir().join(format!("bitscomp-clip-rooms-{}", std::process::id()));
    let layout = Layout::under(&dir);
    std::fs::create_dir_all(layout.letters_file.parent().expect("its folder")).expect("the letters folder");
    std::fs::write(&layout.letters_file, "das ist keine Zeile\n").expect("a damaged letters file");
    let c = crate::report::tests::capture();
    let out = convert(bitsfiles::room_map(&layout), Form::Linux, b"D:\\Bilder".to_vec());
    std::fs::remove_dir_all(&dir).expect("the test's folder");
    assert_eq!(out, b"D:\\Bilder");
    let lines = crate::report::tests::lines(&c);
    assert!(matches!(lines.as_slice(), [l] if l.starts_with("bitscomp clip.no_drive_map err=")), "{lines:?}");
}

fn app() -> (Display<App>, App) {
    let d = Display::<App>::new().expect("display");
    let app = App::new(d.handle(), "clip-rooms-test".into(), (2560, 1440));
    (d, app)
}

/// The UTF-8 text kinds, as bitscomp and its X bridge name them.
const TEXTS: [&str; 4] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "TEXT"];

/// Only the UTF-8 text kinds are converted: file lists, Latin-1 STRING and other charsets pass as they are.
/// A MIME type is a text kind however a program spells its case and blanks; an X name only as X names it.
#[test]
fn the_kind_of_the_paste_decides_too() {
    let (_d, mut app) = app();
    app.clip.from = Some(RoomKind::Windows);
    let spelled = ["text/plain;charset=UTF-8", "text/plain; charset=utf-8", "Text/Plain ; Charset = \"UTF8\"", "TEXT/PLAIN"];
    for m in TEXTS.into_iter().chain(spelled) {
        assert_eq!(app.clip_form(m, Some(RoomKind::BitsOs)), Some(Form::Linux), "{m}");
    }
    let others = ["text/uri-list", "x-special/gnome-copied-files", "STRING", "image/png", "text/html", "utf8_string"];
    let charsets = ["text/plain;charset=iso-8859-1", "text/plain;charset=utf-16", "text/plain;", "text/plain;charset=utf-8;format=flowed"];
    for m in others.into_iter().chain(charsets) {
        assert_eq!(app.clip_form(m, Some(RoomKind::BitsOs)), None, "{m}");
    }
    assert_eq!(app.clip_form(TEXTS[0], Some(RoomKind::Windows)), None);
}

/// A new owner while no window has the keyboard has no room; bitscomp's own copy never has one; every owner
/// counts (an offer of an earlier one gives nothing).
#[test]
fn a_new_owner_takes_the_keyboards_room() {
    let (_d, mut app) = app();
    app.clip.from = Some(RoomKind::Windows);
    let g = app.clip.generation;
    app.clip_owner(app.focus_room(), vec![TEXTS[0].into()]);
    assert_eq!((app.clip.from, app.clip.mimes.len(), app.clip.generation), (None, 1, g + 1));
    app.clip.from = Some(RoomKind::Windows);
    app.sys_clip_set("Bericht".into());
    assert_eq!((app.clip.from, app.clip.generation), (None, g + 2));
    assert_eq!(app.clip.mimes, crate::sys_clip::MIMES.map(String::from));
}

fn piped(text: &[u8], form: Option<Form>) -> Piped {
    let (r, mut w) = std::io::pipe().expect("pipe");
    w.write_all(text).expect("write");
    Piped { r, form }
}

/// A field's paste is converted whole before its first line is taken: a text of several lines is no path.
#[test]
fn a_fields_paste_converts_the_whole_text_only() {
    let line = |t: &[u8], f| piped(t, f).read(Limits::LINE);
    assert_eq!(line(b"D:\\Bilder\\Hafen.jpg", Some(Form::Linux)), Ok("/data/Bilder/Hafen.jpg".into()));
    assert_eq!(line(b"D:\\Bilder\\Hafen.jpg", None), Ok("D:\\Bilder\\Hafen.jpg".into()));
    assert_eq!(line(b"D:\\a\nD:\\b", Some(Form::Linux)), Ok("D:\\a".into()));
    let all = Limits { line: false, ..Limits::LINE };
    assert_eq!(piped(b"/data/Bilder", Some(Form::Windows)).read(all), Ok("D:\\Bilder".into()));
    let small = Limits { cap: 4, ..all };
    assert_eq!(piped(b"/data/Bilder", Some(Form::Windows)).read(small), Ok("/dat".into()), "a cut text is not whole");
    assert_eq!(piped(b"", Some(Form::Windows)).read(all), Err(Why::Empty));
}
