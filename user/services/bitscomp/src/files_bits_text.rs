//! Wave 61: the BitsOS look's own German words (plan/spec/dateiansicht-bitsos/project), as Dolphin names its
//! parts; the numbers and the words both looks share stay in files_text.

use crate::files_text as words;

/// The program's name in a BitsOS room (library, start search, title).
pub const FILES: &str = "Dateien";
pub const HOME: &str = "Persönlicher Ordner";
pub const ROOT: &str = "Wurzel";
pub const DATA: &str = "Daten";
pub const PLACES: &str = "Orte";
pub const DEVICES: &str = "Geräte";
pub const SYSTEM: &str = "System";
pub const FOLDERS: &str = "Ordner";
pub const INFO: &str = "Informationen";
pub const SPLIT: &str = "Teilen";
pub const UNSPLIT: &str = "Teilung schließen";
pub const HIDDEN: &str = "Versteckte";
pub const ACTIVE: &str = "aktiv";
pub const READ_ONLY: &str = "nur lesen";
pub const PERSONAL: &str = "Persönlich";
pub const WINDOWS_C: &str = "C: im Windows-Raum";
pub const TREE_NOTE: &str = "Grau: gehört dem System. Sehen ja, ändern nein.";
pub const BAR_HINT: &str = "Klick in die Leiste: Pfad als Text";
pub const PATH: &str = "Pfad";
pub const SEARCH: &str = "Suchen";
pub const PATH_HINT: &str = "Esc zurück zur Leiste";
pub const SEARCH_HINT: &str = "Esc beendet die Suche";
pub const SIZE: &str = "Größe";
/// The information panel's row labels (Main.dc.html), `SIZE` among them.
pub const KIND: &str = "Typ";
pub const CONTENT: &str = "Inhalt";
pub const DIMS: &str = "Abmessung";
pub const CHANGED: &str = "Geändert";
pub const WHERE: &str = "Ort";
pub const OPEN_WITH: &str = "Öffnen mit …";
/// The context menus' words where Dolphin's differ from Explorer's (Georg 28.11.); the keys stay BitsOS's own.
pub const COPY_PLACE: &str = "Speicherort kopieren";
pub const RENAME: &str = "Umbenennen …";
pub const TO_TRASH: &str = "In den Papierkorb verschieben";
pub const NEW: &str = "Neu erstellen";
pub const NEW_FOLDER: &str = "Ordner …";
pub const SORT_BY: &str = "Sortieren nach";
pub const VIEW_MODE: &str = "Ansichtsmodus";
pub const RELOAD: &str = "Neu laden";
pub const SPLIT_HINT: &str = "F3 teilt · Tab wechselt die Seite · Ziehen nach rechts kopiert, mit Umschalt verschiebt";
pub const KEYS_HINT: &str = "Strg+H versteckte · Strg+L Pfad als Text · F7 Ordnerbaum · F9 Orte";
pub const COPYING: &str = "wird kopiert";
/// The stick's name when its file system carries none (Georg's answer of 27.11.).
pub const STICK: &str = "USB-Stick";

/// The Main board's status line: `12 Elemente (3 Ordner, 9 Dateien)`, with hidden files shown (the Baum board)
/// `10 Elemente, davon 4 versteckt`.
pub fn count(total: usize, folders: usize, hidden: Option<usize>) -> String {
    match hidden {
        Some(h) if h > 0 => format!("{}, davon {} versteckt", words::elements(total), words::count(h)),
        _ if total == 0 => words::elements(0),
        _ => format!(
            "{} ({} {}, {} {})",
            words::elements(total),
            words::count(folders),
            "Ordner",
            words::count(total - folders),
            if total - folders == 1 { "Datei" } else { "Dateien" }
        ),
    }
}

/// The selection after the count: `1 ausgewählt, 4,2 MB` (the bytes of the selected files; folders alone: none).
pub fn selected(n: usize, file_bytes: Option<u64>) -> String {
    match (n, file_bytes) {
        (0, _) => String::new(),
        (n, Some(b)) => format!("{} ausgewählt, {}", words::count(n), words::size(b)),
        (n, None) => format!("{} ausgewählt", words::count(n)),
    }
}

