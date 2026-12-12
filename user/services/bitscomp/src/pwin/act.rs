//! What Georg does in a program window, as events for the program: a click on one of its parts (by the layout
//! of the frame he saw), the text of its field while he types and on Enter, the wheel over its scroll areas
//! (bitscomp scrolls them itself and tells nobody), and every other key while the window has the focus. A key
//! that is a desktop shortcut never gets here (input.rs takes those first), so a program cannot hold one.

use progwin::Event;
use smithay::input::keyboard::{Keysym, ModifiersState};

use crate::page::Part;
use crate::pwin::lay::Hit;
use crate::state::App;

/// A key's name as the program gets it: xkbcommon's own (`a`, `Return`, `XF86Back`, `U1F600`).
pub fn key_name(sym: Keysym) -> String {
    smithay::input::keyboard::xkb::keysym_get_name(sym)
}

impl App {
    /// A click on program window `pid`'s part.
    pub(crate) fn pwin_act(&mut self, pid: u32, part: Part) {
        let Some(no) = self.pwin_no_of(pid) else { return };
        match part {
            Part::DialogOk => self.page_dialog_close(pid, true),
            Part::DialogCancel => self.page_dialog_close(pid, false),
            Part::Win(i) => {
                let hit = self.pwin.link(no).and_then(|l| l.win.laid.as_ref()).and_then(|(.., laid)| laid.hits.get(i)).map(|h| h.0.clone());
                let e = match hit {
                    Some(Hit::Press(id)) => Event::Pressed { id },
                    Some(Hit::Row(id, row)) => Event::RowChosen { id, row },
                    Some(Hit::Tab(id, index)) => Event::TabChosen { id, index },
                    Some(Hit::Toggle(id, on)) => Event::Toggled { id, on },
                    Some(Hit::Field(id)) => return self.pwin_edit_begin(pid, no, id),
                    None => return,
                };
                self.pwin_send(no, e);
            }
            _ => {}
        }
    }

    fn pwin_edit_begin(&mut self, pid: u32, no: u64, id: String) {
        let Some(l) = self.pwin.link_mut(no) else { return };
        let now = match l.line.look().and_then(|k| k.root.find(&id)) {
            Some(progwin::Node::Field { text, .. }) => text.clone(),
            _ => String::new(),
        };
        l.win.edit = Some(id);
        self.page_edit_begin(pid, Part::WinField, now);
    }

    /// The edited field's text changed: the program gets it.
    pub(crate) fn pwin_typed(&mut self, pid: u32) {
        if let Some((no, id, text)) = self.pwin_field(pid) {
            self.pwin_send(no, Event::FieldChanged { id, text });
        }
    }

    /// Enter in the field: the program gets its text as given.
    pub(crate) fn pwin_commit(&mut self, pid: u32, text: String) {
        let Some(no) = self.pwin_no_of(pid) else { return };
        let Some(id) = self.pwin.link_mut(no).and_then(|l| l.win.edit.take()) else { return };
        self.pwin_send(no, Event::FieldSubmitted { id, text });
    }

    fn pwin_field(&self, pid: u32) -> Option<(u64, String, String)> {
        let no = self.pwin_no_of(pid)?;
        let id = self.pwin.link(no)?.win.edit.clone()?;
        let text = self.pages.by_pid.get(&pid)?.edit.as_ref().filter(|(p, _)| *p == Part::WinField)?.1.text.clone();
        Some((no, id, text))
    }

    /// The wheel over program window `pid`: the innermost scroll area under the pointer moves.
    pub(crate) fn pwin_wheel(&mut self, pid: u32, steps: f64) {
        let Some(no) = self.pwin_no_of(pid) else { return };
        let (x, y) = (self.pointer.x, self.pointer.y);
        let Some(l) = self.pwin.link_mut(no) else { return };
        let Some((.., laid)) = l.win.laid.as_ref() else { return };
        let Some(a) = laid.areas.iter().rev().find(|a| a.view.contains(x, y)).cloned() else { return };
        let off = l.win.scroll.entry(a.id).or_insert(0);
        let before = *off;
        *off = (*off + (steps * crate::page_app::WHEEL_STEP as f64).round() as i32).clamp(0, a.max);
        if *off != before {
            l.win.era += 1;
            self.needs_frame = true;
        }
    }

    /// The focused program window's key when nothing of the desktop's took it; true: it went to the program.
    pub(crate) fn pwin_key(&mut self, sym: Keysym, mods: &ModifiersState) -> bool {
        let Some(pid) = self.ws.focused().and_then(|w| self.page_pid(w)) else { return false };
        self.pwin_key_to(pid, sym, mods)
    }

    /// A key for page `pid`: its program gets it when `pid` is a program window; true: it went there.
    pub(crate) fn pwin_key_to(&mut self, pid: u32, sym: Keysym, mods: &ModifiersState) -> bool {
        let Some(no) = self.pwin_no_of(pid) else { return false };
        let text = sym.key_char().filter(|c| !c.is_control()).map(String::from).unwrap_or_default();
        self.pwin_send(no, Event::Key { key: key_name(sym), text, ctrl: mods.ctrl, alt: mods.alt, shift: mods.shift });
        true
    }
}
