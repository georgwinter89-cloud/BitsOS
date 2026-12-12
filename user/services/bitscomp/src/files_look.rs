//! Wave 60: what the file view shows, as the process sends it to the compositor (files_wire): the bars, the
//! navigation pane, the content in one of its views (only the rows on screen), the status line, the open menus,
//! the copy window, the properties, the note and what the pointer is over. Data only: the layout (files_layout)
//! places it, files_draw draws it. All positions are the boards' design px in the content's own frame.

use crate::files_wire::{Dec, Enc, Geo, Wire, WireError};
use crate::{wire_enum, wire_struct};

/// The view's icons (the boards' inline SVGs, files_icons draws them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ico {
    Pc,
    Home,
    Desktop,
    Download,
    Doc,
    Picture,
    Music,
    Video,
    Drive,
    /// C: on Dieser PC: the drive with the tick of the system drive.
    System,
    Stick,
    Trash,
    Folder,
    Image,
    File,
    /// A Windows program or installer.
    Program,
}
wire_enum!(Ico { Pc, Home, Desktop, Download, Doc, Picture, Music, Video, Drive, System, Stick, Trash, Folder, Image, File, Program });

/// The command bar's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    New,
    Cut,
    Copy,
    Paste,
    Rename,
    Delete,
    Sort,
    View,
    Details,
}
wire_enum!(Tool { New, Cut, Copy, Paste, Rename, Delete, Sort, View, Details });

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Details,
    Tiles,
    Icons,
}
wire_enum!(Mode { Details, Tiles, Icons });

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Col {
    Name,
    Date,
    Type,
    Size,
}
wire_enum!(Col { Name, Date, Type, Size });

/// The buttons of the copy window and the properties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    Pause,
    Resume,
    Cancel,
    Close,
    /// "Endgültig löschen?"'s Ja and Nein.
    Yes,
    No,
    /// Wave 63: "Anderes Programm wählen …"'s OK.
    Ok,
}
wire_enum!(Btn { Pause, Resume, Cancel, Close, Yes, No, Ok });

/// What lies under a point: the pointer's hover and the process's hit test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Tool(Tool),
    Back,
    Forward,
    Up,
    Refresh,
    /// The address field outside its crumbs.
    Address,
    Crumb(usize),
    Search,
    Nav(usize),
    /// Dieser PC: pinned folder tile `i`, drive tile `i`.
    Pinned(usize),
    Drive(usize),
    /// Item `i` of the whole listing (not of the rows on screen).
    Item(usize),
    Column(Col),
    /// The content's empty area.
    Empty,
    /// The status line's view switches.
    StatusView(Mode),
    /// Menu `level` (0 the menu, 1 its submenu), entry `i`.
    Menu(usize, usize),
    Choice(usize),
    ForAll,
    Button(Btn),
    /// A floating panel's body (it takes the click so nothing under it does).
    Panel,
    /// The properties' "Schließen".
    PropsClose,
    /// Wave 61: a control only the BitsOS look has (files_bits_look).
    Bits(crate::files_bits_look::BitsHit),
    /// Wave 63: a part of "Anderes Programm wählen …" (both looks).
    Pick(PickHit),
}

/// The parts of "Anderes Programm wählen …" a click can take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickHit {
    /// Program `i` of the list as filtered now (not of the rows on screen).
    Row(usize),
    Search,
    Button(Btn),
}

