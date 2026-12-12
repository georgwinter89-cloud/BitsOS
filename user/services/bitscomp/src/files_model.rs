//! Wave 60: the file view's state in its own process: where it is (Dieser PC, Start, a folder, the Papierkorb)
//! and its history, the listing and how it is sorted, filtered and shown, the selection, the fields, the menus,
//! the jobs' windows. Every key, click and engine answer changes it here and may ask for engine work (`Cmd`); the
//! process (files_proc) runs those, the look (files_model_look) is what goes to the compositor. Nothing here
//! touches a disk, so all of it is host-tested as it is.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Instant;

use bitsfiles::{By, Choice, DriveInfo, Entry, Op, Order, Pinned, Program, Room};

use crate::files_field::Field;
use crate::files_jobs::JobView;
use crate::files_look::{Hit, Mode};
use crate::files_select::Sel;
use crate::files_text as words;
use crate::files_wire::Geo;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Pc,
    /// Windows 11's "Start": the pinned folders.
    Start,
    Folder(PathBuf),
    Trash,
}

/// What a file goes to the clipboard as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clip {
    Files { cut: bool, paths: Vec<PathBuf> },
    Text(String),
}

/// Where a paste goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasteTo {
    /// The clipboard's files into this folder.
    Folder(PathBuf),
    /// Its text into the field being edited.
    Field,
}

/// Engine work the view asks for; the process runs it off the view's thread and answers.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    List(PathBuf),
    Pc,
    Trash,
    /// Job `id` runs `op`.
    Job(u64, Op),
    /// "Neu" > "Ordner" in this folder: the engine finds Windows' free name ("Neuer Ordner (2)").
    NewFolder(PathBuf),
    /// A program with its file (the compositor starts it in this window's room).
    Open(Vec<OsString>),
    /// A file with its default program.
    OpenFile(PathBuf),
    /// A folder in a file view window of its own.
    OpenWindow(PathBuf),
    Choices(PathBuf),
    Props(PathBuf),
    Clip(Clip),
    Paste(PasteTo),
    Answer(u64, Choice, bool),
    Pause(u64),
    Resume(u64),
    Cancel(u64),
    Title(String),
    /// Wave 61: work only the BitsOS look asks for (files_bits_proc runs it).
    Bits(crate::files_bits::BitsCmd),
    /// Wave 62: work only the file dialog asks for (files_dialog_proc runs it).
    Dialog(crate::files_dialog::DialogCmd),
}

/// Dieser PC's data.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PcData {
    pub pinned: Vec<Pinned>,
    pub drives: Vec<DriveInfo>,
    /// Volumes that got no letter, one line each.
    pub skipped: Vec<String>,
}

/// A press of a mouse button and what it may become.
#[derive(Clone, Debug, PartialEq)]
pub enum Press {
    /// On item (the shown index): a click, or a drag once it moves; `defer`: the press on a selected item of
    /// several, which selects it alone only on release (so the drag takes them all).
    Item { at: (f32, f32), item: usize, defer: bool, dragging: bool },
    /// On the empty area: the frame from `at`, with the selection it began with.
    Frame { at: (f32, f32), base: std::collections::BTreeSet<OsString>, ctrl: bool, moved: bool },
    /// Anywhere else: acts on release over the same part.
    Part(Hit),
}

/// Which field has the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    List,
    Search,
    Address,
    Rename,
    /// Wave 62: the file dialog's name field.
    Name,
    /// Wave 63: "Anderes Programm wählen …"'s search field (files_pick).
    Pick,
}

