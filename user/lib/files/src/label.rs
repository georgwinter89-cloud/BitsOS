//! The type a folder listing shows, as Windows 11's Explorer writes it in German: the item's own list (Dateiordner,
//! JPG-Bild, PNG-Bild, Textdokument, Anwendung, Windows Installer-Paket) and the draft's SVG-Bild and WEBP-Bild
//! (plan/spec/dateiansicht/project/Ordner.dc.html); any other extension `<EXT>-Datei`, none at all `Datei`, as
//! Explorer does. The extension is what follows the last dot, in any case.

use std::ffi::OsStr;

pub const FOLDER: &str = "Dateiordner";

/// Extension (lower case) and label.
const KNOWN: [(&str, &str); 8] = [
    ("jpg", "JPG-Bild"),
    ("png", "PNG-Bild"),
    ("svg", "SVG-Bild"),
    ("webp", "WEBP-Bild"),
    ("txt", "Textdokument"),
    ("exe", "Anwendung"),
    ("msi", "Windows Installer-Paket"),
    ("", "Datei"),
];

/// The extensions (lower case) BitsOS counts as pictures: the view's picture icon, and Brave opens them until
/// BitsOS has a picture viewer of its own (Georg 27.11.).
const PICTURES: [&str; 12] = ["jpg", "jpeg", "png", "gif", "bmp", "svg", "webp", "tif", "tiff", "ico", "avif", "heic"];

/// Whether a file named `name` is a picture by its extension (after the last dot, in any case).
pub fn is_picture(name: &OsStr) -> bool {
    let shown = crate::name::shown(name);
    shown.rsplit_once('.').is_some_and(|(stem, e)| !stem.is_empty() && PICTURES.contains(&e.to_lowercase().as_str()))
}

/// The label of a file named `name` (a folder is `FOLDER`).
pub fn of_file(name: &OsStr) -> String {
    let shown = crate::name::shown(name);
    let ext = shown.rsplit_once('.').map_or("", |(_, e)| e);
    let lower = ext.to_lowercase();
    match KNOWN.iter().find(|(e, _)| *e == lower) {
        Some((_, label)) => (*label).to_string(),
        None => format!("{}-Datei", ext.to_uppercase()),
    }
}
