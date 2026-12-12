//! Wave 46 (DU): the stages' file source on the card: the stick's files as before (`StickSource`), and the
//! firmware's ACPI table VFCT under `vfct::PATH`, read whole from the boot's tables when the stage `dmub` asks
//! (`acpi::live::table_bytes`; Linux's `acpi_get_table("VFCT")`, amdgpu_bios.c:428). The table is parsed by the
//! stage itself (`vfct::find`), on the card as on the fake.

use super::vfct;
use crate::gpucore::fwload::{FwSource, LoadError, StickSource};
use alloc::string::String;
use alloc::vec::Vec;

pub struct Source;

/// `EIO`: the table is listed but could not be read.
const EIO: i64 = 5;

impl FwSource for Source {
    fn read(&mut self, path: &str) -> Result<Option<Vec<u8>>, LoadError> {
        if path != vfct::PATH {
            return StickSource.read(path);
        }
        match acpi::live::table_bytes(b"VFCT") {
            None => Ok(None),
            Some(Ok(b)) => Ok(Some(b)),
            Some(Err(e)) => {
                klog::event!(Warn, "gx", "rdna4.vfct.unreadable", why = e.name(); "the ACPI table VFCT is listed but could not be read");
                Err(LoadError::Read { path: String::from(path), errno: EIO })
            }
        }
    }
}
