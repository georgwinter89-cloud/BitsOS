//! Wave 61: the view's state as the BitsOS look the compositor draws (files_bits_look): the tool row's state, the
//! places or the tree, each pane (the parked one swapped in for the moment it is described), the information
//! panel, the status line, and what floats. The items themselves are described as the Windows look describes them
//! (`View::items`): one view, two looks.

use std::time::Instant;

use crate::files_bits::Bits;
use crate::files_bits_layout::{Flags, Side, areas};
use crate::files_bits_layout_panes::{Shape, pane};
use crate::files_bits_look::{BarLook, BitsLook, CopyCard, CrumbLook, InfoLook, InfoRow, ItemExtra, Left, PaneLook, TreeLook};
use crate::files_bits_text as bw;
use crate::files_jobs::JobView;
use crate::files_layout::{Metrics, R};
use crate::files_layout_body::Grid;
use crate::files_look::{DragLook, Hit, Ico, Mode};
use crate::files_model::{Focus, Place, Press, View};
use crate::files_text as words;

/// `rwxr-x---` of a mode's lower nine bits (the set-id and sticky bits as `ls -l` writes them).
pub fn rights(mode: u32) -> String {
    let mut s: Vec<char> =
        "rwxrwxrwx".chars().enumerate().map(|(i, c)| if mode & (0o400 >> i) != 0 { c } else { '-' }).collect();
    for (bit, at, on, off) in [(0o4000, 2, 's', 'S'), (0o2000, 5, 's', 'S'), (0o1000, 8, 't', 'T')] {
        if mode & bit != 0 {
            s[at] = if s[at] == 'x' { on } else { off };
        }
    }
    s.into_iter().collect()
}

impl View {
    pub fn bits_flags(&self) -> Flags {
        let b = self.b();
        let left = if b.tree_on {
            Side::Tree
        } else if b.places {
            Side::Places
        } else {
            Side::None
        };
        Flags { split: b.split(), left, info: b.info }
    }

    fn shape(&self) -> Shape {
        Shape { mode: self.mode, paned: self.b().split(), step: self.b().slider }
    }

    /// The pane the view works on, laid out (None before the compositor told the drawing numbers).
    pub fn bits_pane(&self) -> Option<crate::files_bits_layout_panes::PaneBox> {
        let m = Metrics::new(self.geo.as_ref()?);
        let (w, h) = crate::files_layout::design_size(self.size, &m);
        let a = areas(w, h, self.bits_flags());
        let r = *a.panes.get(self.b().side)?;
        Some(pane(r, self.shape(), self.rights_shown()))
    }

    pub fn bits_grid(&self) -> Option<Grid> {
        self.bits_pane().map(|p| p.grid)
    }

    /// Baum.dc.html's rights column: in the details of a pane alone.
    fn rights_shown(&self) -> bool {
        self.mode == Mode::Details && !self.b().split()
    }

    /// The pane the view holds now, as drawn (`active`: its fields have the keys).
    fn pane_look(&self, active: bool) -> PaneLook {
        let crumbs: Vec<CrumbLook> = self.bits_crumbs().into_iter().map(|(c, _)| c).collect();
        let edit = self.address.as_ref().map(|f| f.look(active && self.focus == Focus::Address));
        let searching = (active && self.focus == Focus::Search) || !self.search.text().is_empty();
        let search = searching.then(|| self.search.look(active && self.focus == Focus::Search));
        let items = self.items(self.grid());
        let shown = self.shown();
        let facts = self.facts();
        let copying = self.copying_now();
        let extra = shown[items.first..items.first + items.items.len()]
            .iter()
            .map(|e| ItemExtra {
                hidden: e.hidden,
                rights: facts.and_then(|f| f.modes.get(&e.name.raw)).map_or_else(String::new, |m| rights(*m)),
                copying: copying.as_deref() == Some(e.path.as_path()),
                inside: facts
                    .and_then(|f| f.inside.get(&e.name.raw))
                    .map_or_else(String::new, |c| words::elements(c.of(self.show_hidden))),
            })
            .collect();
        let lines = match &self.place {
            Place::Trash => Some((words::TRASH.to_string(), self.trash_lines())),
            _ => None,
        };
        PaneLook { crumbs, edit, search, items, extra, lines, status: self.pane_status(), rights: self.rights_shown() }
    }

    /// The file a job is copying into the folder shown, now (Geteilt.dc.html's "wird kopiert").
    fn copying_now(&self) -> Option<std::path::PathBuf> {
        let dir = self.folder()?;
        let j = self.jobs.iter().find(|j| j.end.is_none() && j.to.as_deref() == Some(dir))?;
        let name = j.progress.current.as_ref()?.file_name()?;
        Some(dir.join(name))
    }

    /// The count of the folder, with hidden files shown how many of them, and the selection.
    fn counts(&self) -> (String, String) {
        let shown = self.shown();
        let folders = shown.iter().filter(|e| e.folder_like()).count();
        let hidden = self.show_hidden.then(|| shown.iter().filter(|e| e.hidden).count());
        let sel = self.selected();
        let files: Vec<_> = sel.iter().filter(|e| !e.folder_like()).collect();
        let bytes = (!files.is_empty()).then(|| files.iter().map(|e| e.size).sum());
        (bw::count(shown.len(), folders, hidden), bw::selected(sel.len(), bytes))
    }

