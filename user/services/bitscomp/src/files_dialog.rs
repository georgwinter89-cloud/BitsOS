//! Wave 62: the file view as a program's file dialog (xdg-desktop-portal's FileChooser, plan/CONTRACTS.md 6d). The
//! portal's request comes to the dialog's own process (the file view's, `bitscomp page dateien [bitsos] dialog`)
//! over its link to bitscomp; the dialog is that view with a foot (the name, the file type, the choices, the two
//! buttons) and answers once: the chosen `file://` URIs with the choices and the filter, or a cancel. Every way the
//! view would open something ends here instead (`open_selected`, `gate`): a file is chosen, a folder entered,
//! nothing ever starts a program. Nothing here touches a disk; what must be looked at (does the name exist, the
//! MIME database) is engine work the process runs (`DialogCmd`).

use std::path::{Path, PathBuf};

use crate::files_field::Field;
use crate::files_model::{Cmd, Focus, Place, View};
use crate::room::RoomKind;
use crate::{wire_enum, wire_struct};

// The portal's request as the portal link takes it (portal_ask, CONTRACTS section 8): one set of types for both
// ends, crossing to the dialog's process as they are.
pub use crate::portal_ask::{Choice, Filter, Method, Opts};
wire_enum!(Method { OpenFile, SaveFile, SaveFiles });
wire_struct!(Filter { name, rules });
wire_struct!(Choice { id, label, options, initial });
wire_struct!(Opts { accept_label, modal, multiple, directory, filters, current_filter, choices, current_name, current_folder, current_file, files });

/// A filter's rule kinds (`(u, s)`): a glob, case-sensitive as the portal says, or a MIME type.
pub const GLOB: u32 = 0;
pub const MIME: u32 = 1;

/// The request the dialog's process gets: the portal link's id, the method, the title, the options, and who asked
/// (the program window's app id): the key of the last folder it used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: u64,
    pub method: Method,
    pub title: String,
    pub opts: Opts,
    pub program: String,
}
wire_struct!(Request { id, method, title, opts, program });

/// What the person chose: the paths (bitscomp's portal link makes the `file://` URIs, CONTRACTS section 8), the
/// choices and the filter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub paths: Vec<PathBuf>,
    pub choices: Vec<(String, String)>,
    pub current_filter: Option<Filter>,
}
wire_struct!(Chosen { paths, choices, current_filter });

/// The answer to request `id`: a choice, or (None) a cancel. A dialog never ends in another way by itself; the
/// compositor says when its process went without answering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub id: u64,
    pub chosen: Option<Chosen>,
}
wire_struct!(Answer { id, chosen });

/// A check box's two values, as the portal names them.
pub const ON: &str = "true";
pub const OFF: &str = "false";

/// Engine work only the dialog asks for (files_dialog_proc runs it).
#[derive(Clone, Debug, PartialEq)]
pub enum DialogCmd {
    /// What each path is (a folder, a file, nothing): the name typed, or the names SaveFiles will write.
    Check(Vec<PathBuf>, Purpose),
    /// The MIME database, for filters that name types.
    Types,
    /// The answer goes to bitscomp, and the process ends with it.
    Send(Answer),
}

/// Why paths are looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The name field's text.
    Typed,
    /// SaveFiles' names in the folder chosen.
    Targets,
}

/// What a checked path is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    Folder,
    File,
    Nothing,
}

/// The engine's answers to `DialogCmd` (files_engine's `Done::Dialog`).
pub enum DialogDone {
    Checked(Purpose, Vec<(PathBuf, Result<Found, String>)>),
    Types(Result<crate::files_dialog_types::Types, String>),
}

/// The two places a dropdown of the foot can be: the file type, or choice `i`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drop {
    Filter,
    Choice(usize),
}

/// The replace question: the names it asks for (the first one now), and the job trashing those said yes to.
#[derive(Clone, Debug, PartialEq)]
pub struct Replace {
    pub asked: Vec<PathBuf>,
    pub yes: Vec<PathBuf>,
    /// The final paths in the answer's order.
    pub targets: Vec<PathBuf>,
    /// The focused answer (None: the proposed one, Windows' Ja).
    pub focus_no: Option<bool>,
}