pub struct View {
    pub room: Room,
    pub home: PathBuf,
    pub geo: Option<Geo>,
    pub size: (i32, i32),
    pub place: Place,
    pub back: Vec<Place>,
    pub fwd: Vec<Place>,
    pub mode: Mode,
    pub order: Order,
    pub show_hidden: bool,
    pub pane: bool,
    pub entries: Vec<Entry>,
    /// The listing in flight is this one (an answer for an older one is dropped).
    pub seq: u64,
    pub loading: bool,
    pub error: Option<String>,
    pub hidden_count: usize,
    pub pc: PcData,
    pub pc_sel: Option<Hit>,
    pub trash: Option<Result<Vec<String>, String>>,
    pub search: Field,
    pub focus: Focus,
    pub address: Option<Field>,
    pub rename: Option<(OsString, Field)>,
    pub sel: Sel,
    pub scroll: f32,
    pub menu: Option<crate::files_menu::Menu>,
    pub choices: Option<(PathBuf, Result<Vec<Program>, String>)>,
    /// The program library's programs as bitscomp sent them (files_programs).
    pub programs: Vec<crate::files_wire::LibProgram>,
    pub props: Option<crate::files_look::CardLook>,
    /// What this window put on the clipboard (cut items are drawn faded).
    pub clip: Option<Clip>,
    /// The clipboard holds files to paste.
    pub can_paste: bool,
    pub jobs: Vec<JobView>,
    pub next_job: u64,
    pub note: Option<String>,
    pub hover: Option<Hit>,
    pub pointer: (f32, f32),
    /// The modifiers held at the last pointer move (a drag's copy or move).
    pub drag_mods: crate::files_input::Mods,
    pub press: Option<Press>,
    /// The last left press (part, event time, place): a second one soon on the same part is a double click.
    pub last_click: Option<(Hit, std::time::Duration, (f32, f32))>,
    /// Typed letters that jump to a name, and the event time of the last.
    pub typed: (String, Option<std::time::Duration>),
    /// Select this name once the listing has it (a new folder, a renamed or pasted item).
    pub want: Vec<OsString>,
    /// The new folder's name: renamed (F2) as soon as the listing shows it, as Explorer does.
    pub rename_new: Option<OsString>,
    /// Wave 61: the BitsOS look's own state; None: the Windows look (one view, two looks: files_bits).
    pub bits: Option<Box<crate::files_bits::Bits>>,
    /// Wave 62: the program's file dialog this view is (files_dialog); None: the file view.
    pub dialog: Option<Box<crate::files_dialog::Dialog>>,
    /// Wave 63: "Anderes Programm wählen …" while it is open (files_pick).
    pub pick: Option<crate::files_pick::Pick>,
    /// Wave 63: the JPEG thumbnails (files_thumbs).
    pub thumbs: crate::files_thumbs::Thumbs,
}

impl View {
    pub fn new(room: Room, home: PathBuf) -> View {
        View {
            room,
            home,
            geo: None,
            size: (0, 0),
            place: Place::Pc,
            back: Vec::new(),
            fwd: Vec::new(),
            mode: Mode::Details,
            order: Order { by: By::Name, descending: false },
            show_hidden: false,
            pane: false,
            entries: Vec::new(),
            seq: 0,
            loading: false,
            error: None,
            hidden_count: 0,
            pc: PcData::default(),
            pc_sel: None,
            trash: None,
            search: Field::default(),
            focus: Focus::List,
            address: None,
            rename: None,
            sel: Sel::default(),
            scroll: 0.0,
            menu: None,
            choices: None,
            programs: Vec::new(),
            props: None,
            clip: None,
            can_paste: false,
            jobs: Vec::new(),
            next_job: 1,
            note: None,
            hover: None,
            pointer: (0.0, 0.0),
            drag_mods: Default::default(),
            press: None,
            last_click: None,
            typed: (String::new(), None),
            want: Vec::new(),
            rename_new: None,
            bits: None,
            dialog: None,
            pick: None,
            thumbs: Default::default(),
        }
    }

    /// The listing's items as shown: the search filters them by name as it is typed; a file dialog shows only
    /// what its filter lets through (files_dialog::Dialog::shows).
    pub fn shown(&self) -> Vec<&Entry> {
        let q = self.search.text().trim().to_lowercase();
        let d = self.dialog.as_deref();
        self.entries.iter().filter(|e| q.is_empty() || e.name.shown.to_lowercase().contains(&q)).filter(|e| d.is_none_or(|d| d.shows(e))).collect()
    }

    pub fn names(&self) -> Vec<&OsStr> {
        self.shown().into_iter().map(|e| e.name.raw.as_os_str()).collect()
    }

    /// `f` on the selection with the names shown (copied first: the selection is part of the view they come from).
    pub fn with_sel<T>(&mut self, f: impl FnOnce(&mut Sel, &[&OsStr]) -> T) -> T {
        let names: Vec<OsString> = self.names().into_iter().map(OsStr::to_os_string).collect();
        let refs: Vec<&OsStr> = names.iter().map(OsString::as_os_str).collect();
        f(&mut self.sel, &refs)
    }

