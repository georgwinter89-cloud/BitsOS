//! Wave 62: what the file dialog shows beside its view, as the process sends it to bitscomp (files_wire
//! `ToDesk::Dialog`): the foot under the view (the name field, the file type, the program's choices, the two
//! buttons), the open dropdown and the replace question. Data only: files_dialog_layout places it in the window's
//! whole content (the view's look is laid out in the part above the foot), files_dialog_draw draws it.

use crate::files_dialog::{Dialog, Drop};
use crate::files_dialog_words as words;
use crate::files_look::{Btn, CopyLook, EntryLook, FieldLook, Hit, Mark, MenuLook};
use crate::files_model::{Focus, View};
use crate::files_wire::{Dec, Enc, Geo, Wire, WireError};
use crate::wire_struct;

/// What lies under a point of the dialog's own parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DHit {
    Name,
    Filter,
    Choice(usize),
    Accept,
    Cancel,
    /// Entry `i` of the open dropdown.
    Entry(usize),
    /// The replace question's answers.
    Yes,
    No,
    /// The foot, the dropdown or the question elsewhere (it takes the press so nothing under it does).
    Panel,
}

impl Wire for DHit {
    fn put(&self, e: &mut Enc) {
        let (tag, i): (u8, usize) = match *self {
            DHit::Name => (0, 0),
            DHit::Filter => (1, 0),
            DHit::Choice(i) => (2, i),
            DHit::Accept => (3, 0),
            DHit::Cancel => (4, 0),
            DHit::Entry(i) => (5, i),
            DHit::Yes => (6, 0),
            DHit::No => (7, 0),
            DHit::Panel => (8, 0),
        };
        tag.put(e);
        i.put(e);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        Ok(match (u8::get(d)?, usize::get(d)?) {
            (0, _) => DHit::Name,
            (1, _) => DHit::Filter,
            (2, i) => DHit::Choice(i),
            (3, _) => DHit::Accept,
            (4, _) => DHit::Cancel,
            (5, i) => DHit::Entry(i),
            (6, _) => DHit::Yes,
            (7, _) => DHit::No,
            (8, _) => DHit::Panel,
            (n, _) => return Err(WireError(format!("no dialog hit {n}"))),
        })
    }
}

/// A choice of the program: its label, the option shown, or (a check box) whether it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceLook {
    pub label: String,
    pub value: String,
    pub check: Option<bool>,
}
wire_struct!(ChoiceLook { label, value, check });

#[derive(Clone, Debug, PartialEq)]
pub struct DialogLook {
    /// The BitsOS look's sizes and words (else Explorer's).
    pub bits: bool,
    /// The window's whole content (logical px) and the drawing numbers.
    pub size: (i32, i32),
    pub geo: Geo,
    /// The foot's rows, top to bottom (files_dialog_layout::rows_of: which controls share a row in this look).
    pub rows: Vec<crate::files_dialog_layout::Row>,
    /// The name field (every mode has one): its label and the field.
    pub name: (String, FieldLook),
    /// The file type list: its label and the filter shown; None when the program gave no filter or a folder is
    /// chosen (a folder dialog lists every folder, `Dialog::shows`).
    pub filter: Option<(String, String)>,
    pub choices: Vec<ChoiceLook>,
    pub accept: (String, bool),
    pub cancel: String,
    /// The open dropdown: which control it belongs to and its entries.
    pub drop: Option<(DHit, MenuLook)>,
    pub ask: Option<CopyLook>,
    pub hover: Option<DHit>,
}
wire_struct!(DialogLook { bits, size, geo, rows, name, filter, choices, accept, cancel, drop, ask, hover });

fn entry(text: &str, on: bool) -> EntryLook {
    EntryLook { text: Some(text.into()), icon: None, swatch: None, key: String::new(), sub: false, strong: false, muted: false, enabled: true, mark: if on { Mark::RadioOn } else { Mark::Radio }, open: false }
}

impl Dialog {
    /// The entries of dropdown `which`: the filters by name, a choice's options by label.
    pub fn entries(&self, which: Drop) -> Vec<EntryLook> {
        match which {
            Drop::Filter => self.req.opts.filters.iter().enumerate().map(|(i, f)| entry(&f.name, self.filter == Some(i))).collect(),
            Drop::Choice(c) => self.req.opts.choices.get(c).map_or_else(Vec::new, |ch| ch.options.iter().map(|(id, label)| entry(label, self.picks.get(c) == Some(id))).collect()),
        }
    }
}

impl View {
    /// The dialog's look (None before bitscomp told its drawing numbers, or outside a dialog); the open
    /// dropdown opens under its control as the foot's layout places it.
    pub fn dialog_look(&self) -> Option<DialogLook> {
        let d = self.dialog.as_deref()?;
        let geo = self.geo.clone()?;
        let name = (words::name_label(d).to_string(), d.name.look(self.focus == Focus::Name));
        let filter = d.lists_filters().then(|| (words::filter_label(d).to_string(), d.active_filter().map_or_else(String::new, |f| f.name.clone())));
        let choices = d
            .req
            .opts
            .choices
            .iter()
            .zip(&d.picks)
            .map(|(c, p)| ChoiceLook {
                label: c.label.clone(),
                value: c.options.iter().find(|o| o.0 == *p).map_or_else(String::new, |o| o.1.clone()),
                check: c.options.is_empty().then(|| p == crate::files_dialog::ON),
            })
            .collect();
        let accept = (words::accept(d), !d.answered && d.trashing.is_none());
        let rows = crate::files_dialog_layout::rows_of(self.bits.is_some(), d);
        let mut look = DialogLook {
            bits: self.bits.is_some(),
            rows,
            size: d.win,
            geo,
            name,
            filter,
            choices,
            accept,
            cancel: words::CANCEL.into(),
            drop: None,
            ask: self.dialog_ask_look(d),
            hover: d.hover,
        };
        if let Some((which, hl)) = d.drop {
            let control = match which {
                Drop::Filter => DHit::Filter,
                Drop::Choice(i) => DHit::Choice(i),
            };
            let m = crate::files_layout::Metrics::new(&look.geo);
            let foot = crate::files_dialog_layout::layout(&look, &m);
            let r = foot.control(control)?;
            let mut entries = d.entries(which);
            if let Some(e) = hl.and_then(|i| entries.get_mut(i)) {
                e.open = true;
            }
            look.drop = Some((control, MenuLook { x: r.x, y: r.bottom() + 4.0, w: r.w.max(crate::files_menu::SUB_W), entries }));
        }
        Some(look)
    }

    /// The replace question in the copy window's form (the Windows look's "Endgültig löschen?" box): the name
    /// asked now, the look's words, its two answers.
    fn dialog_ask_look(&self, d: &Dialog) -> Option<CopyLook> {
        let r = d.replace.as_ref()?;
        let now = r.asked.first()?;
        let w = words::replace(d.look, &bitsfiles::shown_file(now));
        let focus = r.focus_no.map(|no| Hit::Button(if no { Btn::No } else { Btn::Yes }));
        Some(CopyLook {
            title: w.title,
            state: String::new(),
            waits: true,
            from_to: Vec::new(),
            fraction: 0.0,
            left: String::new(),
            right: String::new(),
            question: None,
            lines: w.lines,
            buttons: vec![(Btn::Yes, w.yes), (Btn::No, w.no)],
            focus,
        })
    }
}
