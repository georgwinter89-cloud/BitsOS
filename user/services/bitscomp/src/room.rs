//! Windows rooms (plan/spec/windows-raeume.md wave 53): every workspace has a kind, a BitsOS room (as before) or a
//! Windows room. The kind lives beside the name in `Desk` (one entry per workspace, as `names` and `parked`), not in
//! the layout's `Workspace`, which swaps in and out of `App::ws`. Every workspace is made and removed through
//! `room_push` and `room_take`, so the three lists never part.

use smithay::input::keyboard::Keysym;

use crate::state::App;
use crate::wm::Action;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoomKind {
    #[default]
    BitsOs,
    Windows,
}

impl RoomKind {
    /// The word in the session file and in `ctl ws`.
    pub fn word(self) -> &'static str {
        match self {
            RoomKind::BitsOs => "bitsos",
            RoomKind::Windows => "windows",
        }
    }

    pub fn of_word(w: &str) -> Option<RoomKind> {
        [RoomKind::BitsOs, RoomKind::Windows].into_iter().find(|k| k.word() == w)
    }

    /// A new workspace's name, numbered from the desk's one counter so names stay unique across both kinds.
    pub fn name(self, n: usize) -> String {
        match self {
            RoomKind::BitsOs => crate::desk::name(n),
            RoomKind::Windows => format!("Windows-Raum {n}"),
        }
    }
}

/// The keys a room's kind takes for itself (answer 4 of 25.11.): Alt+F4 closes the focused window in a Windows room,
/// asked as its close button asks (xdg_toplevel.close, WM_DELETE_WINDOW). Everything else, Alt+Enter too, is not a
/// kind's own key: Alt+Enter goes to the program in both kinds (bitscomp has no Alt+Enter binding).
pub fn key(kind: RoomKind, alt: bool, ctrl: bool, logo: bool, sym: Keysym) -> Option<Action> {
    (kind == RoomKind::Windows && alt && !ctrl && !logo && sym == Keysym::F4).then_some(Action::Close)
}

/// A file Wine starts (`.exe`, `.msi`; any case, as Windows reads them): an absolute Linux path only, by the drive
/// map's one rule (laufwerke). A drive path (`D:\setup.exe`) goes to the file view, which knows the letters.
pub fn windows_file(path: &str) -> bool {
    laufwerke::windows_kind(path.trim()).is_ok()
}

/// Win+E opens the file view in every room, in the room's look: at "Dieser PC" in a Windows room, as on Windows
/// (wave 60), at the person's folder in a BitsOS room (wave 61, as KDE's Meta+E opens Dolphin).
pub fn opens_files(alt: bool, ctrl: bool, logo: bool, shift: bool, sym: Keysym) -> bool {
    logo && !alt && !ctrl && !shift && matches!(sym, Keysym::e | Keysym::E)
}

/// A Windows drive path as the address bar takes it (`D:`, `D:\`, `D:\Bilder`).
pub fn drive_path(text: &str) -> bool {
    let b = text.trim().as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'\\')
}

/// An absolute Linux path typed in the address bar is a place for the file view, in either room's look (a Windows
/// program's path is Wine's, `windows_file`).
pub fn files_place(text: &str) -> bool {
    text.trim().starts_with('/') && !windows_file(text)
}

/// What starts a Windows file: bitsrun's Windows mode (it picks Wine's command for the extension).
pub fn windows_argv(path: &str) -> Vec<String> {
    vec![crate::library::BITSRUN.into(), "--windows".into(), path.trim().into()]
}

/// Whether a restored session starts `argv` again: not a Windows file opened by its path (`windows_argv`). It is
/// often an installer (a setup.exe, every .msi), which a restore would run again unasked; whether a program's .exe
/// should come back is Georg's to say.
pub fn restartable(argv: &[String]) -> bool {
    // Wave 62: a file dialog answers one request of a program that is gone after a restart.
    // FP-1: a program window opens for its program's line only; the program itself comes back by its own entry.
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let program_window = crate::page_start::is_page_argv(&refs).is_some_and(|a| a == crate::pwin::WORD);
    !matches!(argv, [run, mode, ..] if run == crate::library::BITSRUN && mode == "--windows") && !crate::files_dialog_desk::is_dialog_argv(argv) && !program_window
}

impl App {
    /// Workspace `i`'s kind (`i` < `ws_count`).
    pub fn room_kind(&self, i: usize) -> RoomKind {
        self.desk.kinds[i]
    }

    /// The shown workspace's kind.
    pub fn room(&self) -> RoomKind {
        self.room_kind(self.desk.active)
    }

    /// A workspace after the others (not shown yet): its name, kind and empty parked slot; its index.
    pub fn room_push(&mut self, name: String, kind: RoomKind) -> usize {
        self.desk.names.push(name);
        self.desk.kinds.push(kind);
        self.desk.parked.push(Default::default());
        self.desk.names.len() - 1
    }

    /// A new workspace of `kind`, named from the counter.
    pub fn room_push_new(&mut self, kind: RoomKind) -> usize {
        let name = kind.name(self.desk.next_no);
        self.desk.next_no += 1;
        self.room_push(name, kind)
    }

    /// The workspace that holds window `w` (the shown one or a parked one).
    pub fn room_holding(&self, w: &crate::win::Window) -> Option<usize> {
        if self.ws.all_windows().any(|x| x == w) {
            return Some(self.desk.active);
        }
        self.desk.parked.iter().position(|ws| ws.all_windows().any(|x| x == w))
    }

    /// Takes parked workspace `i` out of the lists; programs started from it whose window has not come go to
    /// `to` (the workspace its windows go to, as numbered before the removal), later indices shift down.
    pub fn room_take(&mut self, i: usize, to: usize) -> crate::layout::Workspace<crate::win::Window> {
        self.desk.names.remove(i);
        self.desk.kinds.remove(i);
        if self.desk.active > i {
            self.desk.active -= 1;
        }
        for p in &mut self.pending_open {
            p.room = crate::room_place::shifted(p.room, i, to);
        }
        for r in &mut self.restoring {
            r.ws = crate::room_place::shifted(r.ws, i, to);
        }
        self.desk.parked.remove(i)
    }
}

#[cfg(test)]
#[path = "room_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "room_keys_tests.rs"]
mod keys_tests;