    pub fn selected(&self) -> Vec<&Entry> {
        self.shown().into_iter().filter(|e| self.sel.has(&e.name.raw)).collect()
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected().into_iter().map(|e| e.path.clone()).collect()
    }

    pub fn folder(&self) -> Option<&Path> {
        match &self.place {
            Place::Folder(p) => Some(p),
            _ => None,
        }
    }

    /// The Windows form of a path (`D:\Bilder`), else its Linux path.
    pub fn shown_path(&self, p: &Path) -> String {
        match self.room.location(p).windows {
            Some(Ok(w)) => w,
            _ => p.display().to_string(),
        }
    }

    /// The drive a path lies on (`D:`'s letter and its info), the deepest root that holds it.
    pub fn drive_of(&self, p: &Path) -> Option<&DriveInfo> {
        self.pc.drives.iter().filter(|d| p.starts_with(&d.root)).max_by_key(|d| d.root.components().count())
    }

    /// A place's name: `Dieser PC`, `Daten (D:)` for a drive's root, else the folder's own name.
    pub fn place_name(&self, p: &Place) -> String {
        match p {
            Place::Pc => words::PC.into(),
            Place::Start => words::START.into(),
            Place::Trash => words::TRASH.into(),
            Place::Folder(path) => match self.pc.drives.iter().find(|d| d.root == *path) {
                Some(d) => words::drive_name(&d.name, d.letter.as_char()),
                None => bitsfiles::shown_file(path),
            },
        }
    }

    /// Goes to `p`: the history keeps where it was (`Zurück`), the forward list ends.
    pub fn go(&mut self, p: Place) -> Vec<Cmd> {
        if p == self.place {
            return self.refresh();
        }
        let from = std::mem::replace(&mut self.place, p);
        self.back.push(from);
        self.fwd.clear();
        self.enter()
    }

    pub fn go_back(&mut self) -> Vec<Cmd> {
        let Some(p) = self.back.pop() else { return Vec::new() };
        let from = std::mem::replace(&mut self.place, p);
        self.fwd.push(from);
        self.enter()
    }

    pub fn go_forward(&mut self) -> Vec<Cmd> {
        let Some(p) = self.fwd.pop() else { return Vec::new() };
        let from = std::mem::replace(&mut self.place, p);
        self.back.push(from);
        self.enter()
    }

    /// One level up: a drive's root goes to Dieser PC, a folder to the one that holds it; Start and the
    /// Papierkorb to Dieser PC.
    pub fn parent(&self) -> Option<Place> {
        match &self.place {
            Place::Pc => None,
            Place::Start | Place::Trash => Some(Place::Pc),
            Place::Folder(p) if self.pc.drives.iter().any(|d| d.root == *p) => Some(Place::Pc),
            Place::Folder(p) => p.parent().map(|q| Place::Folder(q.to_path_buf())),
        }
    }

    pub fn go_up(&mut self) -> Vec<Cmd> {
        match self.parent() {
            Some(p) => {
                // The folder left stays selected in its parent, as Explorer does.
                if let Some(n) = self.folder().and_then(Path::file_name) {
                    self.want = vec![n.to_os_string()];
                }
                self.go(p)
            }
            None => Vec::new(),
        }
    }

    /// A new place: everything of the old one ends, the engine reads the new one.
    fn enter(&mut self) -> Vec<Cmd> {
        self.entries.clear();
        self.error = None;
        self.sel = Sel::default();
        self.scroll = 0.0;
        self.search = Field::default();
        self.rename = None;
        self.address = None;
        self.menu = None;
        self.pc_sel = None;
        self.focus = Focus::List;
        let mut out = self.read();
        out.push(Cmd::Title(self.place_name(&self.place.clone())));
        out
    }

    /// The engine reads the place again (F5, a change the watch saw); the selection stays.
    pub fn refresh(&mut self) -> Vec<Cmd> {
        self.read()
    }

    fn read(&mut self) -> Vec<Cmd> {
        self.seq += 1;
        match &self.place {
            Place::Pc | Place::Start => vec![Cmd::Pc],
            Place::Trash => vec![Cmd::Trash],
            Place::Folder(p) => {
                self.loading = true;
                vec![Cmd::List(p.clone())]
            }
        }
    }

