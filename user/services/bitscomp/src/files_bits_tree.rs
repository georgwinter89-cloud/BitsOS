//! Wave 61: the folder tree (F7, Baum.dc.html) from `/`: each open folder's subfolders under it, read off the
//! loop's thread with the person's rights on each (files_bits_proc: access(2) as the person, never a list). A
//! folder that is not the person's to change is grey; one on a file system mounted read-only is marked "nur lesen"
//! too; the person's folder is "Persönlich"; the folder that holds a Windows room's C: (laufwerke's map) is "C: im
//! Windows-Raum". The tree opens down to the folder shown; hidden folders show with Strg+H, as the listing's.

use std::path::{Path, PathBuf};

use crate::files_bits::{BitsCmd, Node, Write};
use crate::files_bits_look::TreeRow;
use crate::files_bits_text as bw;
use crate::files_model::{Cmd, Place, View};

impl View {
    /// The tree's rows in order and the folder of each.
    pub fn tree_rows(&self) -> Vec<(TreeRow, PathBuf)> {
        let root = PathBuf::from("/");
        let t = &self.b().tree;
        let mut out = vec![(
            TreeRow {
                depth: 0,
                name: "/".into(),
                open: t.open.contains(&root),
                grey: false,
                tag: None,
                selected: self.place == Place::Folder(root.clone()),
            },
            root.clone(),
        )];
        self.tree_walk(&root, 1, &mut out);
        out
    }

    fn tree_walk(&self, dir: &Path, depth: usize, out: &mut Vec<(TreeRow, PathBuf)>) {
        let t = &self.b().tree;
        if !t.open.contains(dir) {
            return;
        }
        let Some(Ok(kids)) = t.kids.get(dir) else { return };
        let mut kids: Vec<&Node> =
            kids.iter().filter(|k| self.show_hidden || !k.name.as_encoded_bytes().starts_with(b".")).collect();
        kids.sort_by(|a, b| bitsfiles::natural(&a.name.to_string_lossy(), &b.name.to_string_lossy()));
        for k in kids {
            let row = TreeRow {
                depth,
                name: bitsfiles::Name::new(&k.name).shown,
                open: t.open.contains(&k.path),
                grey: k.write != Write::Yes,
                tag: self.tag_of(k),
                selected: self.place == Place::Folder(k.path.clone()),
            };
            out.push((row, k.path.clone()));
            self.tree_walk(&k.path, depth + 1, out);
        }
    }

    fn tag_of(&self, k: &Node) -> Option<(String, bool)> {
        if k.path == self.home {
            return Some((bw::PERSONAL.into(), true));
        }
        if self.b().devices.c_root.as_ref().and_then(|c| c.parent()).is_some_and(|p| p == k.path) {
            return Some((bw::WINDOWS_C.into(), false));
        }
        (k.write == Write::ReadOnly).then(|| (bw::READ_ONLY.into(), false))
    }

    /// Opens the tree down to the folder shown (that folder itself stays as it is) and asks for every open folder
    /// not read yet.
    pub fn tree_follow(&mut self) -> Vec<Cmd> {
        if !self.b().tree_on {
            return Vec::new();
        }
        if let Some(f) = self.folder().map(Path::to_path_buf) {
            let t = &mut self.b_mut().tree;
            for a in f.ancestors().skip(1) {
                t.open.insert(a.to_path_buf());
            }
            t.open.insert(PathBuf::from("/"));
        }
        self.tree_ask()
    }

    fn tree_ask(&self) -> Vec<Cmd> {
        let t = &self.b().tree;
        t.open.iter().filter(|d| !t.kids.contains_key(*d)).map(|d| Cmd::Bits(BitsCmd::Tree(d.clone()))).collect()
    }

    /// A click on row `i`'s disclosure: it opens (reading the folder) or closes.
    pub fn tree_twist(&mut self, i: usize) -> Vec<Cmd> {
        let Some((_, p)) = self.tree_rows().into_iter().nth(i) else { return Vec::new() };
        let t = &mut self.b_mut().tree;
        if !t.open.remove(&p) {
            t.open.insert(p);
        }
        self.tree_ask()
    }

    /// A click on row `i`: its folder shows, and it opens.
    pub fn tree_go(&mut self, i: usize) -> Vec<Cmd> {
        let Some((_, p)) = self.tree_rows().into_iter().nth(i) else { return Vec::new() };
        self.b_mut().tree.open.insert(p.clone());
        let mut out = self.go(Place::Folder(p));
        out.extend(self.tree_ask());
        out
    }

    /// The engine read folder `dir`'s subfolders.
    pub fn tree_read(&mut self, dir: PathBuf, r: Result<Vec<Node>, String>) {
        if let Err(e) = &r {
            self.note = Some(format!("Der Ordnerbaum kann „{}“ nicht lesen: {e}", dir.display()));
        }
        self.b_mut().tree.kids.insert(dir, r);
    }

    /// Everything read again (Strg+H, F5): the open folders are asked anew.
    pub fn tree_reread(&mut self) -> Vec<Cmd> {
        self.b_mut().tree.kids.clear();
        self.tree_ask()
    }

    /// The wheel over the tree, a row's pitch a step.
    pub fn tree_wheel(&mut self, rows: f32, max: f32) {
        let t = &mut self.b_mut().tree;
        t.scroll = (t.scroll + rows * crate::files_bits_layout::TREE_STEP).clamp(0.0, max);
    }
}

#[cfg(test)]
#[path = "files_bits_tree_tests.rs"]
mod tests;
