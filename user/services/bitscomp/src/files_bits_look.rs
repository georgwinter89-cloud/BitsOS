//! Wave 61: what the file view's BitsOS look shows (plan/spec/dateiansicht-bitsos/project), as the process sends it
//! to the compositor: the tool row, the places panel or the folder tree, one or two panes with their crumbs, items
//! (only those on screen) and lines, the information panel, the status line or the split view's hint, and what
//! floats (the menus and the properties as the Windows look has them, the copy card, the path's completion). Data
//! only: files_bits_layout places it, files_bits_draw draws it. The items, menus, fields, the drag and the copy's
//! question are the Windows look's types: both looks show them from the same view (files_model).

use crate::files_look::{Btn, CardLook, DragLook, FieldLook, Hit, Ico, Items, MenuLook, Mode, QuestionLook};
use crate::files_wire::{Dec, Enc, Geo, Wire, WireError};
use crate::wire_struct;

/// What lies under a point that only this look has (`Hit::Bits`); the rest are the Windows look's hits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitsHit {
    /// Row `i` of the places panel (Orte, Geräte, System in one list).
    Place(usize),
    /// The eject button of place row `i`.
    Eject(usize),
    /// Crumb `i` of the active pane's address.
    Crumb(usize),
    /// The view switch's button.
    View(Mode),
    /// "Teilen", "Teilung schließen".
    Split,
    Search,
    Menu,
    /// The pressed "Versteckte" tool (shown while hidden files are).
    Hidden,
    /// The icon size slider at step 1..=5.
    Slider(usize),
    /// The information panel's "Öffnen mit …".
    OpenWith,
    /// Row `i` of the folder tree, and its disclosure.
    Tree(usize),
    Twist(usize),
    /// Row `i` of the path's completion.
    Complete(usize),
    /// The pane that is not active: a press makes it the active one, a drop lands in its folder.
    Other,
}

impl BitsHit {
    /// Its two numbers on the wire (`Hit`'s own a and b).
    pub fn code(self) -> (usize, usize) {
        match self {
            BitsHit::Place(i) => (0, i),
            BitsHit::Eject(i) => (1, i),
            BitsHit::Crumb(i) => (2, i),
            BitsHit::View(m) => (3, m as usize),
            BitsHit::Split => (4, 0),
            BitsHit::Search => (5, 0),
            BitsHit::Menu => (6, 0),
            BitsHit::Hidden => (7, 0),
            BitsHit::Slider(i) => (8, i),
            BitsHit::OpenWith => (9, 0),
            BitsHit::Tree(i) => (10, i),
            BitsHit::Twist(i) => (11, i),
            BitsHit::Complete(i) => (12, i),
            BitsHit::Other => (13, 0),
        }
    }

    pub fn of_code(a: usize, b: usize) -> Option<BitsHit> {
        Some(match a {
            0 => BitsHit::Place(b),
            1 => BitsHit::Eject(b),
            2 => BitsHit::Crumb(b),
            3 => BitsHit::View(*Mode::ALL.get(b)?),
            4 => BitsHit::Split,
            5 => BitsHit::Search,
            6 => BitsHit::Menu,
            7 => BitsHit::Hidden,
            8 => BitsHit::Slider(b),
            9 => BitsHit::OpenWith,
            10 => BitsHit::Tree(b),
            11 => BitsHit::Twist(b),
            12 => BitsHit::Complete(b),
            13 => BitsHit::Other,
            _ => return None,
        })
    }
}

/// A place's icon: one of the view's, or the root's branching line (Main.dc.html's "Wurzel").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceIco {
    Ico(Ico),
    Root,
}

impl Wire for PlaceIco {
    fn put(&self, e: &mut Enc) {
        match self {
            PlaceIco::Ico(i) => {
                0u8.put(e);
                i.put(e);
            }
            PlaceIco::Root => 1u8.put(e),
        }
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        match u8::get(d)? {
            0 => Ok(PlaceIco::Ico(Ico::get(d)?)),
            1 => Ok(PlaceIco::Root),
            n => Err(WireError(format!("no place icon {n}"))),
        }
    }
}