    /// The engine's listing of generation `seq`. A path that names a file (a drive path typed in bitscomp's
    /// address bar) shows its folder with it selected and opens it, as Windows' "Ausführen" does.
    pub fn listed(&mut self, seq: u64, r: bitsfiles::Result<bitsfiles::Listing>) -> Vec<Cmd> {
        if seq != self.seq {
            return Vec::new();
        }
        if let (Err(e), Place::Folder(p)) = (&r, &self.place)
            && e.is_not_dir()
            && let (Some(dir), Some(name)) = (p.parent().map(Path::to_path_buf), p.file_name().map(OsStr::to_os_string))
        {
            let file = p.clone();
            self.place = Place::Folder(dir);
            self.want = vec![name];
            let mut out = self.read();
            out.push(Cmd::OpenFile(file));
            return out;
        }
        self.loading = false;
        match r {
            Ok(l) => {
                self.entries = l.entries;
                self.hidden_count = l.hidden;
                self.error = None;
                if !l.unreadable.is_empty() {
                    let names: Vec<String> = l.unreadable.iter().map(|(n, e)| format!("„{}“: {}", n.shown, e.kind)).collect();
                    self.note = Some(format!("Nicht alles ließ sich lesen: {}", names.join("; ")));
                }
            }
            Err(e) => {
                self.entries.clear();
                // The open folder's own error: the place is named by the address line already.
                self.error = Some(e.kind.to_string());
            }
        }
        let want = std::mem::take(&mut self.want);
        let found = self.with_sel(|sel, names| {
            let found: Vec<&OsStr> = want.iter().map(OsString::as_os_str).filter(|w| names.contains(w)).collect();
            if found.is_empty() {
                sel.keep_only(names);
            } else {
                *sel = Sel::default();
                for (i, w) in found.iter().enumerate() {
                    if i == 0 {
                        sel.only(w);
                    } else {
                        sel.set.insert(w.to_os_string());
                    }
                }
            }
            !found.is_empty()
        });
        if found {
            self.reveal_focus();
        } else {
            self.want = want;
        }
        if let Some(n) = self.rename_new.clone()
            && self.names().contains(&n.as_os_str())
        {
            self.rename_new = None;
            self.sel.only(&n);
            self.begin_rename();
        }
        Vec::new()
    }

    /// Dieser PC's data as read now (the drives also name the places of every folder's crumbs), with the drive
    /// map's room. Only the Windows look takes that room: a BitsOS room's view keeps `Room::BitsOs`, whose kind its
    /// copies and sorting carry (a copy into its own folder refused as cp refuses it, folders first as in Dolphin).
    pub fn pc_read(&mut self, room: Room, data: PcData) {
        if self.bits.is_none() {
            self.room = room;
        }
        self.pc = data;
    }

    pub fn trash_read(&mut self, r: Result<Vec<String>, String>) {
        self.trash = Some(r);
    }

    /// The Papierkorb place's lines in both looks: `bits papierkorb liste`'s lines as they are (each names who
    /// removed the entry, Georg 28.11.), or what stands instead of them.
    pub fn trash_lines(&self) -> Vec<String> {
        match &self.trash {
            None => vec!["Wird gelesen …".to_string()],
            Some(Ok(l)) if l.is_empty() => vec!["Der Papierkorb ist leer.".to_string()],
            Some(Ok(l)) => l.clone(),
            Some(Err(e)) => vec![e.clone()],
        }
    }

    /// Keeps the focused item on screen.
    pub fn reveal_focus(&mut self) {
        let Some(f) = self.sel.focus.clone() else { return };
        let names = self.names();
        let Some(i) = names.iter().position(|n| *n == f.as_os_str()) else { return };
        let total = names.len();
        if let Some(grid) = self.grid() {
            self.scroll = grid.reveal(i, self.scroll, total);
        }
    }

    /// The items' grid at the window's size (None before the compositor told the drawing numbers).
    pub fn grid(&self) -> Option<crate::files_layout_body::Grid> {
        if self.bits.is_some() {
            return self.bits_grid();
        }
        let m = crate::files_layout::Metrics::new(self.geo.as_ref()?);
        let (w, h) = crate::files_layout::design_size(self.size, &m);
        Some(crate::files_layout_body::Grid::of(self.mode, crate::files_layout::main_rect(w, h, self.pane)))
    }

