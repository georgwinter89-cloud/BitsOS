//! A program window as a page of bitscomp's: its state beside the line (scroll offsets, the field being edited,
//! the questions answered, the pictures), the layout kept for clicks, the image kept until something it shows
//! changes, the geometry the program was told last, and the question of its look shown with page_confirm's
//! dialog, with the program's name under it so it never passes for BitsOS's own.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use progwin::{Event, Node};
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;

use crate::deco::image_a;
use crate::header::px_rect;
use crate::layout::Rect;
use crate::page::Part;
use crate::pwin::image::Pic;
use crate::pwin::lay::{self, Laid, M};
use crate::render::{CompElement, CompRenderer};
use crate::state::App;

/// What a page window of kind `Program` is: the window's id (its line's) and its app id (the library entry's).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Of {
    pub window: String,
    pub app_id: String,
}

/// The page's words after `program` in its argv: window id, app id, title.
pub fn of_argv(rest: &[&str]) -> Option<(Of, String)> {
    match rest {
        [window, app_id, title, ..] => Some((Of { window: window.to_string(), app_id: app_id.to_string() }, title.to_string())),
        _ => None,
    }
}

/// The field being edited as drawn: its part id, the text typed so far and the text before the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editing {
    pub id: String,
    pub text: String,
    pub before: String,
}

/// What the cached image was drawn from.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    era: u64,
    theme: u64,
    content: Rect,
    hover: Option<Rect>,
    edit: Option<Editing>,
    dialog: Option<(crate::page_confirm::Dialog, Option<Part>)>,
}

#[derive(Default)]
pub struct Win {
    /// Scroll offsets by area id ("" the window's own).
    pub scroll: HashMap<String, i32>,
    /// The field being edited (the page's `edit` holds its text).
    pub edit: Option<String>,
    /// Questions answered and not asked again since (a new look or a patch of the question asks again).
    pub answered: HashSet<String>,
    /// When the question shown now appeared, and which.
    pub asked: Option<(String, std::time::Duration)>,
    pub wraps: HashMap<String, (i32, Vec<String>)>,
    pub pics: HashMap<String, Pic>,
    /// Counts the changes of what the window shows.
    pub era: u64,
    /// The layout of the last frame: content, generation, theme generation.
    pub laid: Option<(Rect, u64, u64, Laid)>,
    /// Its page window started (pwin_spawned); when that window is gone, the line ends.
    pub opened: bool,
    /// The geometry the program was told last.
    pub told: Option<(i32, i32, u32, bool)>,
    /// The part whose picture the picture thread has now: one per window, the others wait in `pics` and go one by
    /// one when it is done (image.rs).
    pub decoding: Option<String>,
    image: Option<(Key, MemoryRenderBuffer)>,
}

impl Win {
    pub fn changed(&mut self) {
        self.era += 1;
        self.wraps.clear();
    }

    /// The pictures as the layout sees them.
    fn lay_pics(&self) -> HashMap<String, lay::Pic> {
        self.pics
            .iter()
            .map(|(id, p)| {
                let l = match p {
                    Pic::Waiting(_) => lay::Pic::Waiting,
                    Pic::Ready(_, a) => lay::Pic::Ready(a.w, a.h),
                    Pic::Failed(_) => lay::Pic::Failed,
                };
                (id.clone(), l)
            })
            .collect()
    }

    fn ready_pics(&self) -> HashMap<String, Arc<crate::icon_png::Argb>> {
        self.pics.iter().filter_map(|(id, p)| if let Pic::Ready(_, a) = p { Some((id.clone(), a.clone())) } else { None }).collect()
    }
}

/// The question of a look: the first `confirm` part not answered.
pub fn question<'a>(n: &'a Node, answered: &HashSet<String>) -> Option<&'a Node> {
    match n {
        Node::Confirm { id, .. } if !answered.contains(id) => Some(n),
        _ => n.children().iter().find_map(|c| question(c, answered)),
    }
}

/// The dialog of a question, the program's name under its lines.
pub fn dialog(q: &Node, name: &str) -> Option<crate::page_confirm::Dialog> {
    let Node::Confirm { title, lines, ok, .. } = q else { return None };
    let mut lines = lines.clone();
    lines.push(format!("Eine Frage des Programms „{name}“."));
    Some(crate::page_confirm::plain(title.clone(), lines, ok))
}

impl App {
    /// The window id of page `pid` when it is a program window.
    pub(crate) fn pwin_window_of(&self, pid: u32) -> Option<&str> {
        self.pages.by_pid.get(&pid)?.prog.as_ref().map(|o| o.window.as_str())
    }

