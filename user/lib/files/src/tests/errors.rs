use crate::{Error, Kind, kind_of};
use std::io;
use std::path::Path;

/// Each errno has one stable kind and one plain German line naming the file
#[test]
fn errors_have_a_stable_kind_and_a_german_line() {
    let k = |n| kind_of(&io::Error::from_raw_os_error(n));
    assert_eq!(k(13), Kind::Permission);
    assert_eq!(k(1), Kind::Permission);
    assert_eq!(k(2), Kind::NotFound);
    assert_eq!(k(28), Kind::NoSpace);
    assert_eq!(k(122), Kind::NoSpace);
    assert_eq!(k(17), Kind::NameTaken);
    assert_eq!(k(30), Kind::ReadOnly);
    for removed in [5, 6, 19, 107, 116, 123] {
        assert_eq!(k(removed), Kind::Removed, "errno {removed}");
    }
    assert_eq!(k(36), Kind::TooLong);
    assert_eq!(k(18), Kind::Other(18));
    let line = Error::io(&io::Error::from_raw_os_error(28), Path::new("/data/Bilder/Hafen.jpg")).to_string();
    assert_eq!(line, "„Hafen.jpg“: Auf dem Laufwerk ist kein Platz mehr frei.");
    assert!(Error::new(Kind::Removed, Path::new("/m/x")).to_string().contains("Stick abgezogen"));
    assert!(Error::new(Kind::ReadOnly, Path::new("/m/x")).to_string().contains("nur lesen"));
    assert!(Error::new(Kind::Permission, Path::new("/m/x")).to_string().contains("Berechtigung"));
    assert!(Error::new(Kind::NameTaken, Path::new("/m/x")).to_string().contains("schon vergeben"));
    assert!(Error::new(Kind::NotFound, Path::new("/m/x")).to_string().contains("gibt es nicht"));
}