    /// The scroll moved by `rows` rows (the wheel: three a notch, as Explorer).
    pub fn wheel(&mut self, rows: f32) {
        if self.pick.is_some() {
            return self.pick_wheel(rows);
        }
        let total = self.shown().len();
        if let Some(g) = self.grid() {
            self.scroll = (self.scroll + rows * g.wheel_step()).clamp(0.0, g.max_scroll(total));
        }
    }

    /// The text of the address line in edit mode: the Windows path (or the place's name).
    pub fn address_text(&self) -> String {
        match &self.place {
            Place::Folder(p) => self.shown_path(p),
            p => self.place_name(p),
        }
    }

    /// Enter in the address line: a place's name, a Windows path (`D:\Bilder`) or a Linux one (`/data/Bilder`).
    pub fn address_go(&mut self, text: &str) -> Vec<Cmd> {
        let t = text.trim();
        for p in [Place::Pc, Place::Start, Place::Trash] {
            if t.eq_ignore_ascii_case(&self.place_name(&p)) {
                self.address = None;
                return self.go(p);
            }
        }
        match self.room.address(t) {
            Ok(path) => {
                self.address = None;
                self.focus = Focus::List;
                self.go(Place::Folder(path))
            }
            Err(e) => {
                self.note = Some(format!("„{t}“ ist kein Ort, den die Dateiansicht öffnen kann: {e}"));
                Vec::new()
            }
        }
    }

    /// Enter in the desktop's address bar while this view is shown (Georg 28.11.): the view goes there as Enter
    /// in its own address line takes it (Zurück leads back; a text that names no place keeps the place and says
    /// why; the BitsOS look takes no drive letter).
    pub fn address_moved(&mut self, text: &str) -> Vec<Cmd> {
        if self.bits.is_some() { self.complete_go(text) } else { self.address_go(text) }
    }

    /// A drive's or folder's path a start was given (argv): `pc`, a Windows path or a Linux path.
    pub fn start_at(&mut self, start: &str) -> Vec<Cmd> {
        let t = start.trim();
        if t.is_empty() || t == crate::files_proc::PC_WORD {
            self.place = Place::Pc;
            return self.enter();
        }
        match self.room.address(t) {
            Ok(path) => {
                self.place = Place::Folder(path);
                self.enter()
            }
            Err(e) => {
                self.note = Some(format!("„{t}“ ist kein Ort, den die Dateiansicht öffnen kann: {e}"));
                self.place = Place::Pc;
                self.enter()
            }
        }
    }

    /// Opens what is selected: a folder alone is entered; files start with their default program, every folder
    /// of several opens in a window of its own (Explorer's "Öffnen" on a selection).
    pub fn open_selected(&mut self) -> Vec<Cmd> {
        if self.dialog.is_some() {
            return self.dialog_take();
        }
        let sel: Vec<Entry> = self.selected().into_iter().cloned().collect();
        if let [one] = sel.as_slice()
            && one.folder_like()
        {
            return self.go(Place::Folder(one.path.clone()));
        }
        sel.iter().map(|e| if e.folder_like() { Cmd::OpenWindow(e.path.clone()) } else { Cmd::OpenFile(e.path.clone()) }).collect()
    }

    /// Strg+Umschalt+N, "Neu" > "Ordner": the engine finds the free name first (`new_folder_named`).
    pub fn new_folder(&mut self) -> Vec<Cmd> {
        self.folder().map(|d| vec![Cmd::NewFolder(d.to_path_buf())]).unwrap_or_default()
    }

    /// The new folder named `name` in `dir`; F2 on it once it is listed.
    pub fn new_folder_named(&mut self, dir: PathBuf, name: OsString) -> Vec<Cmd> {
        self.rename_new = Some(name.clone());
        self.start_job(Op::NewFolder { dir, name })
    }

    /// F2: the focused (or only selected) item's name becomes a field, the name without its extension selected.
    pub fn begin_rename(&mut self) {
        let sel = self.selected();
        let Some(e) = (if sel.len() == 1 { Some(sel[0]) } else { None }) else { return };
        if !e.name.is_text {
            self.note = Some("Der Name ist kein gültiger Text und lässt sich hier nicht umbenennen.".into());
            return;
        }
        let shown = e.name.shown.clone();
        let stem = match shown.rfind('.') {
            Some(i) if i > 0 && !e.folder_like() => shown[..i].chars().count(),
            _ => shown.chars().count(),
        };
        self.rename = Some((e.name.raw.clone(), Field::selecting(&shown, 0, stem)));
        self.focus = Focus::Rename;
        self.reveal_focus();
    }

