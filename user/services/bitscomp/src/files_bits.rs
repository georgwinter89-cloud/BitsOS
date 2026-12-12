//! Wave 61 (plan/spec/windows-raeume.md step 55): the file view's BitsOS look, a second look of the one view
//! (files_model), after Georg's approved draft plan/spec/dateiansicht-bitsos/project. What both looks show alike
//! lives once in the view: the place and its history, the listing, the selection, the fields, the clipboard, the
//! jobs, the menus. This look's own state is here: which panels show (Orte F9, the folder tree F7, the information
//! F11), the icon size, the split view's other pane (parked while the view works on the active one, swapped in by
//! Tab or a click), the places and devices, the tree, the path's completion and what the engine told of each
//! folder listed (rights, free space, its file system). Its own engine work goes to the process as `BitsCmd`
//! (files_bits_proc runs it off the loop's thread) and comes back as `BitsDone`.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::SystemTime;

use bitsfiles::{DriveInfo, Entry, Listing, Order, Watch};

use crate::files_field::Field;
use crate::files_look::Mode;
use crate::files_model::{Place, View};
use crate::files_select::Sel;

/// The draft's icon size step (Main.dc.html's slider: 1..5, at 3).
pub const SLIDER: usize = 3;
pub const SLIDER_MAX: usize = 5;

/// The folders of Orte below the person's own, in the draft's order (Georg's answer of 27.11.: in the home).
pub const ORTE: [&str; 5] = ["Dokumente", "Downloads", "Bilder", "Musik", "Videos"];

/// The engine work only this look asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BitsCmd {
    /// The parked pane reads its place again (a new split, Strg+H, a change its watch saw).
    ListParked,
    /// The other pane becomes the active one.
    Swap,
    /// The places' folders, the drive map and the devices' space.
    Devices,
    /// A folder's subfolders for the tree, with the person's rights on each.
    Tree(PathBuf),
    /// A folder's subfolders for the path's completion.
    Complete(PathBuf),
    /// A PNG's size from its header (the information panel's "Abmessung").
    Dims(PathBuf),
    /// A stick's eject button: bitseject is asked to eject the stick mounted there (it writes the stick back first,
    /// so the answer comes on a thread of its own).
    Eject(PathBuf),
}

/// What the engine said of a folder listed, beside its listing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// Each entry's mode bits by name.
    pub modes: HashMap<OsString, u32>,
    /// Each subfolder's number of entries, counted after the listing (files_bits_disk::count).
    pub inside: HashMap<OsString, Count>,
    pub free: Option<Result<bitsfiles::Space, String>>,
    /// The mount table's type of its file system and whether it folds case.
    pub fs: Option<Result<(String, bool), String>>,
}

/// A subfolder's entries counted once for both ways of showing (dot files hidden or shown), at the folder's change
/// time then: its entries change only with that time, so a relist counts again only what changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count {
    pub at: SystemTime,
    pub shown: usize,
    pub all: usize,
}

impl Count {
    /// The number as the view lists: hidden ones only when shown.
    pub fn of(&self, hidden: bool) -> usize {
        if hidden { self.all } else { self.shown }
    }
}

/// A subfolder still to be counted: its name, its path and its change time when it was listed.
pub type ToCount = (OsString, PathBuf, SystemTime);

/// Whether a folder of the tree is the person's to change (access(2) as the person, never a list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    Yes,
    /// Not the person's (EACCES, EPERM): grey.
    No,
    /// Its file system is mounted read-only (EROFS): grey and "nur lesen".
    ReadOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub name: OsString,
    pub path: PathBuf,
    pub write: Write,
}

pub enum BitsDone {
    /// A listing asked with `token` (files_bits_proc keeps which pane and generation it was for).
    Listed {
        token: u64,
        listing: bitsfiles::Result<Listing>,
        watch: Option<bitsfiles::Result<Watch>>,
        facts: Facts,
        /// The subfolders whose count `facts` could not take from the last listing.
        todo: Vec<ToCount>,
    },
    /// The counts of a folder's subfolders (as many as were counted before its pane moved on).
    Counted(PathBuf, Vec<(OsString, Count)>),
    Devices(Devices),
    Tree(PathBuf, Result<Vec<Node>, String>),
    Complete(PathBuf, Result<Vec<OsString>, String>),
    Dims(PathBuf, Option<(u32, u32)>),
    /// bitseject's answer, or why it could not be asked (a sentence for the status line).
    Ejected(Result<bitseject::Answer, String>),
}