    /// The window showing program window `window` (in any room, minimised or not).
    pub(crate) fn pwin_shown(&self, window: &str) -> Option<crate::win::Window> {
        self.all_windows().into_iter().find(|w| self.page_pid(w).is_some_and(|p| self.pwin_window_of(p) == Some(window)))
    }

    /// The line showing in page `pid`.
    pub(crate) fn pwin_no_of(&self, pid: u32) -> Option<u64> {
        let w = self.pwin_window_of(pid)?;
        self.pwin.links.iter().find(|l| l.shown.as_ref().is_some_and(|a| a.window == w)).map(|l| l.no)
    }

    /// The page showing line `no`.
    pub(crate) fn pwin_page_of(&self, no: u64) -> Option<u32> {
        let w = self.pwin.link(no)?.shown.as_ref()?.window.clone();
        self.pages.by_pid.iter().find(|(_, s)| s.prog.as_ref().is_some_and(|o| o.window == w)).map(|(p, _)| *p)
    }

    /// A program window's page started: one whose line is gone (or never was) closes at once.
    pub(crate) fn pwin_spawned(&mut self, pid: u32) {
        let Some(no) = self.pwin_no_of(pid) else {
            eprintln!("bitscomp: program window {pid} has no program on its line: it closes");
            if let Some(w) = self.all_windows().into_iter().find(|w| self.page_pid(w) == Some(pid)) {
                crate::xwm::close(&w);
            }
            return;
        };
        if let Some(l) = self.pwin.link_mut(no) {
            l.win.opened = true;
        }
        self.pwin_sync_dialog(no);
    }

    /// Lines whose window was closed: the program gets `closed`, then the line ends.
    pub(crate) fn pwin_pages_gone(&mut self) {
        let gone: Vec<u64> = self.pwin.links.iter().filter(|l| l.win.opened).map(|l| l.no).filter(|no| self.pwin_page_of(*no).is_none()).collect();
        for no in gone {
            self.pwin_send(no, Event::Closed);
            self.pwin_end(no, crate::pwin::link::End::Clean);
        }
    }

    /// The page's dialog follows the look's question (a new question starts on "Abbrechen").
    pub(crate) fn pwin_sync_dialog(&mut self, no: u64) {
        let Some(pid) = self.pwin_page_of(no) else { return };
        let Some(l) = self.pwin.link_mut(no) else { return };
        let name = l.shown.as_ref().map_or(String::new(), |a| a.name.clone());
        let q = l.line.look().and_then(|look| question(&look.root, &l.win.answered)).map(|q| (q.id().to_string(), dialog(q, &name)));
        let Some(s) = self.pages.by_pid.get_mut(&pid) else { return };
        match q {
            Some((id, Some(d))) => {
                let same = s.confirm.as_ref().is_some_and(|c| c.title == d.title && c.lines == d.lines && c.ok == d.ok);
                if !same || l.win.asked.as_ref().is_none_or(|(a, _)| *a != id) {
                    s.confirm = Some(d);
                    l.win.asked = Some((id, crate::pacer::now()));
                }
            }
            _ => {
                if l.win.asked.take().is_some() {
                    s.confirm = None;
                }
            }
        }
        self.needs_frame = true;
    }

    /// A yes that comes right after the program's question appeared was not meant for it.
    pub(crate) fn pwin_yes_early(&self, pid: u32) -> bool {
        let Some(no) = self.pwin_no_of(pid) else { return false };
        self.pwin.link(no).and_then(|l| l.win.asked.as_ref()).is_some_and(|(_, at)| crate::sys_act::early(*at, crate::pacer::now()))
    }

    /// The answer to the question shown: it goes to the program; the dialog stays closed until it asks again. A yes
    /// that is not from Georg's own mouse or keyboard (MCP, ui_act, the control socket) is none: the question
    /// stays, its yes armed anew, and the notice line says why (Georg 08.12.: the agent desktop acts only with his
    /// keyboard release); a no from anywhere counts.
    pub(crate) fn pwin_confirmed(&mut self, pid: u32, ok: bool) {
        let Some(no) = self.pwin_no_of(pid) else { return };
        if ok && !self.pages.real {
            eprintln!("bitscomp: program window {pid}: a yes by injected input refused");
            if let Some(l) = self.pwin.link_mut(no) {
                l.win.asked = None;
            }
            self.pwin_sync_dialog(no);
            return self.notice(crate::ki_ask::REAL_INPUT.to_string());
        }
        let Some(l) = self.pwin.link_mut(no) else { return };
        let Some((id, _)) = l.win.asked.take() else { return };
        l.win.answered.insert(id.clone());
        l.win.changed();
        self.pwin_send(no, Event::Answered { id, ok });
        self.pwin_sync_dialog(no);
    }

