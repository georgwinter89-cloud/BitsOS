//! Wave 62: the file dialog's pointer and keys before the view's. The replace question is modal (only its two
//! answers act; Tab and the arrows walk them, Enter takes the focused or the proposed Ja, Esc says no); an open
//! dropdown takes the arrows, Enter and Esc; Esc cancels the dialog unless a field, a menu or a question of the
//! view closes first; Enter in the name field takes it as the primary button does; Tab goes between the list and
//! the name field. A button acts on its release over the same part, as the view's do.

use smithay::input::keyboard::Keysym as K;

use crate::files_dialog::{Drop, OFF, ON};
use crate::files_dialog_look::DHit;
use crate::files_input::BTN_LEFT;
use crate::files_model::{Cmd, Focus, View};

impl View {
    /// The dialog's part at (x, y) of the window's content (design px); None: the view's.
    pub fn dialog_hit(&self, x: f32, y: f32) -> Option<DHit> {
        let look = self.dialog_look()?;
        let m = crate::files_layout::Metrics::new(&look.geo);
        crate::files_dialog_layout::layout(&look, &m).hit(x, y)
    }

    pub fn dialog_motion(&mut self, x: f32, y: f32) -> bool {
        let h = self.dialog_hit(x, y);
        let Some(d) = self.dialog.as_deref_mut() else { return false };
        d.hover = h;
        if let (Some((_, hl)), Some(DHit::Entry(i))) = (&mut d.drop, h) {
            *hl = Some(i);
        }
        h.is_some()
    }

    /// A press: Some when the dialog took it (the view gets none of it).
    pub fn dialog_press(&mut self, x: f32, y: f32, button: u32) -> Option<Vec<Cmd>> {
        let h = self.dialog_hit(x, y);
        let d = self.dialog.as_deref_mut()?;
        let Some(h) = h else {
            // A press outside an open dropdown closes it and does nothing else.
            return d.drop.take().map(|_| Vec::new());
        };
        if button != BTN_LEFT {
            return Some(Vec::new());
        }
        d.pressed = Some(h);
        match h {
            DHit::Name => {
                d.drop = None;
                self.focus = Focus::Name;
                self.address = None;
            }
            DHit::Filter | DHit::Choice(_) => {
                let which = if let DHit::Choice(i) = h { Drop::Choice(i) } else { Drop::Filter };
                d.pressed = None;
                // A check box turns over; a list opens (or closes again).
                if let DHit::Choice(i) = h
                    && d.req.opts.choices.get(i).is_some_and(|c| c.options.is_empty())
                {
                    let p = &mut d.picks[i];
                    *p = if p == ON { OFF.into() } else { ON.into() };
                    return Some(Vec::new());
                }
                d.drop = if d.drop.is_some_and(|(w, _)| w == which) { None } else { Some((which, None)) };
            }
            DHit::Entry(i) => {
                d.pressed = None;
                return Some(self.dialog_pick(i));
            }
            DHit::Accept | DHit::Cancel | DHit::Yes | DHit::No | DHit::Panel => {}
        }
        Some(Vec::new())
    }

    /// A release: the button pressed acts when the pointer is still on it; one over the dialog's parts is its
    /// own (None: the view's, as the end of a drag there).
    pub fn dialog_release(&mut self, x: f32, y: f32, button: u32) -> Option<Vec<Cmd>> {
        let h = self.dialog_hit(x, y);
        let d = self.dialog.as_deref_mut()?;
        let Some(pressed) = d.pressed.take() else { return h.map(|_| Vec::new()) };
        if button != BTN_LEFT || h != Some(pressed) {
            return Some(Vec::new());
        }
        Some(self.dialog_act(pressed))
    }

    fn dialog_act(&mut self, h: DHit) -> Vec<Cmd> {
        match h {
            DHit::Accept => self.dialog_accept(),
            DHit::Cancel => self.dialog_cancel(),
            DHit::Yes => self.dialog_replace_answer(true),
            DHit::No => self.dialog_replace_answer(false),
            _ => Vec::new(),
        }
    }

    /// Entry `i` of the open dropdown taken: the filter (the listing shows what it lets through) or the option.
    fn dialog_pick(&mut self, i: usize) -> Vec<Cmd> {
        let d = self.dlg_mut();
        match d.drop.take() {
            Some((Drop::Filter, _)) if i < d.req.opts.filters.len() => {
                d.filter = Some(i);
                self.with_sel(|sel, names| sel.keep_only(names));
            }
            Some((Drop::Choice(c), _)) => {
                if let (Some(opt), Some(p)) = (d.req.opts.choices.get(c).and_then(|ch| ch.options.get(i)), d.picks.get_mut(c)) {
                    *p = opt.0.clone();
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// A key: Some when the dialog took it.
    pub fn dialog_key(&mut self, sym: K) -> Option<Vec<Cmd>> {
        let d = self.dialog.as_deref_mut()?;
        if let Some(r) = &mut d.replace {
            return Some(match sym {
                K::Escape => self.dialog_replace_answer(false),
                K::Return | K::KP_Enter | K::space => {
                    let no = r.focus_no.unwrap_or(false);
                    self.dialog_replace_answer(!no)
                }
                K::Tab | K::ISO_Left_Tab | K::Left | K::Right | K::Up | K::Down | K::KP_Left | K::KP_Right | K::KP_Up | K::KP_Down => {
                    r.focus_no = Some(!r.focus_no.unwrap_or(false));
                    Vec::new()
                }
                _ => Vec::new(),
            });
        }
        if d.trashing.is_some() || d.answered {
            return Some(Vec::new());
        }
        if let Some((which, hl)) = d.drop {
            let n = d.entries(which).len();
            return Some(match sym {
                K::Escape => {
                    d.drop = None;
                    Vec::new()
                }
                K::Return | K::KP_Enter => match hl {
                    Some(i) => self.dialog_pick(i),
                    None => {
                        d.drop = None;
                        Vec::new()
                    }
                },
                K::Down | K::KP_Down | K::Up | K::KP_Up if n > 0 => {
                    let down = matches!(sym, K::Down | K::KP_Down);
                    let at = hl.map_or(if down { 0 } else { n - 1 }, |i| if down { (i + 1) % n } else { (i + n - 1) % n });
                    d.drop = Some((which, Some(at)));
                    Vec::new()
                }
                _ => Vec::new(),
            });
        }
        if self.asks() || self.menu.is_some() || self.props.is_some() {
            return None;
        }
        match (sym, self.focus) {
            (K::Escape, Focus::List | Focus::Name) => Some(self.dialog_cancel()),
            (K::Return | K::KP_Enter, Focus::Name) => Some(self.dialog_accept()),
            (K::Tab | K::ISO_Left_Tab, Focus::List) => {
                self.focus = Focus::Name;
                Some(Vec::new())
            }
            (K::Tab | K::ISO_Left_Tab, Focus::Name) => {
                self.focus = Focus::List;
                Some(Vec::new())
            }
            _ => None,
        }
    }
}
