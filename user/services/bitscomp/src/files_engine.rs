//! Wave 60: the file view's engine work, each piece on a thread of its own so the view's loop never waits for a
//! disk (a slow or gone stick, a folder of many thousand names): reading a folder and opening its watch, Dieser
//! PC (the drive map, statfs of every drive, the pinned folders), the Papierkorb's list (`bits papierkorb liste`),
//! the programs that open a file, a file's properties, the free name of a new folder, a paste's bytes. Each one's
//! answer comes back as `Done` and wakes the loop.

use std::ffi::OsString;
use std::io::PipeReader;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

use bitsfiles::{Candidate, Listing, Opens, Order, Program, Room, Watch};

use crate::clip_read::{self, Limits, Why};
use crate::files_look::CardLook;
use crate::files_model::{PasteTo, PcData};
use crate::files_wire::LibProgram;
use crate::files_text as words;

pub enum Done {
    Listed(u64, bitsfiles::Result<Listing>, Option<bitsfiles::Result<Watch>>),
    Pc(bitsfiles::Result<(Room, PcData)>),
    Trash(Result<Vec<String>, String>),
    /// The programs for a file; `open`: start the default one (Enter, a double click).
    Choices(PathBuf, Result<Vec<Program>, String>, bool),
    Props(PathBuf, Result<(CardLook, bool), String>),
    FreeName(PathBuf, bitsfiles::Result<OsString>),
    /// A paste's type and its text.
    Paste(PasteTo, Result<(String, String), String>),
    /// Wave 61: an answer only the BitsOS look asks for (files_bits_proc).
    Bits(Box<crate::files_bits::BitsDone>),
    /// Wave 62: an answer only the file dialog asks for (files_dialog_proc).
    Dialog(Box<crate::files_dialog::DialogDone>),
    /// Wave 63: a picture's thumbnail (files_thumbs).
    Thumb(crate::files_thumbs::Key, Result<crate::icon_png::Argb, String>),
}

/// Runs `f` on a thread of its own; its answer goes to `tx` and wakes the loop.
pub fn spawn(tx: &Sender<Done>, wake: &crate::files_proc::Wake, name: &str, f: impl FnOnce() -> Done + Send + 'static) {
    let (tx, wake) = (tx.clone(), wake.clone());
    let started = std::thread::Builder::new().name(format!("files-{name}")).spawn(move || {
        // The view may have closed meanwhile: an answer nobody takes any more is fine to lose.
        if tx.send(f()).is_ok() {
            wake.ring();
        }
    });
    if let Err(e) = started {
        eprintln!("bitscomp files: no thread for {name}: {e}");
    }
}

/// A folder's listing, and (when `watch`) the watch on it.
pub fn list(seq: u64, dir: PathBuf, room: Room, hidden: bool, order: Order, watch: bool) -> Done {
    let l = bitsfiles::list(&dir, &room, hidden, order);
    let w = (watch && l.is_ok()).then(|| Watch::open(&dir));
    Done::Listed(seq, l, w)
}

/// The drive map as it is now, its drives with their space, the pinned folders and the volumes without a letter.
pub fn pc(home: PathBuf) -> Done {
    let built = match bitsfiles::room_map(&laufwerke::Layout::bitsos()) {
        Ok(b) => b,
        Err(e) => return Done::Pc(Err(e)),
    };
    let drives = bitsfiles::drives(&built.map);
    let skipped = built.skipped.iter().map(|s| s.to_string()).collect();
    let data = PcData { pinned: bitsfiles::pinned(&home), drives, skipped };
    Done::Pc(Ok((Room::Windows(built.map), data)))
}

/// The Papierkorb's entries, as `bits papierkorb liste` writes them.
pub fn trash() -> Done {
    let bits = crate::assist_views::BITS;
    Done::Trash(match std::process::Command::new(bits).args(["papierkorb", "liste"]).stdin(std::process::Stdio::null()).output() {
        Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect()),
        Ok(o) => Err(format!("Den Papierkorb kann BitsOS gerade nicht zeigen: {} ({})", String::from_utf8_lossy(&o.stderr).trim(), o.status)),
        Err(e) => Err(format!("Den Papierkorb kann BitsOS gerade nicht zeigen ({bits}: {e}).")),
    })
}

