//! Audit B6: the FAT sectors a volume keeps in memory are given back under memory pressure, as Linux keeps the
//! FAT in the block device's page cache, which reclaim takes back (no fixed size: Georg's rule). Sectors with
//! changes not yet written stay.

use crate::vol::Volume;
use vfs::meta_shrink::{Level, MetaShrink};

impl MetaShrink for Volume {
    /// Never waits for the volume: a change holding the lock is using its FAT right now.
    fn shrink_meta(&self, level: Level) -> u64 {
        let Some(mut st) = self.st.try_lock() else { return 0 };
        st.fat.shrink(level != Level::Idle)
    }
}
