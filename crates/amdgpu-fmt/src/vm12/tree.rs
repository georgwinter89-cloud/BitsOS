//! The CPU's view of a GFX 12 VM's tables and Linux's cursor over it (amdgpu_vm_pt.c:31-340): every table is a
//! node; a directory has 512 slots, each empty or holding the next level's table. The cursor is
//! `amdgpu_vm_pt_cursor` (pfn, level, the slot it stands on) with Linux's moves.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::{ENTRIES, LEVELS, PTB};

#[derive(Clone)]
pub(super) struct Node {
    /// VRAM offset of the table.
    pub table: u64,
    /// A directory's slots; `None` on a page table.
    kids: Option<Vec<Option<Box<Node>>>>,
    /// `amdgpu_vm_pt_add_list` took it: freed at the end of the update (`amdgpu_vm_pt_free_list`).
    pub doomed: bool,
}

impl Node {
    pub fn new(table: u64, level: usize) -> Node {
        let kids = (level < PTB).then(|| (0..ENTRIES).map(|_| None).collect());
        Node { table, kids, doomed: false }
    }

    pub fn slot(&self, i: usize) -> Option<&Node> {
        self.kids.as_ref()?.get(i)?.as_deref()
    }

    pub fn slot_mut(&mut self, i: usize) -> Option<&mut Option<Box<Node>>> {
        self.kids.as_mut()?.get_mut(i)
    }

    /// Every table of this subtree, this one last (the order `amdgpu_vm_pt_free_root`'s depth-first walk frees in).
    pub fn tables(self, out: &mut Vec<u64>) {
        if let Some(kids) = self.kids {
            for k in kids.into_iter().flatten() {
                (*k).tables(out);
            }
        }
        out.push(self.table);
    }

    pub fn count(&self) -> usize {
        1 + self.kids.iter().flatten().flatten().map(|k| k.count()).sum::<usize>()
    }
}

/// `amdgpu_vm_pt_level_shift` with block size 9 and the root at PDB2: 27, 18, 9, 0; the level above the root
/// (PDB3) is 36.
pub(super) const fn shift(level: usize) -> u32 {
    match level {
        0 => 27,
        1 => 18,
        2 => 9,
        _ => 0,
    }
}

/// The shift of the level above `level` (`amdgpu_vm_pt_level_shift(adev, cursor.level - 1)`).
pub(super) const fn parent_shift(level: usize) -> u32 {
    if level == 0 { 36 } else { shift(level - 1) }
}

/// `amdgpu_vm_pt_entries_mask`: all bits on the root, 511 below.
pub(super) const fn mask(level: usize) -> u64 {
    if level == 0 { 0xFFFF_FFFF } else { (ENTRIES - 1) as u64 }
}

/// `amdgpu_vm_pt_cursor`: `path[l]` is the slot of the table at level `l` that leads to level `l + 1`; the
/// cursor's entry is the root (level 0) or slot `path[level - 1]` of the table one level up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cursor {
    pub pfn: u64,
    pub level: usize,
    pub path: [usize; LEVELS],
}

impl Cursor {
    /// `amdgpu_vm_pt_start`.
    pub fn start(pfn: u64) -> Cursor {
        Cursor { pfn, level: 0, path: [0; LEVELS] }
    }
}

/// The table the cursor's entry holds, if any.
pub(super) fn entry<'a>(root: &'a Node, c: &Cursor) -> Option<&'a Node> {
    let mut n = root;
    for &i in &c.path[..c.level] {
        n = n.slot(i)?;
    }
    Some(n)
}

/// The directory that holds the cursor's entry (None on the root).
pub(super) fn parent_mut<'a>(root: &'a mut Node, c: &Cursor) -> Option<&'a mut Node> {
    if c.level == 0 {
        return None;
    }
    let mut n = root;
    for &i in &c.path[..c.level - 1] {
        n = n.slot_mut(i)?.as_deref_mut()?;
    }
    Some(n)
}

/// `amdgpu_vm_pt_descendant`.
pub(super) fn descendant(root: &Node, c: &mut Cursor) -> bool {
    if c.level == PTB || entry(root, c).is_none() {
        return false;
    }
    let idx = ((c.pfn >> shift(c.level)) & mask(c.level)) as usize;
    if idx >= ENTRIES {
        return false;
    }
    c.path[c.level] = idx;
    c.level += 1;
    true
}

/// `amdgpu_vm_pt_sibling`.
pub(super) fn sibling(c: &mut Cursor) -> bool {
    if c.level == 0 {
        return false;
    }
    let s = shift(c.level - 1);
    if c.path[c.level - 1] == ENTRIES - 1 {
        return false;
    }
    c.pfn += 1u64 << s;
    c.pfn &= !((1u64 << s) - 1);
    c.path[c.level - 1] += 1;
    true
}

/// `amdgpu_vm_pt_ancestor`.
pub(super) fn ancestor(c: &mut Cursor) -> bool {
    if c.level == 0 {
        return false;
    }
    c.level -= 1;
    true
}

/// `amdgpu_vm_pt_next`.
pub(super) fn next(root: &Node, c: &mut Cursor) {
    if descendant(root, c) {
        return;
    }
    while !sibling(c) {
        if !ancestor(c) {
            c.pfn = u64::MAX;
            return;
        }
    }
}

/// The slot key of the cursor's entry: its level and the first page it covers (what `needs_update` and the
/// free list name a table by).
pub(super) fn key(c: &Cursor) -> (usize, u64) {
    let s = parent_shift(c.level);
    (c.level, (c.pfn >> s) << s)
}

/// A cursor on the entry named by `key`, if every table on the way exists.
pub(super) fn find(root: &Node, key: (usize, u64)) -> Option<Cursor> {
    let mut c = Cursor::start(key.1);
    while c.level < key.0 {
        if !descendant(root, &mut c) {
            return None;
        }
    }
    Some(c)
}

/// Whether the entry `inner` lies in the subtree of `outer`.
pub(super) fn within(outer: (usize, u64), inner: (usize, u64)) -> bool {
    inner.0 >= outer.0 && (inner.1 >> parent_shift(outer.0)) == (outer.1 >> parent_shift(outer.0))
}
