//! A `Disk` as a `BlockDevice` (split out of disk.rs by concern).

use super::Disk;
use crate::BlockError;
use alloc::sync::Arc;
use devmodel::block::{BlockDevice, BlockInfo, FrameIo, IoBuf, IoPriority};
use devmodel::DevError;

/// A `Disk` is a `C: BlockDevice` itself, so partitions, crypt and bitsvol stack on it and their writes pass
/// its hook. Byte-slice reads go straight into the caller's buffer when they can (`Disk::read`), frames pass
/// down unchanged (BL-2).
pub struct DiskDevice(pub Arc<Disk>);

impl BlockDevice for DiskDevice {
    fn name(&self) -> &str {
        &self.0.name
    }
    fn info(&self) -> BlockInfo {
        let mut i = self.0.dev.info();
        i.read_only |= self.0.write_policy().is_err();
        i
    }
    fn read_blocks(&self, lba: u64, buf: &mut [u8], prio: IoPriority) -> Result<(), DevError> {
        self.0.read(lba, buf, prio).map_err(BlockError::to_dev)
    }
    fn write_blocks(&self, lba: u64, buf: &[u8], fua: bool, prio: IoPriority) -> Result<(), DevError> {
        self.0.write(lba, buf, fua, prio).map_err(BlockError::to_dev)
    }
    fn flush(&self) -> Result<(), DevError> {
        self.0.flush(IoPriority::Normal).map_err(BlockError::to_dev)
    }
    fn settle(&self) -> Result<(), DevError> {
        self.0.settle().map_err(BlockError::to_dev)
    }
    fn discard(&self, lba: u64, blocks: u64) -> Result<(), DevError> {
        self.discard_at(lba, blocks, IoPriority::Background)
    }
    fn discard_at(&self, lba: u64, blocks: u64, prio: IoPriority) -> Result<(), DevError> {
        self.0.discard(lba, blocks, prio).map_err(BlockError::to_dev)
    }
    fn read_frames(&self, reqs: &[FrameIo], prio: IoPriority) -> Result<(), DevError> {
        self.0.read_frames(reqs, prio).map_err(BlockError::to_dev)
    }
    fn write_frames(&self, lba: u64, buf: &IoBuf, fua: bool, prio: IoPriority) -> Result<(), DevError> {
        self.0.write_frames(lba, buf, fua, prio).map_err(BlockError::to_dev)
    }
    fn queue_depth(&self) -> u32 {
        self.0.slots
    }
    /// A page any disk's device reads into in place (frames pass down unchanged through partitions).
    fn io_page(&self) -> Option<IoBuf> {
        crate::frames::io_page()
    }
}
