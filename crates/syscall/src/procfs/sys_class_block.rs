//! `/sys/class/block`: every disk and every partition by its name (Linux links each to its device's directory;
//! here it is the same directory as below `/sys/block`). A device a file system is mounted from also has
//! BitsOS's `label` and `id`, blkid's LABEL and UUID of that file system (`block::mounted`, an empty line for
//! none): Linux 7.3.1 shows them nowhere but in the device's bytes, which blkid and udev read through a device
//! node BitsOS does not make (plan/spec/linux7-differences.md). The drive map reads them (laufwerke: a stick's
//! letter is kept by its id).

use super::attr::{Live, PAGE};
use super::sys_block::{DiskDir, PartDir, devices};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use uapi::errno::ENODEV;
use vfs::Errno;
use vfs::synth::{DirSource, SynthEntry};

/// One line of the mounted file system's facts, or ENODEV once it is unmounted.
fn fact(name: &str, f: fn(&dyn block::mounted::Facts) -> Option<String>) -> Live {
    let n = String::from(name);
    Live::new(PAGE, move || block::mounted::of(&n).map(|m| format!("{}\n", f(&*m).unwrap_or_default())).ok_or(ENODEV))
}

/// `label` and `id` of device `name` while a file system is mounted from it (none otherwise).
pub(super) fn mounted_files(name: &str) -> Vec<SynthEntry> {
    if block::mounted::of(name).is_none() {
        return Vec::new();
    }
    let label: fn(&dyn block::mounted::Facts) -> Option<String> = |m| m.label();
    let id: fn(&dyn block::mounted::Facts) -> Option<String> = |m| m.id();
    alloc::vec![SynthEntry::file("label", 0o444, Arc::new(fact(name, label))), SynthEntry::file("id", 0o444, Arc::new(fact(name, id)))]
}

struct ClassRoot;

impl DirSource for ClassRoot {
    fn entries(&self) -> Result<Vec<SynthEntry>, Errno> {
        Ok(devices()
            .into_iter()
            .enumerate()
            .map(|(i, d)| {
                let src: Arc<dyn DirSource> = if d.disk.is_some() { Arc::new(DiskDir(d.name.clone())) } else { Arc::new(PartDir(d.name.clone())) };
                SynthEntry::dir(&d.name, src).with_perm(0o755).cookie(i as u64 + 1)
            })
            .collect())
    }
}

pub(super) fn class() -> Arc<dyn DirSource> {
    Arc::new(ClassRoot)
}
