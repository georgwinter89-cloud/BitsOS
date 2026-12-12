//! Wave 45, the join of VM and MM: a client VM's tables from the card's table heap (`hw::heap`, the slabs MM takes
//! top-down from the same VRAM heap the chain's stages use), as Linux makes each page table a kernel BO in VRAM
//! (`amdgpu_vm_pt_create`, amdgpu_vm_pt.c:441-470). A kernel BO, so the 8 MiB a program's object must leave free
//! (`AMDGPU_VM_RESERVED_VRAM`, `cardbo`) does not apply: the heap's own table reserve stands for it.
//!
//! The pool keeps each page it handed out until the VM gives it back (`free_table`, which `vm12` calls only after
//! the VMID's flush of the table's last use: `reclaim`), and answers `owns` from those pages alone, so a store of
//! `HwTables` can land in no other slab, object or kept range. The tables are cleared by `vm12` itself through
//! `HwTables` before their first link (`amdgpu_vm_pt_clear`): a page of the table heap is not cleared at take.
//! No lock of the heap is held while `HwTables` stores (the heap's lock is taken inside `alloc_table` and
//! `free_table` only, `amdgpu.hw.heaps` > `amdgpu.rdna4.vram`).

use super::vm12::TablePool;
use crate::hw::heap::{Heaps, TablePage};
use amdgpu_fmt::store::TABLE_BYTES;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;

/// One VM's tables in the heap, by VRAM offset.
pub struct HeapPool {
    heaps: Arc<Heaps>,
    pages: BTreeMap<u64, TablePage>,
}

impl HeapPool {
    pub fn new(heaps: Arc<Heaps>) -> HeapPool {
        HeapPool { heaps, pages: BTreeMap::new() }
    }

    /// Tables the VM holds now.
    pub fn held(&self) -> usize {
        self.pages.len()
    }

    /// Every table back to the heap (a VM that is destroyed, or one whose tables a refused store left unknown).
    pub fn release_all(&mut self) {
        for (_, p) in core::mem::take(&mut self.pages) {
            self.heaps.free_table(p);
        }
    }
}

impl Drop for HeapPool {
    fn drop(&mut self) {
        self.release_all();
    }
}

impl TablePool for HeapPool {
    fn alloc_table(&mut self) -> Option<u64> {
        let p = self.heaps.alloc_table()?;
        let at = p.offset;
        self.pages.insert(at, p);
        Some(at)
    }
    fn free_table(&mut self, offset: u64) {
        if let Some(p) = self.pages.remove(&offset) {
            self.heaps.free_table(p);
        }
    }
    fn room(&self) -> usize {
        self.heaps.table_room()
    }
    fn owns(&self, at: u64, bytes: u64) -> bool {
        let page = at - at % TABLE_BYTES;
        self.pages.contains_key(&page) && at.checked_add(bytes).is_some_and(|e| e <= page + TABLE_BYTES)
    }
}