/// The places' folders that exist and the devices (Main.dc.html's Orte and Geräte).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Devices {
    pub orte: Vec<(&'static str, PathBuf)>,
    /// The data volume (D:'s root) and every stick of the drive map, C: left out (it lies inside the data).
    pub drives: Vec<DriveInfo>,
    /// Where a Windows room's C: lies (laufwerke's map): the tree marks its prefix.
    pub c_root: Option<PathBuf>,
    pub error: Option<String>,
}

/// The folder tree from `/` (Baum.dc.html): the open folders and the subfolders read of each.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree {
    pub open: BTreeSet<PathBuf>,
    pub kids: HashMap<PathBuf, Result<Vec<Node>, String>>,
    pub scroll: f32,
}

/// The path's completion (Baum.dc.html): the folder whose subfolders were read, and the highlighted row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Complete {
    pub dir: Option<PathBuf>,
    pub names: Option<Result<Vec<OsString>, String>>,
    pub hl: Option<usize>,
}

/// The pane that is not active: everything of a pane the view holds while it is the active one.
pub struct Parked {
    pub place: Place,
    pub back: Vec<Place>,
    pub fwd: Vec<Place>,
    pub mode: Mode,
    pub order: Order,
    pub entries: Vec<Entry>,
    pub seq: u64,
    pub loading: bool,
    pub error: Option<String>,
    pub hidden_count: usize,
    pub search: Field,
    pub address: Option<Field>,
    pub rename: Option<(OsString, Field)>,
    pub sel: Sel,
    pub scroll: f32,
    pub want: Vec<OsString>,
    pub rename_new: Option<OsString>,
    pub typed: (String, Option<std::time::Duration>),
    /// The process's part of the pane (files_proc's `watch`, `listing`, `again`).
    pub watch: Option<Watch>,
    pub listing: bool,
    pub again: bool,
}

impl Parked {
    /// A new pane at the active pane's place and view (Dolphin's split opens the same folder).
    pub fn like(v: &View) -> Parked {
        Parked {
            place: v.place.clone(),
            back: Vec::new(),
            fwd: Vec::new(),
            mode: v.mode,
            order: v.order,
            entries: Vec::new(),
            seq: 0,
            loading: false,
            error: None,
            hidden_count: 0,
            search: Field::default(),
            address: None,
            rename: None,
            sel: Sel::default(),
            scroll: 0.0,
            want: Vec::new(),
            rename_new: None,
            typed: (String::new(), None),
            watch: None,
            listing: false,
            again: false,
        }
    }

    pub fn folder(&self) -> Option<&Path> {
        match &self.place {
            Place::Folder(p) => Some(p),
            _ => None,
        }
    }
}

pub struct Bits {
    pub places: bool,
    pub tree_on: bool,
    pub info: bool,
    pub slider: usize,
    /// The side (0 left, 1 right) the view's pane is on: the active one.
    pub side: usize,
    pub parked: Option<Box<Parked>>,
    pub devices: Devices,
    pub tree: Tree,
    pub complete: Complete,
    pub facts: HashMap<PathBuf, Facts>,
    pub dims: Option<(PathBuf, Option<(u32, u32)>)>,
    /// Listings on their way: the pane's side, generation and folder each was asked for.
    pub pending: HashMap<u64, (usize, u64, PathBuf)>,
    pub next_token: u64,
    /// Each side's latest listing's token, read by the counting thread of an earlier one, which stops then.
    pub counting: Arc<[AtomicU64; 2]>,
    pub sent: Option<crate::files_bits_look::BitsLook>,
}

impl Bits {
    pub fn new() -> Bits {
        Bits {
            places: true,
            tree_on: false,
            // The draft: the information panel is open by default (Dolphin's is closed).
            info: true,
            slider: SLIDER,
            side: 0,
            parked: None,
            devices: Devices::default(),
            tree: Tree::default(),
            complete: Complete::default(),
            facts: HashMap::new(),
            dims: None,
            pending: HashMap::new(),
            next_token: 1,
            counting: Arc::new([AtomicU64::new(0), AtomicU64::new(0)]),
            sent: None,
        }
    }

    pub fn split(&self) -> bool {
        self.parked.is_some()
    }
}