/// `612 GB frei`.
pub fn free(bytes: u64) -> String {
    format!("{} frei", words::size(bytes))
}

/// The copy card's title (Geteilt.dc.html): `3 Dateien nach USB-Stick › Sicherung`; `files`: only files go.
pub fn the_card_title(n: usize, files: bool, to: &str, moving: bool, deleting: bool) -> String {
    let what = if !files {
        words::elements(n)
    } else if n == 1 {
        "1 Datei".into()
    } else {
        format!("{} Dateien", words::count(n))
    };
    match (deleting, moving) {
        (true, _) => format!("{what} in den Papierkorb"),
        (false, true) => format!("{what} verschoben nach {to}"),
        (false, false) => format!("{what} nach {to}"),
    }
}

/// `noch etwa 40 s`: what is left at the rate so far, in steps a person reads (5 s below a minute, then minutes).
pub fn left(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return String::new();
    }
    if secs < 60.0 {
        let s = ((secs / 5.0).ceil() * 5.0).max(5.0) as u64;
        format!("noch etwa {s} s")
    } else {
        format!("noch etwa {} min", (secs / 60.0).ceil() as u64)
    }
}

/// A path typed (or given at the start) that the engine cannot take, with the engine's reason.
pub fn no_place(text: &str, err: impl std::fmt::Display) -> String {
    format!("„{text}“ ist kein Ort, den die Dateiansicht öffnen kann: {err}")
}

/// The line a drive path gets in a BitsOS room: real Linux paths there, never drive letters.
pub fn no_letters(path: &str) -> String {
    format!(
        "„{}“ ist ein Laufwerksbuchstabe eines Windows-Raums; in einem BitsOS-Raum öffnet die Dateiansicht nur Linux-Pfade wie /data.",
        path.trim()
    )
}

/// The status line while bitseject writes the stick back and unmounts it (its answer replaces this).
pub const EJECTING: &str = "Der Stick wird ausgeworfen …";

/// The two names of a case twin in the information panel (Main.dc.html).
pub fn twins(a: &str, b: &str) -> String {
    format!("{a} und {b} sind zwei Dateien: Groß und klein zählt, wie unter Linux.")
}

/// A stick's limits in its pane's status line, from the mount table's type (Geteilt.dc.html): FAT keeps files below
/// 4 GB (its 32-bit size field) and folds case.
pub fn limits(fstype: &str, folds: bool) -> Option<String> {
    let max = matches!(fstype, "vfat" | "msdos").then_some("Dateien bis 4 GB");
    let case = folds.then_some("Groß und klein gleich");
    let parts: Vec<&str> = [max, case].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| format!("{}: {}", words::fs_word(fstype), parts.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boards' lines come out as drawn (Main, Geteilt, Baum).
    #[test]
    fn the_boards_lines() {
        assert_eq!(count(12, 3, None), "12 Elemente (3 Ordner, 9 Dateien)");
        assert_eq!(count(10, 6, Some(4)), "10 Elemente, davon 4 versteckt");
        assert_eq!(count(2, 1, Some(0)), "2 Elemente (1 Ordner, 1 Datei)");
        assert_eq!(selected(1, Some(4_404_019)), "1 ausgewählt, 4,2 MB");
        assert_eq!(selected(2, None), "2 ausgewählt");
        assert_eq!(free(612 << 30), "612 GB frei");
        assert_eq!(
            the_card_title(3, true, "USB-Stick › Sicherung", false, false),
            "3 Dateien nach USB-Stick › Sicherung"
        );
        assert_eq!(left(37.0), "noch etwa 40 s");
        assert_eq!(left(130.0), "noch etwa 3 min");
        assert_eq!(limits("vfat", true).as_deref(), Some("FAT: Dateien bis 4 GB, Groß und klein gleich"));
        assert_eq!(limits("ext4", false), None);
    }
}