pub struct Dialog {
    pub req: Request,
    pub look: RoomKind,
    pub name: Field,
    /// The name was typed (it wins over the selection on Öffnen).
    pub typed: bool,
    /// The filter chosen: an index into the request's, or the one applied unconditionally (`current_filter`
    /// with no list).
    pub filter: Option<usize>,
    pub picks: Vec<String>,
    /// The open dropdown and its highlighted entry.
    pub drop: Option<(Drop, Option<usize>)>,
    pub replace: Option<Replace>,
    /// The trash job of the names to replace, and the answer it waits for.
    pub trashing: Option<(u64, Answer)>,
    /// The MIME database once read (filters with types match nothing before).
    pub types: Option<crate::files_dialog_types::Types>,
    /// The window's size (the view gets it less the foot).
    pub win: (i32, i32),
    pub hover: Option<crate::files_dialog_look::DHit>,
    /// The button pressed (it acts on its release over it).
    pub pressed: Option<crate::files_dialog_look::DHit>,
    pub answered: bool,
}

/// A label without its mnemonic marks (`_Speichern` → `Speichern`, `__` stays one `_`).
pub fn unmnemonic(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '_' {
            if it.peek() == Some(&'_') {
                out.push('_');
                it.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The characters to select of a suggested name: its stem, as Windows and Dolphin select it (a leading dot is no
/// extension: `.bashrc` whole; `a.tar.gz` up to the last dot).
pub fn stem_len(name: &str) -> usize {
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].chars().count(),
        _ => name.chars().count(),
    }
}

/// The filter the dialog shows first: the one `current_filter` names (by its name and rules), else the first.
pub fn first_filter(filters: &[Filter], current: Option<&Filter>) -> Option<usize> {
    if filters.is_empty() {
        return None;
    }
    Some(current.and_then(|c| filters.iter().position(|f| f == c).or_else(|| filters.iter().position(|f| f.name == c.name))).unwrap_or(0))
}

impl Dialog {
    pub fn new(req: Request, look: RoomKind) -> Dialog {
        let o = &req.opts;
        let name = match req.method {
            Method::SaveFile => {
                let n = o.current_name.clone().or_else(|| o.current_file.as_ref().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned())).unwrap_or_default();
                Field::selecting(&n, 0, stem_len(&n))
            }
            _ => Field::default(),
        };
        let filter = first_filter(&o.filters, o.current_filter.as_ref());
        let picks = o.choices.iter().map(|c| if c.initial.is_empty() { c.options.first().map_or_else(|| OFF.to_string(), |o| o.0.clone()) } else { c.initial.clone() }).collect();
        Dialog { req, look, name, typed: false, filter, picks, drop: None, replace: None, trashing: None, types: None, win: (0, 0), hover: None, pressed: None, answered: false }
    }

    /// The filter in force: the chosen one of the list, or `current_filter` alone.
    pub fn active_filter(&self) -> Option<&Filter> {
        match self.filter {
            Some(i) => self.req.opts.filters.get(i),
            None => self.req.opts.current_filter.as_ref(),
        }
    }

    /// The dialog's one answer: sent the first time, nothing after (a cancel while the trash job runs, then the
    /// job's end, answers once).
    pub fn answer_once(&mut self, a: Answer) -> Vec<Cmd> {
        if self.answered {
            return Vec::new();
        }
        self.answered = true;
        vec![Cmd::Dialog(DialogCmd::Send(a))]
    }

    /// A folder is chosen (directory mode, SaveFiles), not a file.
    pub fn picks_folder(&self) -> bool {
        self.req.opts.directory || self.req.method == Method::SaveFiles
    }

    /// Whether the foot has the file type list: the program gave filters and files are chosen.
    pub fn lists_filters(&self) -> bool {
        !self.req.opts.filters.is_empty() && !self.picks_folder()
    }

    /// Whether the view lists `e`: folders always (they are gone into); in a folder dialog only they; files
    /// when the filter lets them through.
    pub fn shows(&self, e: &bitsfiles::Entry) -> bool {
        e.folder_like() || (!self.picks_folder() && self.passes(&e.name.shown))
    }

    /// Whether a filter's rule needs the MIME database.
    pub fn needs_types(&self) -> bool {
        self.req.opts.filters.iter().chain(self.req.opts.current_filter.as_ref()).any(|f| f.rules.iter().any(|(k, _)| *k == MIME))
    }

    /// Whether a file named `name` passes the filter in force (no filter: all do).
    pub fn passes(&self, name: &str) -> bool {
        let Some(f) = self.active_filter() else { return true };
        f.rules.iter().any(|(kind, p)| match *kind {
            GLOB => bitsfiles::glob_matches(p, name),
            MIME => self.types.as_ref().is_some_and(|t| t.is(name, p)),
            // portald refuses any other kind (CONTRACTS section 8).
            _ => false,
        })
    }

    /// The answer choosing `paths`, with this dialog's choices and filter.
    pub fn chosen(&self, paths: &[PathBuf]) -> Answer {
        let choices = self.req.opts.choices.iter().zip(&self.picks).map(|(c, p)| (c.id.clone(), p.clone())).collect();
        // The filter goes back when the program passed filters or one to apply (CONTRACTS section 8).
        let passed = !self.req.opts.filters.is_empty() || self.req.opts.current_filter.is_some();
        let current_filter = self.active_filter().filter(|_| passed && self.req.method != Method::SaveFiles).cloned();
        Answer { id: self.req.id, chosen: Some(Chosen { paths: paths.to_vec(), choices, current_filter }) }
    }

    /// The cancel: nothing of the dialog goes back.
    pub fn cancelled(&self) -> Answer {
        Answer { id: self.req.id, chosen: None }
    }
}

/// What `View::dlg` expects (its comment says why it holds).
const BEGUN: &str = "a dialog step runs only in a view the request began as a dialog";

impl View {
    /// The dialog's view at its start: the request's folder, else the last one this program used, else the
    /// person's own folder.
    pub fn dialog_start(&mut self, d: Dialog, last: Option<PathBuf>) -> Vec<Cmd> {
        let o = &d.req.opts;
        let folder = o.current_folder.clone().or_else(|| o.current_file.as_ref().and_then(|p| p.parent().map(Path::to_path_buf))).or(last).unwrap_or_else(|| self.home.clone());
        let types = d.needs_types();
        let save = d.req.method == Method::SaveFile;
        self.dialog = Some(Box::new(d));
        if save {
            self.focus = Focus::Name;
        }
        self.place = Place::Folder(folder);
        let mut out = self.refresh();
        if types {
            out.push(Cmd::Dialog(DialogCmd::Types));
        }
        out
    }

    /// The dialog of a view in dialog mode. The steps below run only in a view the request began as a dialog
    /// (`dialog_start`, which nothing undoes: the process ends with its answer); the view's own paths that may
    /// meet no dialog (`gate`, the input, a job's end) look at `self.dialog` themselves.
    pub(crate) fn dlg(&self) -> &Dialog {
        self.dialog.as_deref().expect(BEGUN)
    }

    pub(crate) fn dlg_mut(&mut self) -> &mut Dialog {
        self.dialog.as_deref_mut().expect(BEGUN)
    }

    /// Enter on the list or a double click (`open_selected` in a dialog): one folder is entered; files are
    /// chosen (Öffnen) or their name taken (Speichern); a folder dialog takes the folder (Ordner auswählen).
    pub fn dialog_take(&mut self) -> Vec<Cmd> {
        if let Some(f) = self.lone_folder() {
            return self.go(Place::Folder(f));
        }
        let sel: Vec<bitsfiles::Entry> = self.selected().into_iter().cloned().collect();
        if sel.is_empty() || sel.iter().any(bitsfiles::Entry::folder_like) {
            return Vec::new();
        }
        let (method, directory) = (self.dlg().req.method, self.dlg().req.opts.directory);
        match method {
            Method::OpenFile if !directory => self.dialog_chosen(sel.into_iter().map(|e| e.path).collect()),
            Method::SaveFile => {
                self.dialog_mirror();
                self.dialog_accept()
            }
            _ => Vec::new(),
        }
    }

    /// The folder selected alone (entered by Öffnen and a double click, taken by Ordner auswählen).
    fn lone_folder(&self) -> Option<PathBuf> {
        match self.selected().as_slice() {
            [one] if one.folder_like() => Some(one.path.clone()),
            _ => None,
        }
    }

    /// The selection's names into the name field (Explorer's and Dolphin's dialogs do so while nothing is typed).
    pub fn dialog_mirror(&mut self) {
        let folders = self.dlg().picks_folder();
        let sel: Vec<String> = self.selected().iter().filter(|e| e.folder_like() == folders).map(|e| e.name.shown.clone()).collect();
        let d = self.dlg_mut();
        if d.typed && sel.is_empty() {
            return;
        }
        let text = match sel.as_slice() {
            [] => return,
            [one] => one.clone(),
            many => many.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(" "),
        };
        d.name = Field::new(&text);
        d.typed = false;
    }

    /// The primary button (Öffnen, Speichern, Ordner auswählen) and Enter in the name field.
    pub fn dialog_accept(&mut self) -> Vec<Cmd> {
        let d = self.dlg();
        if d.replace.is_some() || d.trashing.is_some() {
            return Vec::new();
        }
        let (method, folders, typed) = (d.req.method, d.picks_folder(), d.typed);
        let text = d.name.text().trim().to_string();
        let Some(folder) = self.folder().map(Path::to_path_buf) else { return Vec::new() };
        match (method, folders) {
            (Method::OpenFile, false) if !typed => {
                // A folder selected alone is entered, as Explorer's and KDE's Öffnen enter it: the selection wins
                // over the field while nothing is typed there (the field may still hold an earlier file's name).
                if let Some(f) = self.lone_folder() {
                    return self.go(Place::Folder(f));
                }
                let files: Vec<PathBuf> = self.selected().into_iter().filter(|e| !e.folder_like()).map(|e| e.path.clone()).collect();
                if files.is_empty() { self.dialog_typed(&folder, &text) } else { self.dialog_chosen(files) }
            }
            (_, true) if !typed || text.is_empty() => {
                let pick = self.lone_folder().unwrap_or(folder);
                self.dialog_folder(pick)
            }
            _ => self.dialog_typed(&folder, &text),
        }
    }

    /// A typed name or path: looked at by the engine first (`dialog_checked`).
    fn dialog_typed(&mut self, folder: &Path, text: &str) -> Vec<Cmd> {
        if text.is_empty() {
            return Vec::new();
        }
        let p = match self.room.address(text) {
            Ok(abs) if Path::new(text).is_absolute() || crate::room::drive_path(text) => abs,
            _ => folder.join(text),
        };
        vec![Cmd::Dialog(DialogCmd::Check(vec![p], Purpose::Typed))]
    }

    /// The engine looked at the paths: for SaveFiles' names (`Targets`) those that exist are asked about; a
    /// typed name that is a folder is entered (a folder dialog takes it), a file is chosen or (Speichern) asked
    /// about, nothing there is the new name (Speichern) or an error line.
    pub fn dialog_checked(&mut self, why: Purpose, found: Vec<(PathBuf, Result<Found, String>)>) -> Vec<Cmd> {
        let look = self.dlg().look;
        let mut seen = Vec::new();
        for (p, r) in found {
            match r {
                Ok(f) => seen.push((p, f)),
                Err(e) => {
                    self.note = Some(e);
                    return Vec::new();
                }
            }
        }
        if why == Purpose::Targets {
            if let Some((p, _)) = seen.iter().find(|(_, f)| *f == Found::Folder) {
                self.note = Some(crate::files_dialog_words::is_a_folder(look, &bitsfiles::shown_file(p)));
                return Vec::new();
            }
            let targets: Vec<PathBuf> = seen.iter().map(|(p, _)| p.clone()).collect();
            let asked: Vec<PathBuf> = seen.into_iter().filter(|(_, f)| *f == Found::File).map(|(p, _)| p).collect();
            return if asked.is_empty() { self.dialog_send(targets) } else { self.dialog_ask(asked, targets) };
        }
        let Some((p, found)) = seen.into_iter().next() else { return Vec::new() };
        let shown = bitsfiles::shown_file(&p);
        let d = self.dlg_mut();
        match (found, d.req.method, d.picks_folder()) {
            (Found::Folder, _, true) => {
                d.typed = false;
                self.dialog_folder(p)
            }
            (Found::Folder, ask, false) => {
                if ask == Method::OpenFile {
                    d.name = Field::default();
                    d.typed = false;
                }
                self.go(Place::Folder(p))
            }
            (Found::File, Method::OpenFile, false) => self.dialog_chosen(vec![p]),
            (Found::File, Method::SaveFile, _) => self.dialog_ask(vec![p.clone()], vec![p]),
            (Found::Nothing, Method::SaveFile, _) => self.dialog_send(vec![p]),
            (Found::Nothing, _, _) => {
                self.note = Some(crate::files_dialog_words::not_found(look, &shown));
                Vec::new()
            }
            (Found::File, _, true) | (Found::File, Method::SaveFiles, _) => {
                self.note = Some(crate::files_dialog_words::not_a_folder(&shown));
                Vec::new()
            }
        }
    }

    /// The folder a folder dialog chose: Öffnen in directory mode answers it; SaveFiles has the engine look at
    /// its names there first (hidden files too, which the listing does not show).
    fn dialog_folder(&mut self, folder: PathBuf) -> Vec<Cmd> {
        let d = self.dlg();
        if d.req.method != Method::SaveFiles {
            return self.dialog_send(vec![folder]);
        }
        // A name is a name: a path given as one keeps only its last part, in the folder chosen.
        let targets: Vec<PathBuf> = d.req.opts.files.iter().filter_map(|n| Path::new(n).file_name()).map(|n| folder.join(n)).collect();
        if targets.is_empty() {
            return Vec::new();
        }
        vec![Cmd::Dialog(DialogCmd::Check(targets, Purpose::Targets))]
    }

    /// Chosen files (Öffnen): one alone unless the program allows several.
    fn dialog_chosen(&mut self, mut files: Vec<PathBuf>) -> Vec<Cmd> {
        if !self.dlg().req.opts.multiple {
            files.truncate(1);
        }
        self.dialog_send(files)
    }

    /// Asks "ersetzen?" for `asked` (the first now); `targets` is the answer once every one is said yes to.
    pub(crate) fn dialog_ask(&mut self, asked: Vec<PathBuf>, targets: Vec<PathBuf>) -> Vec<Cmd> {
        let d = self.dlg_mut();
        d.drop = None;
        d.replace = Some(Replace { asked, yes: Vec::new(), targets, focus_no: None });
        Vec::new()
    }

    /// The choice of `paths` (the process sends them; files_dialog_proc keeps the folder for the program).
    pub(crate) fn dialog_send(&mut self, paths: Vec<PathBuf>) -> Vec<Cmd> {
        if paths.is_empty() {
            return Vec::new();
        }
        let d = self.dlg_mut();
        let a = d.chosen(&paths);
        d.answer_once(a)
    }

    /// Abbrechen, Esc, the window's close: the cancel, once.
    pub fn dialog_cancel(&mut self) -> Vec<Cmd> {
        let d = self.dlg_mut();
        let a = d.cancelled();
        d.answer_once(a)
    }

    /// What of the view's engine work a dialog lets through: nothing that starts a program; the file a typed
    /// path names (`listed`) is chosen as Enter would choose it, a folder for a window of its own is entered, the
    /// title stays the program's.
    pub fn gate(&mut self, c: Cmd) -> Result<Cmd, Vec<Cmd>> {
        if self.dialog.is_none() {
            return Ok(c);
        }
        match c {
            Cmd::OpenFile(p) => Err(vec![Cmd::Dialog(DialogCmd::Check(vec![p], Purpose::Typed))]),
            Cmd::OpenWindow(p) => Err(self.go(Place::Folder(p))),
            Cmd::Open(_) | Cmd::Choices(_) | Cmd::Title(_) => Err(Vec::new()),
            c => Ok(c),
        }
    }
}

#[cfg(test)]
#[path = "files_dialog_tests.rs"]
mod tests;
