//! Wave 60: the file view's German words and numbers, as Windows' Explorer and the approved draft write them:
//! sizes in steps of 1024 with a decimal comma (`2,1 MB`, `84 KB`, `612 GB`), dates `26.11.2026 18:12` in local
//! time, `8 Elemente`, `1 Element ausgewählt · 4,2 MB`.

use std::time::{SystemTime, UNIX_EPOCH};

pub const FOR_ALL: &str = "Für alle weiteren Treffer dasselbe tun";
pub const PC: &str = "Dieser PC";
pub const TRASH: &str = "Papierkorb";
pub const START: &str = "Start";
/// The program's name in the library and the start search, as Windows names it.
pub const EXPLORER: &str = "Datei-Explorer";
pub const NEW_FOLDER: &str = "Neuer Ordner";

/// A whole number with the German thousands point (`12.345`).
pub fn count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// `n Elemente` (one: `1 Element`).
pub fn elements(n: usize) -> String {
    if n == 1 { "1 Element".into() } else { format!("{} Elemente", count(n)) }
}

/// A size as the draft writes it: bytes below 1 KB, whole KB, then MB, GB and TB with one decimal below 100.
pub fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return if bytes == 1 { "1 Byte".into() } else { format!("{bytes} Bytes") };
    }
    let units = ["KB", "MB", "GB", "TB", "PB"];
    let mut v = bytes as f64 / 1024.0;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < units.len() {
        v /= 1024.0;
        u += 1;
    }
    // A value that rounds up to the next step is written in it (1023,96 KB is 1,0 MB, as Explorer writes it).
    if u == 0 {
        let r = v.round();
        return if r >= 1024.0 { "1,0 MB".into() } else { format!("{} KB", r as u64) };
    }
    if v < 100.0 {
        let r = (v * 10.0).round() / 10.0;
        if r < 100.0 {
            return format!("{} {}", format!("{r:.1}").replace('.', ","), units[u]);
        }
    }
    let r = v.round();
    if r >= 1024.0 && u + 1 < units.len() {
        return format!("1,0 {}", units[u + 1]);
    }
    format!("{} {}", r as u64, units[u])
}

/// Seconds since 1970 of a time (before 1970: negative).
pub fn secs(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

/// `26.11.2026 18:12` in local time.
pub fn date(t: SystemTime) -> String {
    crate::programme_text::when(secs(t)).replacen(", ", " ", 1)
}

/// The status line's selection part: `1 Element ausgewählt · 4,2 MB` (the size of the selected files; none when
/// only folders are selected, as Explorer shows it).
pub fn selection(n: usize, file_bytes: Option<u64>) -> String {
    if n == 0 {
        return String::new();
    }
    let what = if n == 1 { "1 Element ausgewählt".to_string() } else { format!("{} Elemente ausgewählt", count(n)) };
    match file_bytes {
        Some(b) => format!("{what} · {}", size(b)),
        None => what,
    }
}

/// `612 GB frei von 884 GB`.
pub fn free_of(free: u64, total: u64) -> String {
    format!("{} frei von {}", size(free), size(total))
}

/// The search field's empty text: `Bilder durchsuchen`.
pub fn search_hint(place: &str) -> String {
    format!("{place} durchsuchen")
}

/// A drive's name with its letter: `Daten (D:)`.
pub fn drive_name(name: &str, letter: char) -> String {
    format!("{name} ({letter}:)")
}

/// What a file system type is called in a sentence (the mount table's word).
pub fn fs_word(fstype: &str) -> &str {
    match fstype {
        "vfat" | "msdos" => "FAT",
        "exfat" => "exFAT",
        "ntfs" | "ntfs3" => "NTFS",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The board's sizes come out as drawn (Ordner.dc.html, Main.dc.html, Kopieren.dc.html).
    #[test]
    fn sizes_are_written_as_the_draft_writes_them() {
        assert_eq!(size(0), "0 Bytes");
        assert_eq!(size(1), "1 Byte");
        assert_eq!(size(1023), "1023 Bytes");
        assert_eq!(size(84 * 1024), "84 KB");
        assert_eq!(size(612 * 1024), "612 KB");
        assert_eq!(size(2_202_010), "2,1 MB");
        assert_eq!(size((17.0 * 1048576.0) as u64), "17,0 MB");
        assert_eq!(size(612 * 1024 * 1024 * 1024), "612 GB");
        assert_eq!(size((16.4 * 1073741824.0) as u64), "16,4 GB");
        assert_eq!(size(1024 * 1024 - 10), "1,0 MB");
        assert_eq!(size((99.97 * 1048576.0) as u64), "100 MB");
    }

    /// Counts carry the thousands point, one is singular.
    #[test]
    fn counts_and_the_selection_line() {
        assert_eq!(elements(1), "1 Element");
        assert_eq!(elements(8), "8 Elemente");
        assert_eq!(elements(12345), "12.345 Elemente");
        assert_eq!(selection(1, Some(4_404_019)), "1 Element ausgewählt · 4,2 MB");
        assert_eq!(selection(2, None), "2 Elemente ausgewählt");
        assert_eq!(selection(0, Some(5)), "");
        assert_eq!(free_of(612 << 30, 884 << 30), "612 GB frei von 884 GB");
        assert_eq!(drive_name("Daten", 'D'), "Daten (D:)");
        assert_eq!(search_hint(PC), "Dieser PC durchsuchen");
    }
}