impl Wire for Hit {
    fn put(&self, e: &mut Enc) {
        let (tag, a, b): (u8, usize, usize) = match *self {
            Hit::Tool(t) => (0, t as usize, 0),
            Hit::Back => (1, 0, 0),
            Hit::Forward => (2, 0, 0),
            Hit::Up => (3, 0, 0),
            Hit::Refresh => (4, 0, 0),
            Hit::Address => (5, 0, 0),
            Hit::Crumb(i) => (6, i, 0),
            Hit::Search => (7, 0, 0),
            Hit::Nav(i) => (8, i, 0),
            Hit::Pinned(i) => (9, i, 0),
            Hit::Drive(i) => (10, i, 0),
            Hit::Item(i) => (11, i, 0),
            Hit::Column(c) => (12, c as usize, 0),
            Hit::Empty => (13, 0, 0),
            Hit::StatusView(m) => (14, m as usize, 0),
            Hit::Menu(l, i) => (15, l, i),
            Hit::Choice(i) => (16, i, 0),
            Hit::ForAll => (17, 0, 0),
            Hit::Button(b) => (18, b as usize, 0),
            Hit::Panel => (19, 0, 0),
            Hit::PropsClose => (20, 0, 0),
            Hit::Bits(h) => {
                let (a, b) = h.code();
                (21, a, b)
            }
            Hit::Pick(PickHit::Row(i)) => (22, 0, i),
            Hit::Pick(PickHit::Search) => (22, 1, 0),
            Hit::Pick(PickHit::Button(b)) => (22, 2, b as usize),
        };
        tag.put(e);
        a.put(e);
        b.put(e);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        let (tag, a, b) = (u8::get(d)?, usize::get(d)?, usize::get(d)?);
        let bad = || WireError(format!("no hit {tag}/{a}"));
        Ok(match tag {
            0 => Hit::Tool(*Tool::ALL.get(a).ok_or_else(bad)?),
            1 => Hit::Back,
            2 => Hit::Forward,
            3 => Hit::Up,
            4 => Hit::Refresh,
            5 => Hit::Address,
            6 => Hit::Crumb(a),
            7 => Hit::Search,
            8 => Hit::Nav(a),
            9 => Hit::Pinned(a),
            10 => Hit::Drive(a),
            11 => Hit::Item(a),
            12 => Hit::Column(*Col::ALL.get(a).ok_or_else(bad)?),
            13 => Hit::Empty,
            14 => Hit::StatusView(*Mode::ALL.get(a).ok_or_else(bad)?),
            15 => Hit::Menu(a, b),
            16 => Hit::Choice(a),
            17 => Hit::ForAll,
            18 => Hit::Button(*Btn::ALL.get(a).ok_or_else(bad)?),
            19 => Hit::Panel,
            20 => Hit::PropsClose,
            21 => Hit::Bits(crate::files_bits_look::BitsHit::of_code(a, b).ok_or_else(bad)?),
            22 => Hit::Pick(match a {
                0 => PickHit::Row(b),
                1 => PickHit::Search,
                2 => PickHit::Button(*Btn::ALL.get(b).ok_or_else(bad)?),
                _ => return Err(bad()),
            }),
            _ => return Err(bad()),
        })
    }
}

/// A text field: its text, the cursor and the selected range (characters).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldLook {
    pub text: String,
    pub cursor: usize,
    pub sel: Option<(usize, usize)>,
    pub focused: bool,
}
wire_struct!(FieldLook { text, cursor, sel, focused });

/// The address line: the crumbs (`Dieser PC › Daten (D:) › Bilder`), or the path being typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddressLook {
    pub icon: Option<Ico>,
    pub crumbs: Vec<String>,
    pub edit: Option<FieldLook>,
}
wire_struct!(AddressLook { icon, crumbs, edit });

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavRow {
    pub icon: Option<Ico>,
    pub text: String,
    /// A drive under "Dieser PC".
    pub indent: bool,
    pub selected: bool,
    /// The drive that holds the open folder.
    pub holds: bool,
    pub pinned: bool,
    /// A separator line above this row.
    pub sep: bool,
}
wire_struct!(NavRow { icon, text, indent, selected, holds, pinned, sep });

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileLook {
    pub icon: Ico,
    pub name: String,
    pub sub: String,
    pub selected: bool,
}
wire_struct!(TileLook { icon, name, sub, selected });

#[derive(Clone, Debug, PartialEq)]
pub struct DriveLook {
    pub icon: Ico,
    pub name: String,
    /// The used share (0..=1), None when statfs gave nothing.
    pub used: Option<f32>,
    /// Drawn in the warm colour (little left free).
    pub low: bool,
    pub caption: String,
    pub selected: bool,
}
wire_struct!(DriveLook { icon, name, used, low, caption, selected });

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemLook {
    pub icon: Ico,
    pub name: String,
    pub date: String,
    pub kind: String,
    pub size: String,
    pub selected: bool,
    /// The keyboard's place (drawn as a ring when nothing is selected there).
    pub focus: bool,
    /// Cut to the clipboard (Explorer draws such items faded).
    pub cut: bool,
    /// The drop target of a drag.
    pub target: bool,
    /// Wave 63: its picture's thumbnail (a JPEG's, files_thumbs), by the id bitscomp holds its pixels under.
    pub thumb: Option<u64>,
}
wire_struct!(ItemLook { icon, name, date, kind, size, selected, focus, cut, target, thumb });