/// Swaps the view's pane with the parked one (the process swaps its own part, files_bits_proc); the other side is
/// the view's then. Nothing without a split. The keyboard's focus stays: a look is built with the parked pane
/// swapped in and out again (files_bits_model_look).
pub fn swap_panes(v: &mut View) {
    let Some(b) = v.bits.as_mut() else { return };
    let Some(mut p) = b.parked.take() else { return };
    b.side ^= 1;
    std::mem::swap(&mut v.place, &mut p.place);
    std::mem::swap(&mut v.back, &mut p.back);
    std::mem::swap(&mut v.fwd, &mut p.fwd);
    std::mem::swap(&mut v.mode, &mut p.mode);
    std::mem::swap(&mut v.order, &mut p.order);
    std::mem::swap(&mut v.entries, &mut p.entries);
    std::mem::swap(&mut v.seq, &mut p.seq);
    std::mem::swap(&mut v.loading, &mut p.loading);
    std::mem::swap(&mut v.error, &mut p.error);
    std::mem::swap(&mut v.hidden_count, &mut p.hidden_count);
    std::mem::swap(&mut v.search, &mut p.search);
    std::mem::swap(&mut v.address, &mut p.address);
    std::mem::swap(&mut v.rename, &mut p.rename);
    std::mem::swap(&mut v.sel, &mut p.sel);
    std::mem::swap(&mut v.scroll, &mut p.scroll);
    std::mem::swap(&mut v.want, &mut p.want);
    std::mem::swap(&mut v.rename_new, &mut p.rename_new);
    std::mem::swap(&mut v.typed, &mut p.typed);
    if let Some(b) = v.bits.as_mut() {
        b.parked = Some(p);
    }
}

impl View {
    /// A view of the BitsOS look at the person's folder `home` (the room is a BitsOS room: Linux paths, dot files
    /// hidden).
    pub fn bits(home: PathBuf) -> View {
        let mut v = View::new(bitsfiles::Room::BitsOs, home);
        v.bits = Some(Box::new(Bits::new()));
        v.mode = Mode::Icons;
        v
    }

    pub fn b(&self) -> &Bits {
        self.bits.as_deref().expect("the BitsOS look's view")
    }

    pub fn b_mut(&mut self) -> &mut Bits {
        self.bits.as_deref_mut().expect("the BitsOS look's view")
    }

    /// Where the look begins: a Linux path as given, else the person's folder.
    pub fn bits_start(&mut self, start: &str) -> Vec<crate::files_model::Cmd> {
        let t = start.trim();
        let home = self.home.clone();
        self.place = Place::Folder(home);
        if !t.is_empty() {
            match self.bits_address(t) {
                Ok(p) => self.place = Place::Folder(p),
                Err(e) => self.note = Some(e),
            }
        }
        let mut out = vec![crate::files_model::Cmd::Bits(BitsCmd::Devices)];
        out.extend(self.refresh());
        out.push(crate::files_model::Cmd::Title(self.place_name(&self.place.clone())));
        out
    }

    /// What the engine said of folder `dir`; only the two panes' folders are kept.
    pub fn keep_facts(&mut self, dir: PathBuf, facts: Facts) {
        let mine = self.folder().map(Path::to_path_buf);
        let b = self.b_mut();
        let other = b.parked.as_ref().and_then(|p| p.folder()).map(Path::to_path_buf);
        b.facts.insert(dir.clone(), facts);
        b.facts.retain(|k, _| *k == dir || Some(k) == mine.as_ref() || Some(k) == other.as_ref());
    }

    /// The counts of folder `dir`'s subfolders came: they join its facts while it is shown (else they are of a
    /// folder no pane shows any more and go).
    pub fn counted(&mut self, dir: &Path, counts: Vec<(OsString, Count)>) {
        if let Some(f) = self.b_mut().facts.get_mut(dir) {
            f.inside.extend(counts);
        }
    }

    /// The facts of the folder the view's pane shows.
    pub fn facts(&self) -> Option<&Facts> {
        self.folder().and_then(|f| self.b().facts.get(f))
    }
}

impl Default for Bits {
    fn default() -> Bits {
        Bits::new()
    }
}

#[cfg(test)]
#[path = "files_bits_split_tests.rs"]
mod split_tests;

#[cfg(test)]
#[path = "files_bits_room_tests.rs"]
mod room_tests;
