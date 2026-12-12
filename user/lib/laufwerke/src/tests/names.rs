use crate::{Why, check_name};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

fn why(name: &str) -> Why {
    check_name(OsStr::new(name)).expect_err(name)
}

#[test]
fn ordinary_names_pass_unchanged() {
    for n in ["Bilder", "bild.png", "Bild.png", "Größe ä ö ü ß.txt", "a.b.c", ".hidden", "CONSOLE", "NULL.txt", "COM10", "LPT", "auxiliary.doc", "com", "x y", "😀.png", "CONIN", "CONOUT", "CONOUT$X", "CLOCK$"] {
        assert_eq!(check_name(OsStr::new(n)), Ok(n), "{n}");
    }
    let long = "a".repeat(255);
    assert_eq!(check_name(OsStr::new(&long)), Ok(long.as_str()));
}

#[test]
fn every_forbidden_character_is_reported() {
    for c in ['<', '>', ':', '"', '|', '?', '*', '\\'] {
        assert_eq!(why(&format!("a{c}b")), Why::Char(c), "{c}");
    }
    for b in 1u8..0x20 {
        let name = [b'a', b, b'b'];
        assert_eq!(check_name(OsStr::from_bytes(&name)), Err(Why::Control(b)), "{b:#x}");
    }
}

#[test]
fn trailing_dot_and_space_dots_and_empty() {
    assert_eq!(why("datei."), Why::TrailingDot);
    assert_eq!(why("datei.txt."), Why::TrailingDot);
    assert_eq!(why("datei "), Why::TrailingSpace);
    assert_eq!(why("."), Why::Dot);
    assert_eq!(why(".."), Why::Dot);
    assert_eq!(why(""), Why::Empty);
}

#[test]
fn reserved_names_in_every_case_and_with_an_extension() {
    let mut names: Vec<String> = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].iter().map(|s| s.to_string()).collect();
    for p in ["COM", "LPT"] {
        for d in "0123456789¹²³".chars() {
            names.push(format!("{p}{d}"));
        }
    }
    for n in &names {
        for v in [n.clone(), n.to_lowercase(), mixed(n), format!("{n}.txt"), format!("{}.tar.gz", n.to_lowercase()), format!("{n} .txt")] {
            assert_eq!(why(&v), Why::Reserved, "{v}");
        }
    }
}

fn mixed(s: &str) -> String {
    s.chars().enumerate().map(|(i, c)| if i % 2 == 1 { c.to_ascii_lowercase() } else { c }).collect()
}

#[test]
fn not_utf8_and_too_long() {
    assert_eq!(check_name(OsStr::from_bytes(b"bild\xff.png")), Err(Why::NotUtf8));
    assert_eq!(why(&"a".repeat(256)), Why::TooLong(256));
    // 128 characters outside the BMP are 256 UTF-16 units.
    assert_eq!(why(&"😀".repeat(128)), Why::TooLong(256));
}