/// The content of a folder: the rows `first..first + items.len()` of `total`.
#[derive(Clone, Debug, PartialEq)]
pub struct Items {
    pub mode: Mode,
    pub sort: Col,
    pub descending: bool,
    pub first: usize,
    pub total: usize,
    /// How far the content is scrolled (design px).
    pub scroll: f32,
    pub items: Vec<ItemLook>,
    /// Item `i` (of the whole listing) being renamed.
    pub rename: Option<(usize, FieldLook)>,
    /// What an empty folder says.
    pub empty: String,
}
wire_struct!(Items { mode, sort, descending, first, total, scroll, items, rename, empty });

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    /// "Dieser PC" (and "Start": its pinned folders alone): the pinned folders, the drives, the notes under them.
    Pc { folders: Vec<TileLook>, drives: Vec<DriveLook>, notes: Vec<String> },
    Items(Items),
    /// Plain lines (the Papierkorb's list, a folder that cannot be read).
    Lines { title: String, lines: Vec<String> },
}

impl Wire for Content {
    fn put(&self, e: &mut Enc) {
        match self {
            Content::Pc { folders, drives, notes } => {
                0u8.put(e);
                folders.put(e);
                drives.put(e);
                notes.put(e);
            }
            Content::Items(i) => {
                1u8.put(e);
                i.put(e);
            }
            Content::Lines { title, lines } => {
                2u8.put(e);
                title.put(e);
                lines.put(e);
            }
        }
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        Ok(match u8::get(d)? {
            0 => Content::Pc { folders: Wire::get(d)?, drives: Wire::get(d)?, notes: Wire::get(d)? },
            1 => Content::Items(Wire::get(d)?),
            2 => Content::Lines { title: Wire::get(d)?, lines: Wire::get(d)? },
            n => return Err(WireError(format!("no content {n}"))),
        })
    }
}

/// A menu entry's icon (Ordner.dc.html's context menu).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuIcon {
    Open,
    OpenWith,
    Cut,
    Copy,
    Path,
    Rename,
    Trash,
    Info,
    Folder,
    Paste,
    Sort,
    View,
    Refresh,
}
wire_enum!(MenuIcon { Open, OpenWith, Cut, Copy, Path, Rename, Trash, Info, Folder, Paste, Sort, View, Refresh });

/// A radio or check mark before a menu entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    Radio,
    RadioOn,
    Check,
    CheckOn,
}
wire_enum!(Mark { None, Radio, RadioOn, Check, CheckOn });

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryLook {
    /// None: a separator line.
    pub text: Option<String>,
    pub icon: Option<MenuIcon>,
    /// "Öffnen mit"'s programs: a small square in context colour `n` (the board's placeholders for their icons).
    pub swatch: Option<u8>,
    pub key: String,
    pub sub: bool,
    pub strong: bool,
    pub muted: bool,
    pub enabled: bool,
    pub mark: Mark,
    /// Its submenu is open.
    pub open: bool,
}
wire_struct!(EntryLook { text, icon, swatch, key, sub, strong, muted, enabled, mark, open });

#[derive(Clone, Debug, PartialEq)]
pub struct MenuLook {
    /// Where the pointer opened it (design px of the content); the layout keeps it inside.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub entries: Vec<EntryLook>,
}
wire_struct!(MenuLook { x, y, w, entries });

/// The properties of one thing: in the Details pane and in the properties panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardLook {
    pub icon: Ico,
    pub title: String,
    pub sub: String,
    pub rows: Vec<(String, String)>,
}
wire_struct!(CardLook { icon, title, sub, rows });

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceIcon {
    Replace,
    Skip,
    Compare,
}
wire_enum!(ChoiceIcon { Replace, Skip, Compare });

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceLook {
    pub icon: ChoiceIcon,
    pub title: String,
    pub sub: String,
    /// The proposed choice (accent border).
    pub on: bool,
    pub enabled: bool,
}
wire_struct!(ChoiceLook { icon, title, sub, on, enabled });

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionLook {
    /// The sentence in parts; the second of each pair: drawn strong.
    pub text: Vec<(String, bool)>,
    /// "Beide vergleichen": the target's and the source's lines side by side.
    pub compare: Option<(CardLook, CardLook)>,
    pub choices: Vec<ChoiceLook>,
    pub for_all: bool,
    /// Wave 63: "Beide vergleichen"'s pictures (the target's, the source's thumbnail ids), where they are JPEGs.
    pub pictures: (Option<u64>, Option<u64>),
}
wire_struct!(QuestionLook { text, compare, choices, for_all, pictures });