    /// Enter in the rename field: the job renames; the same name changes nothing.
    pub fn commit_rename(&mut self) -> Vec<Cmd> {
        let Some((old, f)) = self.rename.take() else { return Vec::new() };
        self.focus = Focus::List;
        let new = f.text().trim().to_string();
        let Some(dir) = self.folder().map(Path::to_path_buf) else { return Vec::new() };
        if new.is_empty() || OsStr::new(&new) == old {
            return Vec::new();
        }
        self.want = vec![OsString::from(&new)];
        self.start_job(Op::Rename { path: dir.join(&old), name: OsString::from(new) })
    }

    pub fn start_job(&mut self, op: Op) -> Vec<Cmd> {
        let id = self.next_job;
        self.next_job += 1;
        self.jobs.push(JobView::new(id, &op, Instant::now()));
        vec![Cmd::Job(id, op)]
    }

    /// Delete: into the Papierkorb (Entf, the menu, the tool).
    pub fn delete_selected(&mut self) -> Vec<Cmd> {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return Vec::new();
        }
        self.start_job(Op::Delete { paths })
    }

    pub fn copy_selected(&mut self, cut: bool) -> Vec<Cmd> {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return Vec::new();
        }
        let c = Clip::Files { cut, paths };
        self.clip = Some(c.clone());
        vec![Cmd::Clip(c)]
    }

    /// "Pfad kopieren" (Strg+Umschalt+C): each selected path in quotes, one per line, as Windows writes them; the
    /// open folder's own when nothing is selected.
    pub fn copy_path(&mut self) -> Vec<Cmd> {
        let mut paths = self.selected_paths();
        if paths.is_empty()
            && let Some(f) = self.folder()
        {
            paths.push(f.to_path_buf());
        }
        if paths.is_empty() {
            return Vec::new();
        }
        let text = paths.iter().map(|p| format!("\"{}\"", self.shown_path(p))).collect::<Vec<_>>().join("\r\n");
        vec![Cmd::Clip(Clip::Text(text))]
    }

    pub fn paste(&mut self) -> Vec<Cmd> {
        match self.folder() {
            Some(f) if self.can_paste => vec![Cmd::Paste(PasteTo::Folder(f.to_path_buf()))],
            _ => Vec::new(),
        }
    }

    /// The clipboard's files came: copied (or moved, when they were cut) into `to`.
    pub fn pasted(&mut self, to: PathBuf, cut: bool, paths: Vec<PathBuf>) -> Vec<Cmd> {
        if paths.is_empty() {
            return Vec::new();
        }
        self.want = paths.iter().filter_map(|p| p.file_name().map(OsStr::to_os_string)).collect();
        if cut {
            self.clip = None;
            self.start_job(Op::Move { sources: paths, to })
        } else {
            self.start_job(Op::Copy { sources: paths, to, room: self.room.kind() })
        }
    }

    /// Pasted text goes into the field being edited (its first line: a path or a name has no line breaks).
    pub fn paste_text(&mut self, text: &str) {
        let line = text.lines().next().unwrap_or("");
        if let Some(f) = self.field() {
            f.insert(line);
        }
        if self.focus == Focus::Pick {
            self.pick_filtered();
        }
    }

    pub fn sort_by(&mut self, by: By) {
        if self.order.by == by {
            self.order.descending = !self.order.descending;
        } else {
            self.order = Order { by, descending: false };
        }
        bitsfiles::sort(&mut self.entries, self.order, self.room.kind());
    }

    pub fn set_order(&mut self, o: Order) {
        self.order = o;
        bitsfiles::sort(&mut self.entries, self.order, self.room.kind());
    }

    pub fn set_mode(&mut self, m: Mode) {
        self.mode = m;
        self.scroll = 0.0;
        self.reveal_focus();
    }

    pub fn toggle_hidden(&mut self) -> Vec<Cmd> {
        self.show_hidden = !self.show_hidden;
        self.refresh()
    }
}

#[cfg(test)]
#[path = "files_model_tests.rs"]
mod tests;