/// A device's fill bar (Main.dc.html's Geräte).
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceLook {
    /// The used share (0..=1), None when statfs gave nothing.
    pub used: Option<f32>,
    pub low: bool,
    pub caption: String,
    pub eject: bool,
}
wire_struct!(DeviceLook { used, low, caption, eject });

/// One row of the places panel; `head`: the section's label above it ("Orte", "Geräte", "System").
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceRow {
    pub head: Option<String>,
    pub icon: PlaceIco,
    pub text: String,
    /// What follows the name in mono (the root's `/`).
    pub tail: String,
    pub selected: bool,
    /// The drop target of a drag.
    pub target: bool,
    /// The split view's other pane is here (Geteilt.dc.html: the 1 px ring round "USB-Stick").
    pub other: bool,
    pub device: Option<DeviceLook>,
}
wire_struct!(PlaceRow { head, icon, text, tail, selected, target, other, device });

/// One row of the folder tree (Baum.dc.html); `tag`: its chip and whether it is the accent one ("Persönlich").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub depth: usize,
    pub name: String,
    pub open: bool,
    /// Not the person's to change (drawn grey).
    pub grey: bool,
    pub tag: Option<(String, bool)>,
    pub selected: bool,
}
wire_struct!(TreeRow { depth, name, open, grey, tag, selected });

#[derive(Clone, Debug, PartialEq)]
pub struct TreeLook {
    pub rows: Vec<TreeRow>,
    pub scroll: f32,
}
wire_struct!(TreeLook { rows, scroll });

/// The column at the left: the places, the folder tree, or nothing (F9 and F7 hide them).
#[derive(Clone, Debug, PartialEq)]
pub enum Left {
    None,
    Places(Vec<PlaceRow>),
    Tree(TreeLook),
}

impl Wire for Left {
    fn put(&self, e: &mut Enc) {
        match self {
            Left::None => 0u8.put(e),
            Left::Places(p) => {
                1u8.put(e);
                p.put(e);
            }
            Left::Tree(t) => {
                2u8.put(e);
                t.put(e);
            }
        }
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        match u8::get(d)? {
            0 => Ok(Left::None),
            1 => Ok(Left::Places(Wire::get(d)?)),
            2 => Ok(Left::Tree(Wire::get(d)?)),
            n => Err(WireError(format!("no left column {n}"))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrumbLook {
    pub icon: Option<Ico>,
    pub text: String,
}
wire_struct!(CrumbLook { icon, text });

/// What only this look shows of an item on screen (beside the Windows look's `ItemLook`, one each).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemExtra {
    /// A hidden file shown (italic and muted, Baum.dc.html).
    pub hidden: bool,
    /// `rwxr-x---`; empty while the engine did not say.
    pub rights: String,
    /// A file a job is copying in now (Geteilt.dc.html: faded, dashed, "wird kopiert").
    pub copying: bool,
    /// A folder's size: its entries (`41 Elemente`), empty while not counted.
    pub inside: String,
}
wire_struct!(ItemExtra { hidden, rights, copying, inside });

/// One pane: its crumbs (or the path or search being typed), its items or lines, its status line.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneLook {
    pub crumbs: Vec<CrumbLook>,
    pub edit: Option<FieldLook>,
    pub search: Option<FieldLook>,
    pub items: Items,
    pub extra: Vec<ItemExtra>,
    /// The Papierkorb's list or why the place shows nothing (instead of the items).
    pub lines: Option<(String, Vec<String>)>,
    pub status: String,
    /// The rights column (Baum.dc.html's details).
    pub rights: bool,
}
wire_struct!(PaneLook { crumbs, edit, search, items, extra, lines, status, rights });

/// A row of the information panel: its label, its value, and whether the value is drawn in mono (the place).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InfoRow {
    pub label: String,
    pub value: String,
    pub mono: bool,
}
wire_struct!(InfoRow { label, value, mono });

/// The information panel (Main.dc.html): the preview's icon, the name, the rows (the last in mono: the place).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InfoLook {
    pub icon: Ico,
    /// A picture's preview frame: its thumbnail where it is a JPEG (wave 63), else its icon in the frame, as the
    /// board's HEIC.
    pub picture: bool,
    pub thumb: Option<u64>,
    pub title: String,
    pub rows: Vec<InfoRow>,
    pub open_with: bool,
    pub note: String,
}
wire_struct!(InfoLook { icon, picture, thumb, title, rows, open_with, note });

