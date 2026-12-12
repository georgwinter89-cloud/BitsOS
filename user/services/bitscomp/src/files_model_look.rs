//! Wave 60: the view's state as the look the compositor draws (files_look): the command bar's buttons that act,
//! the crumbs `Dieser PC › Daten (D:) › Bilder`, the navigation pane (Start, the pinned folders, Dieser PC with its
//! drives, the Papierkorb), the content in its view with only the items on screen, the Details pane, the status
//! line, and what floats.

use std::path::Path;

use bitsfiles::Entry;

use crate::files_layout_body::Grid;
use crate::files_look::{AddressLook, CardLook, Content, DragLook, DriveLook, Hit, Ico, ItemLook, Items, Look, NavRow, StatusLook, TileLook, Tool};
use crate::files_model::{Clip, Focus, Place, Press, View};
use crate::files_text as words;

/// The draft's colour and icon of a pinned folder by its name.
pub fn pinned_icon(name: &str) -> Ico {
    match name {
        "Desktop" => Ico::Desktop,
        "Downloads" => Ico::Download,
        "Dokumente" => Ico::Doc,
        "Bilder" => Ico::Picture,
        "Musik" => Ico::Music,
        "Videos" => Ico::Video,
        _ => Ico::Folder,
    }
}

/// The bar warns from 90 % used, as Explorer turns a drive's bar red (Georg 27.11.); below that its normal colour.
/// In whole bytes: at most a tenth free.
pub fn warns(s: &bitsfiles::Space) -> bool {
    s.total > 0 && s.free.saturating_mul(10) <= s.total
}

/// An item's icon: a folder, a picture, a Windows program, any other file.
pub fn icon_of(e: &Entry) -> Ico {
    if e.folder_like() {
        return Ico::Folder;
    }
    if bitsfiles::is_picture(&e.name.raw) {
        return Ico::Image;
    }
    let ext = e.name.shown.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase());
    match ext.as_deref() {
        Some("exe" | "msi") => Ico::Program,
        _ => Ico::File,
    }
}

impl View {
    /// The navigation pane's rows and where each goes.
    pub fn nav(&self) -> Vec<(NavRow, Place)> {
        let row = |icon: Ico, text: String, place: &Place, sep: bool| NavRow { icon: Some(icon), text, indent: false, selected: self.place == *place, holds: false, pinned: false, sep };
        let mut v = vec![(row(Ico::Home, words::START.into(), &Place::Start, false), Place::Start)];
        for (i, p) in self.pc.pinned.iter().enumerate() {
            let place = Place::Folder(p.path.clone());
            let mut r = row(pinned_icon(p.name), p.name.into(), &place, i == 0);
            r.pinned = true;
            v.push((r, place));
        }
        v.push((row(Ico::Pc, words::PC.into(), &Place::Pc, true), Place::Pc));
        let holder = self.folder().and_then(|f| self.drive_of(f)).map(|d| d.root.clone());
        for d in &self.pc.drives {
            let place = Place::Folder(d.root.clone());
            let icon = if d.letter.is_for_volumes() { Ico::Stick } else { Ico::Drive };
            let mut r = row(icon, words::drive_name(&d.name, d.letter.as_char()), &place, false);
            r.indent = true;
            r.holds = !r.selected && holder.as_ref() == Some(&d.root);
            v.push((r, place));
        }
        v.push((row(Ico::Trash, words::TRASH.into(), &Place::Trash, true), Place::Trash));
        v
    }

    /// The crumbs and their places: `Dieser PC`, the drive, each folder below it; a path on no drive by its
    /// Linux parts.
    pub fn crumbs(&self) -> (Option<Ico>, Vec<(String, Place)>) {
        match &self.place {
            Place::Pc => (Some(Ico::Pc), vec![(words::PC.into(), Place::Pc)]),
            Place::Start => (Some(Ico::Home), vec![(words::START.into(), Place::Start)]),
            Place::Trash => (Some(Ico::Trash), vec![(words::TRASH.into(), Place::Trash)]),
            Place::Folder(p) => match self.drive_of(p) {
                Some(d) => {
                    let mut v = vec![(words::PC.to_string(), Place::Pc), (words::drive_name(&d.name, d.letter.as_char()), Place::Folder(d.root.clone()))];
                    let mut at = d.root.clone();
                    for c in p.strip_prefix(&d.root).map(Path::components).into_iter().flatten() {
                        at.push(c);
                        v.push((bitsfiles::Name::new(c.as_os_str()).shown, Place::Folder(at.clone())));
                    }
                    (Some(Ico::Folder), v)
                }
                None => {
                    let mut at = std::path::PathBuf::new();
                    let v = p.components().map(|c| {
                        at.push(c);
                        let name = if c.as_os_str() == "/" { "/".to_string() } else { bitsfiles::Name::new(c.as_os_str()).shown };
                        (name, Place::Folder(at.clone()))
                    });
                    (None, v.collect())
                }
            },
        }
    }

