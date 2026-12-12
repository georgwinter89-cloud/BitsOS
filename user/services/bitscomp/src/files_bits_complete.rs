//! Wave 61: the address as text (a click into the bar, Strg+L, F6: Baum.dc.html) completes the folder name being
//! typed from the folder before it, read off the loop's thread (files_bits_proc): `/data/home/1000/.c` offers
//! `.cache/` and `.config/`. A hidden folder is offered when the typed name begins with a dot, as a shell does;
//! names are compared as Linux has them (case counts). Down and Up walk the offers, Tab takes the highlighted one
//! (or what all have in common), Enter goes to it or to the text, Esc goes back to the crumbs.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::files_bits::BitsCmd;
use crate::files_model::{Cmd, Focus, Place, View};

impl View {
    /// The typed path's folder and the start of the name after it.
    fn typed_parts(&self) -> Option<(PathBuf, String)> {
        let t = self.address.as_ref()?.text().to_string();
        let i = t.rfind('/')?;
        let dir = if i == 0 { "/" } else { &t[..i] };
        Some((PathBuf::from(dir), t[i + 1..].to_string()))
    }

    /// The offers for the text typed now: each a whole path with its `/`.
    pub fn completions(&self) -> Vec<String> {
        let Some((dir, start)) = self.typed_parts() else { return Vec::new() };
        let c = &self.b().complete;
        if c.dir.as_ref() != Some(&dir) {
            return Vec::new();
        }
        let Some(Ok(names)) = &c.names else { return Vec::new() };
        let dot = start.starts_with('.');
        let mut hits: Vec<String> = names
            .iter()
            .filter_map(|n| n.to_str())
            .filter(|n| n.starts_with(start.as_str()) && (dot || !n.starts_with('.')))
            .map(str::to_string)
            .collect();
        hits.sort_by(|a, b| bitsfiles::natural(a, b));
        hits.into_iter()
            .map(|n| {
                format!(
                    "{}{n}/",
                    if dir == std::path::Path::new("/") { "/".to_string() } else { format!("{}/", dir.display()) }
                )
            })
            .collect()
    }

    /// The folder to read for the text typed now, when it is not the one read.
    pub fn complete_ask(&self) -> Vec<Cmd> {
        match self.typed_parts() {
            Some((dir, _)) if self.b().complete.dir.as_ref() != Some(&dir) => vec![Cmd::Bits(BitsCmd::Complete(dir))],
            _ => Vec::new(),
        }
    }

    /// The text changed: the highlight goes, a new folder is read when the text names one.
    pub fn complete_typed(&mut self) -> Vec<Cmd> {
        self.b_mut().complete.hl = None;
        let out = self.complete_ask();
        if let Some(Cmd::Bits(BitsCmd::Complete(d))) = out.first() {
            let c = &mut self.b_mut().complete;
            c.dir = Some(d.clone());
            c.names = None;
        }
        out
    }

    pub fn complete_read(&mut self, dir: PathBuf, r: Result<Vec<OsString>, String>) {
        let c = &mut self.b_mut().complete;
        if c.dir.as_ref() == Some(&dir) {
            c.names = Some(r);
        }
    }

    /// Down (1) and Up (-1) through the offers; false: none to walk.
    pub fn complete_step(&mut self, d: isize) -> bool {
        let n = self.completions().len() as isize;
        if n == 0 {
            return false;
        }
        let c = &mut self.b_mut().complete;
        c.hl = Some(match c.hl {
            Some(h) => (h as isize + d).rem_euclid(n) as usize,
            None if d > 0 => 0,
            None => (n - 1) as usize,
        });
        true
    }

    /// Tab: the text becomes the highlighted offer, else what every offer begins with; false: nothing to take.
    pub fn complete_tab(&mut self) -> bool {
        let offers = self.completions();
        let Some(first) = offers.first() else { return false };
        let take = match self.b().complete.hl.and_then(|h| offers.get(h)) {
            Some(o) => o.clone(),
            None => offers.iter().fold(first.clone(), |acc, o| {
                acc.chars().zip(o.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a).collect()
            }),
        };
        if let Some(f) = self.address.as_mut() {
            *f = crate::files_field::Field::new(&take);
        }
        true
    }

    /// Enter in the address: the highlighted offer, else the text, as a Linux path (never a drive letter here).
    pub fn bits_address_go(&mut self) -> Vec<Cmd> {
        let offers = self.completions();
        let text = match self.b().complete.hl.and_then(|h| offers.get(h)) {
            Some(o) => o.clone(),
            None => self.address.as_ref().map(|f| f.text().to_string()).unwrap_or_default(),
        };
        self.complete_go(&text)
    }

    /// Goes to a typed or offered path.
    pub fn complete_go(&mut self, text: &str) -> Vec<Cmd> {
        match self.bits_address(text) {
            Ok(p) => {
                self.address = None;
                self.focus = Focus::List;
                self.b_mut().complete = Default::default();
                self.go(Place::Folder(p))
            }
            Err(e) => {
                self.note = Some(e);
                Vec::new()
            }
        }
    }

    /// The folder a typed path (or the start's) names, or the line why it names none: a drive letter means
    /// nothing in a BitsOS room, else the engine's reason. A trailing `/` or `.` goes (`/data/` is `/data`).
    pub fn bits_address(&self, text: &str) -> Result<std::path::PathBuf, String> {
        let t = text.trim();
        if crate::room::drive_path(t) {
            return Err(crate::files_bits_text::no_letters(t));
        }
        let p = self.room.address(t).map_err(|e| crate::files_bits_text::no_place(t, e))?;
        Ok(if p.as_os_str().len() > 1 { p.components().collect() } else { p })
    }

    /// A click on offer `i`.
    pub fn complete_take(&mut self, i: usize) -> Vec<Cmd> {
        match self.completions().get(i).cloned() {
            Some(p) => self.complete_go(&p),
            None => Vec::new(),
        }
    }
}