    /// The layout of line `no` in content `c`, kept while nothing it depends on changes.
    pub(crate) fn pwin_lay(&mut self, no: u64, c: Rect) -> Option<&Laid> {
        let m = M::of(&self.theme);
        let theme = self.theme_gen;
        let l = self.pwin.link_mut(no)?;
        let fresh = l.win.laid.as_ref().is_some_and(|(lc, g, t, _)| *lc == c && *g == l.win.era && *t == theme);
        if !fresh {
            let pics = l.win.lay_pics();
            let root = &l.line.look()?.root;
            let mut ins = lay::Ins { scroll: &l.win.scroll, pics: &pics, wraps: &mut l.win.wraps };
            let laid = lay::lay(root, c, &m, &mut ins);
            l.win.laid = Some((c, l.win.era, theme, laid));
        }
        l.win.laid.as_ref().map(|(.., laid)| laid)
    }

    /// The program's window `pid` drawn over its content `c`; the program learns a new size or theme first.
    pub fn pwin_elements<R: CompRenderer>(&mut self, renderer: &mut R, pid: u32, c: Rect) -> Vec<CompElement<R>> {
        let Some(no) = self.pwin_no_of(pid) else { return Vec::new() };
        self.pwin_tell(no, c);
        let t = self.theme.clone();
        let hover = match self.desk.hover {
            Some(crate::desk::Spot::Page(p, part)) if p == pid => Some(part),
            _ => None,
        };
        let s = self.pages.by_pid.get(&pid);
        let typed = s.and_then(|s| s.edit.as_ref()).filter(|(p, _)| *p == Part::WinField).map(|(_, e)| (e.text.clone(), e.before().to_string()));
        let dialog = s.and_then(|s| s.confirm.clone()).map(|d| (d, hover.filter(|p| matches!(p, Part::DialogOk | Part::DialogCancel))));
        if self.pwin_lay(no, c).is_none() {
            return Vec::new();
        }
        let m = M::of(&t);
        let Some(l) = self.pwin.link_mut(no) else { return Vec::new() };
        let Some((.., laid)) = l.win.laid.as_ref() else { return Vec::new() };
        let hover_r = match hover {
            Some(Part::Win(i)) if dialog.is_none() => laid.hits.get(i).map(|h| h.1),
            _ => None,
        };
        let edit = typed.and_then(|(text, before)| l.win.edit.clone().map(|id| Editing { id, text, before }));
        let key = Key { era: l.win.era, theme: self.theme_gen, content: c, hover: hover_r, edit: edit.clone(), dialog: dialog.clone() };
        if l.win.image.as_ref().is_none_or(|(k, _)| *k != key) {
            let pics = l.win.ready_pics();
            let look = crate::pwin::draw::Look {
                laid,
                hover: hover_r,
                edit: edit.as_ref(),
                dialog: dialog.as_ref().map(|(d, h)| (d, *h)),
                pics: &pics,
            };
            let canvas = crate::pwin::draw::draw(&look, &t, &m);
            l.win.image = Some((key, canvas.into_buffer()));
        }
        let buf = &l.win.image.as_ref().unwrap().1;
        let p = px_rect(c, t.scale);
        image_a(renderer, buf, c, (p.w, p.h), t.scale, 1.0).into_iter().collect()
    }

    /// The window's size and theme to the program when they changed.
    pub(crate) fn pwin_tell(&mut self, no: u64, c: Rect) {
        let g = (c.w, c.h, (self.theme.scale * 100.0).round() as u32, self.theme.dark);
        let Some(l) = self.pwin.link_mut(no) else { return };
        if l.win.told == Some(g) {
            return;
        }
        l.win.told = Some(g);
        self.pwin_send(no, Event::Geometry { width: g.0.max(0) as u32, height: g.1.max(0) as u32, scale_percent: g.2, dark: g.3 });
    }

    /// The part of program window `pid` at (x, y) of content `c`, by the layout of the last frame.
    pub(crate) fn pwin_hit(&self, pid: u32, c: Rect, x: f64, y: f64) -> Option<Part> {
        if !c.contains(x, y) {
            return None;
        }
        let l = self.pwin.link(self.pwin_no_of(pid)?)?;
        let Some((.., laid)) = l.win.laid.as_ref().filter(|(lc, ..)| *lc == c) else { return Some(Part::Body) };
        Some(laid.hits.iter().position(|(_, r)| r.contains(x, y)).map_or(Part::Body, Part::Win))
    }
}