    fn cut_paths(&self) -> &[std::path::PathBuf] {
        match &self.clip {
            Some(Clip::Files { cut: true, paths }) => paths,
            _ => &[],
        }
    }

    pub(crate) fn items(&self, grid: Option<Grid>) -> Items {
        let shown = self.shown();
        let total = shown.len();
        let (first, count) = grid.map_or((0, 0), |g| g.visible(total, self.scroll));
        let target = match (&self.press, self.hover) {
            (Some(Press::Item { dragging: true, .. }), Some(Hit::Item(i))) => Some(i),
            _ => None,
        };
        let items = shown[first..first + count]
            .iter()
            .enumerate()
            .map(|(n, e)| {
                let i = first + n;
                ItemLook {
                    icon: icon_of(e),
                    name: e.name.shown.clone(),
                    date: words::date(e.modified),
                    kind: e.label.clone(),
                    size: if e.folder_like() { String::new() } else { words::size(e.size) },
                    selected: self.sel.has(&e.name.raw),
                    focus: self.sel.focus.as_deref() == Some(e.name.raw.as_os_str()),
                    cut: self.cut_paths().contains(&e.path),
                    target: target == Some(i) && e.folder_like() && !self.sel.has(&e.name.raw),
                    thumb: self.item_thumbs().then(|| self.thumb_of(e.kind, &e.name.shown, &e.path, e.modified, e.size)).flatten(),
                }
            })
            .collect();
        let rename = self.rename.as_ref().and_then(|(n, f)| shown.iter().position(|e| e.name.raw == *n).map(|i| (i, f.look(self.focus == Focus::Rename))));
        let empty = match (&self.error, self.loading) {
            (Some(e), _) => e.clone(),
            (None, true) => "Wird gelesen …".into(),
            _ if !self.search.text().is_empty() => "Keine Treffer.".into(),
            _ => "Dieser Ordner ist leer.".into(),
        };
        Items { mode: self.mode, sort: col_of(self.order.by), descending: self.order.descending, first, total, scroll: self.scroll, items, rename, empty }
    }