/// The programs of the library (`programs`, as bitscomp sent them) that open `path`, by its type and the
/// person's mimeapps.list (Georg 28.11.: from the library alone); a Windows program gets its Windows path in
/// `room`. What could not be used is a line on stderr each (the journal).
pub fn choices(path: PathBuf, open: bool, programs: Vec<LibProgram>, room: Room) -> Done {
    let all: Vec<Candidate> = programs.into_iter().filter_map(candidate).collect();
    let windows = room.location(&path).windows;
    let r = bitsfiles::Sources::of_env().and_then(|s| bitsfiles::choices(&path, windows.as_ref().map(|w| w.as_deref()), &all, &s)).map_err(|e| e.to_string());
    if let Ok(c) = &r {
        for n in &c.notes {
            eprintln!("bitscomp files: Öffnen mit {}: {n}", path.display());
        }
    }
    Done::Choices(path, r.map(|c| c.programs), open)
}

/// A library program as the engine weighs it: a Windows one by its command, another by its `.desktop` Exec; one
/// with neither (a package's manifest program) opens no file.
fn candidate(p: LibProgram) -> Option<Candidate> {
    let opens = match p.file_exec {
        _ if p.windows => Opens::Windows(p.argv),
        Some(x) => Opens::Exec { head: x.head, line: x.line, icon: x.icon, location: x.location },
        None => return None,
    };
    Some(Candidate { id: p.id, name: p.name, desktop_ids: p.desktop_ids, mime_types: p.mime_types, opens })
}

/// The properties of `path` as the panel shows them; true: a folder (its size is counted by a job).
pub fn props(path: PathBuf, room: Room) -> Done {
    Done::Props(path.clone(), bitsfiles::properties(&path, &room).map_err(|e| e.to_string()).map(|p| {
        let e = &p.entry;
        let place = match &p.location.windows {
            Some(Ok(w)) => w.clone(),
            _ => p.location.linux.display().to_string(),
        };
        let mut rows = vec![("Typ".to_string(), e.label.clone()), ("Ort".into(), place)];
        rows.push(("Größe".into(), if e.folder_like() { "wird gezählt …".into() } else { format!("{} ({} Bytes)", words::size(e.size), words::count(e.size as usize)) }));
        if let Some(to) = &p.link_to {
            rows.push(("Ziel".into(), to.display().to_string()));
        }
        rows.push(("Erstellt".into(), p.created.map_or_else(|| "nicht bekannt".into(), words::date)));
        rows.push(("Geändert".into(), words::date(p.modified)));
        rows.push(("Letzter Zugriff".into(), words::date(p.accessed)));
        let card = CardLook { icon: crate::files_model_look::icon_of(e), title: e.name.shown.clone(), sub: e.label.clone(), rows };
        (card, e.kind == bitsfiles::EntryKind::Folder)
    }))
}

pub fn free_name(dir: PathBuf) -> Done {
    let r = bitsfiles::Mounts::read().and_then(|m| bitsfiles::free_name(&dir, words::NEW_FOLDER, &m));
    Done::FreeName(dir, r)
}

/// Reads a paste from the pipe the offering program writes into, as bitscomp reads its own fields' (clip_read:
/// an owner that stops giving or never ends is told in a line): a field takes the first line, a folder the list.
pub fn paste(to: PasteTo, mime: String, r: PipeReader) -> Done {
    let lim = match to {
        PasteTo::Field => Limits::LINE,
        PasteTo::Folder(_) => Limits::FILES,
    };
    let text = clip_read::read(r, lim).map_err(|w| match w {
        Why::Empty => "In der Zwischenablage liegt nichts, das sich hier einfügen lässt.".to_string(),
        Why::Slow => "Das Programm, dem die Zwischenablage gehört, gibt ihren Inhalt nicht heraus.".into(),
        Why::TooLong => "Der Text in der Zwischenablage ist für dieses Feld zu lang.".into(),
        Why::Failed => "Die Zwischenablage ließ sich nicht lesen.".into(),
    });
    Done::Paste(to, text.map(|t| (mime, t)))
}

#[cfg(test)]
#[path = "files_engine_tests.rs"]
mod tests;