#[derive(Clone, Debug, PartialEq)]
pub struct CopyLook {
    pub title: String,
    /// The state word at the right of the title ("angehalten"), warm when the job waits.
    pub state: String,
    pub waits: bool,
    pub from_to: Vec<(String, bool)>,
    pub fraction: f32,
    pub left: String,
    pub right: String,
    pub question: Option<QuestionLook>,
    /// What went wrong or was left out (one line each).
    pub lines: Vec<String>,
    pub buttons: Vec<(Btn, String)>,
    /// The question's part the keys focused (its ring).
    pub focus: Option<Hit>,
}
wire_struct!(CopyLook { title, state, waits, from_to, fraction, left, right, question, lines, buttons, focus });

/// A program of "Anderes Programm wählen …"'s list: the library's id (the compositor paints its icon from its own
/// index by it: the view process has no pixels), its name and GenericName.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickRow {
    pub id: String,
    pub name: String,
    pub sub: String,
}
wire_struct!(PickRow { id, name, sub });

/// Wave 63 (Georg 28.11.): "Anderes Programm wählen …" as a small dialog in each look, as Windows' and KDE's: every
/// program of the library with its icon and a search field; the rows on screen only.
#[derive(Clone, Debug, PartialEq)]
pub struct PickLook {
    pub title: String,
    pub line: String,
    pub search: FieldLook,
    pub placeholder: String,
    /// How many rows high the list is (files_layout_pick::rows_fit, the same for model and layout).
    pub fit: usize,
    /// The rows `first..first + rows.len()` of `total` (the list as the search filters it).
    pub first: usize,
    pub total: usize,
    pub rows: Vec<PickRow>,
    /// The highlighted program, of the whole filtered list.
    pub hl: Option<usize>,
    /// What the list says when the search finds nothing.
    pub empty: String,
    pub buttons: Vec<(Btn, String)>,
}
wire_struct!(PickLook { title, line, search, placeholder, fit, first, total, rows, hl, empty, buttons });

#[derive(Clone, Debug, PartialEq)]
pub struct StatusLook {
    pub count: String,
    pub selection: String,
    pub mode: Mode,
}
wire_struct!(StatusLook { count, selection, mode });

#[derive(Clone, Debug, PartialEq)]
pub struct DragLook {
    pub x: f32,
    pub y: f32,
    pub text: String,
}
wire_struct!(DragLook { x, y, text });

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// The content size (logical px) and the drawing numbers this look was laid out for: the compositor lays it
    /// out with the same, so what it draws is what the process hit-tests.
    pub size: (i32, i32),
    pub geo: Geo,
    /// The command bar's buttons that act now.
    pub enabled: Vec<Tool>,
    pub back: bool,
    pub forward: bool,
    pub up: bool,
    pub address: AddressLook,
    pub search: FieldLook,
    pub placeholder: String,
    pub nav: Vec<NavRow>,
    pub content: Content,
    pub details: Option<CardLook>,
    pub status: StatusLook,
    pub hover: Option<Hit>,
    /// The selection frame being drawn (x, y, w, h).
    pub frame: Option<(f32, f32, f32, f32)>,
    pub drag: Option<DragLook>,
    pub menus: Vec<MenuLook>,
    pub props: Option<CardLook>,
    pub copy: Option<CopyLook>,
    pub note: Option<String>,
    /// The window under the copy window waits for its answer (the board's dimmed window).
    pub dim: bool,
    /// The open folder as bitscomp's own address bar shows it (Georg 27.11.: `D:\Bilder` in a Windows room, the
    /// Linux path elsewhere); None at Dieser PC, Start and the Papierkorb (the bar keeps the page's address).
    pub place: Option<String>,
    pub pick: Option<PickLook>,
}
wire_struct!(Look { size, geo, enabled, back, forward, up, address, search, placeholder, nav, content, details, status, hover, frame, drag, menus, props, copy, note, dim, place, pick });