    fn free_text(&self) -> String {
        match self.facts().and_then(|f| f.free.as_ref()) {
            Some(Ok(s)) => bw::free(s.free),
            Some(Err(e)) => e.clone(),
            None => String::new(),
        }
    }

    /// A pane's status line in the split view (Geteilt.dc.html): `9 Elemente · 3 ausgewählt, 2,9 GB · 612 GB frei`
    /// and a stick's limits.
    fn pane_status(&self) -> String {
        if self.place == Place::Trash {
            return String::new();
        }
        let n = self.shown().len();
        let (_, sel) = self.counts();
        let limits = match self.facts().and_then(|f| f.fs.as_ref()) {
            Some(Ok((t, folds))) => bw::limits(t, *folds),
            Some(Err(e)) => Some(e.clone()),
            None => None,
        };
        [words::elements(n), sel, self.free_text(), limits.unwrap_or_default()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn info_look(&self) -> InfoLook {
        let row = |label: &str, value: String| InfoRow { label: label.into(), value, mono: false };
        let place = |p: &std::path::Path| InfoRow { label: bw::WHERE.into(), value: p.display().to_string(), mono: true };
        let sel = self.selected();
        if let [e] = sel.as_slice() {
            let picture = crate::files_model_look::icon_of(e) == Ico::Image;
            let mut rows = vec![row(bw::KIND, e.label.clone())];
            if e.folder_like() {
                if let Some(c) = self.facts().and_then(|f| f.inside.get(&e.name.raw)) {
                    rows.push(row(bw::CONTENT, words::elements(c.of(self.show_hidden))));
                }
            } else {
                rows.push(row(bw::SIZE, words::size(e.size)));
            }
            if let Some((p, Some((w, h)))) = &self.b().dims
                && *p == e.path
            {
                rows.push(row(bw::DIMS, format!("{w} × {h}")));
            }
            rows.push(row(bw::CHANGED, words::date(e.modified).replacen(' ', ", ", 1)));
            if let Some(d) = e.path.parent() {
                rows.push(place(d));
            }
            let lower = e.name.shown.to_lowercase();
            let twin = self.entries.iter().find(|o| o.name.raw != e.name.raw && o.name.shown.to_lowercase() == lower);
            let note = twin.map_or_else(String::new, |t| bw::twins(&e.name.shown, &t.name.shown));
            let icon = crate::files_model_look::icon_of(e);
            let thumb = self.thumb_of(e.kind, &e.name.shown, &e.path, e.modified, e.size);
            return InfoLook { icon, picture, thumb, title: e.name.shown.clone(), rows, open_with: !e.folder_like() && self.dialog.is_none(), note };
        }
        let title = if sel.is_empty() {
            self.place_name(&self.place)
        } else {
            format!("{} ausgewählt", words::elements(sel.len()))
        };
        let mut rows = vec![row(bw::CONTENT, words::elements(self.shown().len()))];
        if let Some(f) = self.folder() {
            rows.push(place(f));
        }
        InfoLook {
            icon: if self.place == Place::Trash { Ico::Trash } else { Ico::Folder },
            picture: false,
            thumb: None,
            title,
            rows,
            open_with: false,
            note: String::new(),
        }
    }

    /// The copy card of the job whose window would show (the Windows look's question and buttons, the card's own
    /// title and figures).
    pub fn card_look(&self, now: Instant) -> Option<CopyCard> {
        let c = self.copy_look()?;
        let j = self.shown_job()?;
        let to = j.to.as_ref().map(|t| {
            self.bits_crumbs_of(&Place::Folder(t.clone()))
                .into_iter()
                .map(|(c, _)| c.text)
                .collect::<Vec<_>>()
                .join(" › ")
        });
        let what = j.what;
        use crate::files_jobs::What;
        // The delete for good (its question, then its run) keeps the words the Windows look names it with
        // (files_forever); the card has none of its own for it.
        let title = if j.asks_forever() || what == What::Forever {
            c.title.clone()
        } else {
            bw::the_card_title(j.count, false, to.as_deref().unwrap_or(""), what == What::Move, what == What::Delete)
        };
        let p = &j.progress;
        let current = p.current.as_ref().and_then(|c| c.file_name()).map(|n| bitsfiles::Name::new(n).shown);
        let left = if p.bytes_total > 0 {
            [format!("{} von {}", words::size(p.bytes_done), words::size(p.bytes_total)), current.unwrap_or_default()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
        } else {
            c.left.clone()
        };
        let right =
            if c.question.is_some() || p.phase == bitsfiles::Phase::Paused { c.right.clone() } else { eta(j, now) };
        Some(CopyCard {
            title,
            fraction: c.fraction,
            left,
            right,
            question: c.question,
            lines: c.lines,
            buttons: c.buttons,
            focus: c.focus,
        })
    }

    /// The look with the other pane's as given (the hit test needs only the view's own: the other is one part).
    pub fn bits_look_with(&self, other: Option<PaneLook>) -> Option<BitsLook> {
        let geo = self.geo.clone()?;
        let b: &Bits = self.b();
        let side = b.side;
        let mut panes = vec![self.pane_look(true)];
        if let Some(o) = other {
            if side == 0 { panes.push(o) } else { panes.insert(0, o) }
        } else if b.split() {
            let o = PaneLook {
                crumbs: Vec::new(),
                edit: None,
                search: None,
                items: crate::files_look::Items { items: Vec::new(), first: 0, ..panes[0].items.clone() },
                extra: Vec::new(),
                lines: None,
                status: String::new(),
                rights: false,
            };
            if side == 0 { panes.push(o) } else { panes.insert(0, o) }
        }
        let flags = self.bits_flags();
        let left = match flags.left {
            Side::None => Left::None,
            Side::Places => Left::Places(self.bits_places().into_iter().map(|(r, _)| r).collect()),
            Side::Tree => Left::Tree(TreeLook {
                rows: self.tree_rows().into_iter().map(|(r, _)| r).collect(),
                scroll: b.tree.scroll,
            }),
        };
        let info = (flags.info && !flags.split && flags.left != Side::Tree).then(|| self.info_look());
        let bar = (!flags.split).then(|| {
            let (count, selection) = self.counts();
            BarLook {
                count,
                selection,
                free: self.free_text(),
                slider: (self.mode != Mode::Details).then_some(b.slider),
            }
        });
        let frame = match &self.press {
            Some(Press::Frame { at, moved: true, .. }) => {
                let (x0, y0, x1, y1) = (
                    at.0.min(self.pointer.0),
                    at.1.min(self.pointer.1),
                    at.0.max(self.pointer.0),
                    at.1.max(self.pointer.1),
                );
                Some((x0, y0, x1 - x0, y1 - y0))
            }
            _ => None,
        };
        let drag = match &self.press {
            Some(Press::Item { dragging: true, .. }) => {
                Some(DragLook { x: self.pointer.0, y: self.pointer.1, text: self.drag_text() })
            }
            _ => None,
        };
        let card = self.card_look(Instant::now());
        let complete =
            (self.address.is_some() && self.focus == Focus::Address).then(|| (self.completions(), b.complete.hl));
        Some(BitsLook {
            size: self.size,
            geo,
            back: !self.back.is_empty(),
            forward: !self.fwd.is_empty(),
            mode: self.mode,
            step: b.slider,
            split: flags.split,
            hidden: self.show_hidden,
            left,
            panes,
            active: side,
            info,
            bar,
            hover: self.hover,
            frame,
            drag,
            menus: self.menu_looks(),
            props: self.props.clone(),
            note: self.meeting_note().or_else(|| self.note.clone()),
            dim: self.asks() || self.pick.is_some(),
            card,
            complete,
            pick: self.pick_look(),
        })
    }

    /// The whole look: the parked pane is swapped in for the moment it is described.
    pub fn bits_look(&mut self) -> Option<BitsLook> {
        let other = if self.b().split() {
            crate::files_bits::swap_panes(self);
            let o = self.pane_look(false);
            crate::files_bits::swap_panes(self);
            Some(o)
        } else {
            None
        };
        self.bits_look_with(other)
    }

    pub fn bits_laid_out(&self) -> Option<(BitsLook, crate::files_bits_layout::Layout)> {
        let look = self.bits_look_with(None)?;
        let lay = crate::files_bits_layout::layout(&look, &Metrics::new(&look.geo));
        Some((look, lay))
    }

    pub fn bits_hit(&self, x: f32, y: f32) -> Option<Hit> {
        let (look, lay) = self.bits_laid_out()?;
        lay.hit(&look, x, y)
    }

    pub fn bits_framed(&self, f: &R) -> Vec<usize> {
        self.bits_laid_out().map(|(look, lay)| lay.framed(&look, f)).unwrap_or_default()
    }

    /// Where the menu key opens the menu: the focused item's cell, else the pane's corner.
    pub fn bits_focus_corner(&self) -> (f32, f32) {
        let Some(p) = self.bits_pane() else { return (0.0, 0.0) };
        let names = self.names();
        let i = self.sel.focus.as_ref().and_then(|f| names.iter().position(|n| *n == f.as_os_str()));
        match i {
            Some(i) => {
                let r = p.grid.cell(i, self.scroll);
                (r.x + 24.0, r.bottom())
            }
            None => (p.content.x + 24.0, p.content.y + 24.0),
        }
    }
}

/// What is left of a job at its rate so far (`noch etwa 40 s`); nothing before a second or a byte went.
pub fn eta(j: &JobView, now: Instant) -> String {
    let p = &j.progress;
    let secs = now.saturating_duration_since(j.since).as_secs_f64();
    if p.bytes_total == 0 || p.bytes_done == 0 || secs < 1.0 {
        return String::new();
    }
    let rate = p.bytes_done as f64 / secs;
    bw::left(p.bytes_total.saturating_sub(p.bytes_done) as f64 / rate)
}

#[cfg(test)]
#[path = "files_bits_card_tests.rs"]
mod card_tests;