    fn pc_content(&self) -> Content {
        let folders = self.pc.pinned.iter().enumerate().map(|(i, p)| TileLook { icon: pinned_icon(p.name), name: p.name.into(), sub: "angeheftet".into(), selected: self.pc_sel == Some(Hit::Pinned(i)) }).collect();
        if self.place == Place::Start {
            return Content::Pc { folders, drives: Vec::new(), notes: Vec::new() };
        }
        let drives: Vec<DriveLook> = self
            .pc
            .drives
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let (used, caption) = match &d.space {
                    Ok(s) if s.total > 0 => (Some(1.0 - s.free as f32 / s.total as f32), words::free_of(s.free, s.total)),
                    Ok(_) => (None, "Kein Platz bekannt".into()),
                    Err(e) => (None, e.to_string()),
                };
                let icon = if d.letter.is_for_volumes() { Ico::Stick } else if d.letter.as_char() == 'C' { Ico::System } else { Ico::Drive };
                DriveLook { icon, name: words::drive_name(&d.name, d.letter.as_char()), low: d.space.as_ref().is_ok_and(warns), used, caption, selected: self.pc_sel == Some(Hit::Drive(i)) }
            })
            .collect();
        let mut notes = Vec::new();
        let space = |c: char| self.pc.drives.iter().find(|d| d.letter.as_char() == c).and_then(|d| d.space.as_ref().ok());
        if let (Some(c), Some(d)) = (space('C'), space('D'))
            && c == d
        {
            notes.push("C: und D: liegen auf demselben Datenbereich, darum zeigen beide denselben freien Platz.".into());
        }
        notes.extend(self.pc.skipped.iter().cloned());
        Content::Pc { folders, drives, notes }
    }

    fn content(&self, grid: Option<Grid>) -> Content {
        match &self.place {
            Place::Pc | Place::Start => self.pc_content(),
            Place::Trash => Content::Lines { title: words::TRASH.into(), lines: self.trash_lines() },
            Place::Folder(_) => Content::Items(self.items(grid)),
        }
    }

    /// The Details pane: the one selected item, else the open place.
    fn details(&self) -> Option<CardLook> {
        if !self.pane {
            return None;
        }
        let sel = self.selected();
        if let [e] = sel.as_slice() {
            let mut rows = vec![("Typ".to_string(), e.label.clone())];
            if !e.folder_like() {
                rows.push(("Größe".into(), words::size(e.size)));
            }
            rows.push(("Geändert".into(), words::date(e.modified)));
            if let Some(d) = e.path.parent() {
                rows.push(("Ort".into(), self.shown_path(d)));
            }
            return Some(CardLook { icon: icon_of(e), title: e.name.shown.clone(), sub: String::new(), rows });
        }
        let (icon, _) = self.crumbs();
        let sub = if sel.is_empty() { words::elements(self.shown().len()) } else { words::selection(sel.len(), None) };
        Some(CardLook { icon: icon.unwrap_or(Ico::Folder), title: self.place_name(&self.place), sub, rows: Vec::new() })
    }

    fn enabled(&self) -> Vec<Tool> {
        let any = !self.selected().is_empty();
        let one = self.selected().len() == 1;
        let folder = self.folder().is_some();
        let mut v = vec![Tool::New, Tool::Sort, Tool::View, Tool::Details];
        if any {
            v.extend([Tool::Cut, Tool::Copy, Tool::Delete]);
        }
        if one {
            v.push(Tool::Rename);
        }
        if folder && self.can_paste {
            v.push(Tool::Paste);
        }
        v
    }

    fn status(&self) -> StatusLook {
        let (count, selection) = match &self.place {
            Place::Folder(_) => {
                let sel = self.selected();
                let files: Vec<&&Entry> = sel.iter().filter(|e| !e.folder_like()).collect();
                let bytes = (!files.is_empty()).then(|| files.iter().map(|e| e.size).sum());
                (words::elements(self.shown().len()), words::selection(sel.len(), bytes))
            }
            Place::Pc => (words::elements(self.pc.pinned.len() + self.pc.drives.len()), String::new()),
            Place::Start => (words::elements(self.pc.pinned.len()), String::new()),
            Place::Trash => (String::new(), String::new()),
        };
        StatusLook { count, selection, mode: self.mode }
    }

    pub fn look(&self) -> Option<Look> {
        let geo = self.geo.clone()?;
        let grid = self.grid();
        let (icon, crumbs) = self.crumbs();
        let address = AddressLook {
            icon,
            crumbs: crumbs.into_iter().map(|(s, _)| s).collect(),
            edit: self.address.as_ref().map(|f| f.look(self.focus == Focus::Address)),
        };
        let frame = match &self.press {
            Some(Press::Frame { at, moved: true, .. }) => {
                let (x0, y0, x1, y1) = (at.0.min(self.pointer.0), at.1.min(self.pointer.1), at.0.max(self.pointer.0), at.1.max(self.pointer.1));
                Some((x0, y0, x1 - x0, y1 - y0))
            }
            _ => None,
        };
        let drag = match &self.press {
            Some(Press::Item { dragging: true, .. }) => Some(DragLook { x: self.pointer.0, y: self.pointer.1, text: self.drag_text() }),
            _ => None,
        };
        let copy = self.copy_look();
        Some(Look {
            size: self.size,
            geo,
            enabled: self.enabled(),
            back: !self.back.is_empty(),
            forward: !self.fwd.is_empty(),
            up: self.parent().is_some(),
            address,
            search: self.search.look(self.focus == Focus::Search),
            placeholder: words::search_hint(&self.place_name(&self.place)),
            nav: self.nav().into_iter().map(|(r, _)| r).collect(),
            content: self.content(grid),
            details: self.details(),
            status: self.status(),
            hover: self.hover,
            frame,
            drag,
            menus: self.menu_looks(),
            props: self.props.clone(),
            dim: self.asks() || self.pick.is_some(),
            place: self.folder().map(|f| self.shown_path(f)),
            pick: self.pick_look(),
            copy,
            note: self.meeting_note().or_else(|| self.note.clone()),
        })
    }
}

/// The column that shows what the listing is sorted by, and back (the look names no engine type: files_page).
pub fn col_of(b: bitsfiles::By) -> crate::files_look::Col {
    use crate::files_look::Col;
    match b {
        bitsfiles::By::Name => Col::Name,
        bitsfiles::By::Date => Col::Date,
        bitsfiles::By::Type => Col::Type,
        bitsfiles::By::Size => Col::Size,
    }
}

pub fn by_of(c: crate::files_look::Col) -> bitsfiles::By {
    use crate::files_look::Col;
    match c {
        Col::Name => bitsfiles::By::Name,
        Col::Date => bitsfiles::By::Date,
        Col::Type => bitsfiles::By::Type,
        Col::Size => bitsfiles::By::Size,
    }
}
