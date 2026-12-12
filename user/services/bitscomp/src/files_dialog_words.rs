//! Wave 62: the file dialog's words in the room's look: Explorer's dialog in a Windows room ("Dateiname:",
//! "Dateityp:", "Speichern unter bestätigen"), KDE's file dialog as Dolphin's German has it in a BitsOS room
//! ("Name:", "Filter:", "Datei existiert bereits"). The program's own accept label wins over the look's word.

use crate::files_dialog::{Dialog, Method, unmnemonic};
use crate::room::RoomKind;

pub const CANCEL: &str = "Abbrechen";
pub const CHOOSE_FOLDER: &str = "Ordner auswählen";

/// The primary button's word: the program's label, else the look's for what it asked.
pub fn accept(d: &Dialog) -> String {
    if let Some(l) = d.req.opts.accept_label.as_deref().filter(|l| !l.is_empty()) {
        return unmnemonic(l);
    }
    look_word(d, "Speichern")
}

/// The window's title: the program's, else (a blank one) the word Explorer and KDE title their dialogs with.
pub fn title(d: &Dialog) -> String {
    if !d.req.title.trim().is_empty() {
        return d.req.title.clone();
    }
    look_word(d, "Speichern unter")
}

/// The look's word for what the program asked; saving is said differently on the button and in the title.
fn look_word(d: &Dialog, save: &str) -> String {
    match (d.req.method, d.req.opts.directory) {
        (Method::OpenFile, true) => CHOOSE_FOLDER.into(),
        (Method::OpenFile, false) => "Öffnen".into(),
        (Method::SaveFile | Method::SaveFiles, _) => save.into(),
    }
}

/// The name field's label: the folder's in a folder dialog.
pub fn name_label(d: &Dialog) -> &'static str {
    match (d.look, d.picks_folder()) {
        (_, true) => "Ordner:",
        (RoomKind::Windows, false) => "Dateiname:",
        (RoomKind::BitsOs, false) => "Name:",
    }
}

/// The file type's label (Explorer's open dialog has its list beside the name without one).
pub fn filter_label(d: &Dialog) -> &'static str {
    match (d.look, d.req.method) {
        (RoomKind::Windows, Method::OpenFile) => "",
        (RoomKind::Windows, _) => "Dateityp:",
        (RoomKind::BitsOs, _) => "Filter:",
    }
}

/// The replace question: its title, its lines and its two answers.
pub struct ReplaceWords {
    pub title: String,
    pub lines: Vec<String>,
    pub yes: String,
    pub no: String,
}

/// The question for `name`; the old file goes to the Papierkorb, which the last line says.
pub fn replace(look: RoomKind, name: &str) -> ReplaceWords {
    let trash = "Die vorhandene Datei kommt in den Papierkorb.".to_string();
    match look {
        RoomKind::Windows => ReplaceWords {
            title: "Speichern unter bestätigen".into(),
            lines: vec![format!("„{name}“ ist bereits vorhanden."), "Möchten Sie sie ersetzen?".into(), trash],
            yes: "Ja".into(),
            no: "Nein".into(),
        },
        RoomKind::BitsOs => ReplaceWords {
            title: "Datei existiert bereits".into(),
            lines: vec![format!("Eine Datei namens „{name}“ existiert bereits."), "Möchten Sie sie überschreiben?".into(), trash],
            yes: "Überschreiben".into(),
            no: CANCEL.into(),
        },
    }
}

pub fn not_found(look: RoomKind, name: &str) -> String {
    match look {
        RoomKind::Windows => format!("„{name}“ wurde nicht gefunden. Überprüfen Sie den Dateinamen, und wiederholen Sie den Vorgang."),
        RoomKind::BitsOs => format!("„{name}“ existiert nicht."),
    }
}

/// Both looks say it alike.
pub fn not_a_folder(name: &str) -> String {
    format!("„{name}“ ist kein Ordner.")
}

pub fn is_a_folder(look: RoomKind, name: &str) -> String {
    match look {
        RoomKind::Windows => format!("„{name}“ ist ein Ordner: unter diesem Namen lässt sich nicht speichern."),
        RoomKind::BitsOs => format!("„{name}“ ist ein Ordner und kann nicht überschrieben werden."),
    }
}