/// The window's status line (Main, Baum); the split view has a pane's each and the hint line instead.
#[derive(Clone, Debug, PartialEq)]
pub struct BarLook {
    pub count: String,
    pub selection: String,
    pub free: String,
    /// The icon size slider's step (Symbole and Kompakt), else the keys' hint.
    pub slider: Option<usize>,
}
wire_struct!(BarLook { count, selection, free, slider });

/// The copy card in the window's corner (Geteilt.dc.html), a question of the job in the card's style.
#[derive(Clone, Debug, PartialEq)]
pub struct CopyCard {
    pub title: String,
    pub fraction: f32,
    pub left: String,
    pub right: String,
    pub question: Option<QuestionLook>,
    pub lines: Vec<String>,
    pub buttons: Vec<(Btn, String)>,
    pub focus: Option<Hit>,
}
wire_struct!(CopyCard { title, fraction, left, right, question, lines, buttons, focus });

#[derive(Clone, Debug, PartialEq)]
pub struct BitsLook {
    pub size: (i32, i32),
    pub geo: Geo,
    pub back: bool,
    pub forward: bool,
    pub mode: Mode,
    /// The icon size slider's step (1..=5).
    pub step: usize,
    pub split: bool,
    pub hidden: bool,
    pub left: Left,
    pub panes: Vec<PaneLook>,
    pub active: usize,
    pub info: Option<InfoLook>,
    pub bar: Option<BarLook>,
    pub hover: Option<Hit>,
    pub frame: Option<(f32, f32, f32, f32)>,
    pub drag: Option<DragLook>,
    pub menus: Vec<MenuLook>,
    pub props: Option<CardLook>,
    pub note: Option<String>,
    pub card: Option<CopyCard>,
    /// The path's completion under the address (Baum.dc.html) and its highlighted row.
    pub complete: Option<(Vec<String>, Option<usize>)>,
    pub dim: bool,
    /// Wave 63: "Anderes Programm wählen …" (the Windows look's parts, KDE's words).
    pub pick: Option<crate::files_look::PickLook>,
}
wire_struct!(BitsLook {
    size,
    geo,
    back,
    forward,
    mode,
    step,
    split,
    hidden,
    left,
    panes,
    active,
    info,
    bar,
    hover,
    frame,
    drag,
    menus,
    props,
    note,
    card,
    complete,
    dim,
    pick
});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files_wire::{Frames, ToDesk, frame};

    /// Every hit of this look crosses the wire as itself.
    #[test]
    fn every_bits_hit_crosses_the_wire() {
        let all = [
            BitsHit::Place(3),
            BitsHit::Eject(9),
            BitsHit::Crumb(1),
            BitsHit::View(Mode::Tiles),
            BitsHit::Split,
            BitsHit::Search,
            BitsHit::Menu,
            BitsHit::Hidden,
            BitsHit::Slider(5),
            BitsHit::OpenWith,
            BitsHit::Tree(14),
            BitsHit::Twist(2),
            BitsHit::Complete(1),
            BitsHit::Other,
        ];
        for h in all {
            let mut e = Enc::default();
            Hit::Bits(h).put(&mut e);
            let mut d = Dec::new(&e.0);
            assert_eq!(Hit::get(&mut d), Ok(Hit::Bits(h)));
        }
        assert_eq!(BitsHit::of_code(14, 0), None);
        assert_eq!(BitsHit::of_code(3, 9), None, "no mode 9");
    }

    /// A whole look of the Geteilt board crosses as the frame the compositor reads.
    #[test]
    fn a_bits_look_crosses_the_wire_whole() {
        let look = crate::files_bits_test_fix::split_look();
        let mut f = Frames::default();
        let bytes = frame(&ToDesk::Bits(Box::new(look.clone())));
        f.fill(&mut &bytes[..]).expect("read");
        match f.next::<ToDesk>() {
            Some(Ok(ToDesk::Bits(l))) => assert_eq!(*l, look),
            other => panic!("not the look: {other:?}"),
        }
    }
}
