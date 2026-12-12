//! A path pasted across rooms (wave 62): converted when the whole text is one path of the map, else unchanged.

use super::map::map;
use crate::{Form, PATH_TEXT_MAX, paste_path};

fn to(form: Form, text: &str) -> Option<String> {
    paste_path(&map(), form, text)
}

/// A path of the drive map takes the receiving room's form, from Windows to Linux and back.
#[test]
fn a_path_takes_the_receiving_rooms_form_both_ways() {
    assert_eq!(to(Form::Linux, "D:\\Bilder\\Hafen.jpg").as_deref(), Some("/data/Bilder/Hafen.jpg"));
    assert_eq!(to(Form::Windows, "/data/Bilder/Hafen.jpg").as_deref(), Some("D:\\Bilder\\Hafen.jpg"));
    assert_eq!(to(Form::Windows, "/data/home/1000/Bilder").as_deref(), Some("D:\\home\\1000\\Bilder"));
    assert_eq!(to(Form::Linux, "D:\\home\\1000\\Bilder").as_deref(), Some("/data/home/1000/Bilder"));
    assert_eq!(to(Form::Linux, "C:\\Program Files\\x.exe").as_deref(), Some("/data/windows/drive_c/Program Files/x.exe"));
    assert_eq!(to(Form::Windows, "/data/windows/drive_c/users").as_deref(), Some("C:\\users"), "C: wins inside the prefix");
    assert_eq!(to(Form::Windows, "/data").as_deref(), Some("D:\\"));
    assert_eq!(to(Form::Linux, "D:\\").as_deref(), Some("/data"));
}

/// A stick's letter converts as the map has it, a lower-case letter too; a letter the map lacks does not.
#[test]
fn a_sticks_letter_and_a_lower_case_letter() {
    assert_eq!(to(Form::Linux, "E:\\Urlaub\\Strand.jpg").as_deref(), Some("/media/Mein Stick/Urlaub/Strand.jpg"));
    assert_eq!(to(Form::Windows, "/media/Mein Stick/Urlaub").as_deref(), Some("E:\\Urlaub"));
    assert_eq!(to(Form::Linux, "d:\\Bilder").as_deref(), Some("/data/Bilder"), "the letter in either case");
    assert_eq!(to(Form::Linux, "F:\\x"), None, "a letter the map does not have");
}

/// One pair of double quotes stays around the converted path.
#[test]
fn quotes_stay_around_the_converted_path() {
    assert_eq!(to(Form::Linux, "\"D:\\Bilder\\Hafen.jpg\"").as_deref(), Some("\"/data/Bilder/Hafen.jpg\""));
    assert_eq!(to(Form::Windows, "\"/data/Urlaub 2026/a b.png\"").as_deref(), Some("\"D:\\Urlaub 2026\\a b.png\""));
    assert_eq!(to(Form::Windows, "\"/data/x"), None, "one quote is no pair");
    assert_eq!(to(Form::Linux, "\"\""), None);
    assert_eq!(to(Form::Linux, "\"D:\\a\" \"D:\\b\""), None, "two quoted paths are no one path");
}

/// Names keep their case when a path is converted.
#[test]
fn names_keep_their_case() {
    assert_eq!(to(Form::Windows, "/data/Bild.png").as_deref(), Some("D:\\Bild.png"));
    assert_eq!(to(Form::Windows, "/data/bild.png").as_deref(), Some("D:\\bild.png"));
    assert_eq!(to(Form::Linux, "D:\\Ordner\\BILD.PNG").as_deref(), Some("/data/Ordner/BILD.PNG"));
}

/// A trailing backslash marks a folder on the way to Linux and is not kept; a trailing slash is not kept the other
/// way either (the map has one spelling of a folder).
#[test]
fn a_folders_trailing_separator_goes() {
    assert_eq!(to(Form::Linux, "D:\\Bilder\\").as_deref(), Some("/data/Bilder"));
    assert_eq!(to(Form::Windows, "/data/Bilder/").as_deref(), Some("D:\\Bilder"));
}

/// Any text that is not exactly one path of the drive map passes unchanged.
#[test]
fn everything_else_passes_unchanged() {
    for (form, text) in [
        (Form::Linux, "Das Bild liegt in D:\\Bilder\\Hafen.jpg"),
        (Form::Windows, "Das Bild liegt in /data/Bilder"),
        (Form::Linux, "D:\\Bilder\\a.jpg\nD:\\Bilder\\b.jpg"),
        (Form::Windows, "\"/data/a\"\r\n\"/data/b\""),
        (Form::Linux, "\"D:\\a\"\r\n\"D:\\b\""),
        (Form::Linux, "D:\\Bilder\\Hafen.jpg\n"),
        (Form::Windows, "/data/Bilder\r\n"),
        (Form::Linux, " D:\\Bilder"),
        (Form::Windows, "/data/Bilder "),
        (Form::Windows, "/usr/bin/foot"),
        (Form::Windows, "/data/system/x"),
        (Form::Windows, "/data/a/../system"),
        (Form::Windows, "data/x"),
        (Form::Windows, "/data/a:b"),
        (Form::Windows, "/data/stern*.txt"),
        (Form::Linux, "D:\\a*b"),
        (Form::Linux, "Z:\\home\\georg"),
        (Form::Linux, "\\\\server\\share\\x"),
        (Form::Linux, "D:foo"),
        (Form::Linux, "D:/Bilder"),
        (Form::Linux, "file:///data/x"),
        (Form::Linux, ""),
        (Form::Windows, ""),
    ] {
        assert_eq!(to(form, text), None, "{text:?} to {form:?}");
    }
}

/// A path already in the receiving room's form passes unchanged.
#[test]
fn a_path_already_in_the_target_form_passes_unchanged() {
    assert_eq!(to(Form::Linux, "/data/Bilder"), None);
    assert_eq!(to(Form::Windows, "D:\\Bilder"), None);
}

/// A text longer than any path is no path, even one the map would convert; one just as long still is.
#[test]
fn a_text_longer_than_any_path_passes_unchanged() {
    let body = format!("{}aaaaa", "aaaa\\".repeat(19_659));
    let longest = format!("D:\\{body}");
    assert_eq!(longest.len(), PATH_TEXT_MAX);
    assert_eq!(to(Form::Linux, &longest), Some(format!("/data/{}", body.replace('\\', "/"))));
    assert_eq!(to(Form::Linux, &format!("{longest}a")), None);
}
