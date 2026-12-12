//! `fs.mount-max` through its sysctl file: a view holds at most that many mounts (its root among them); the next
//! mount or bind is ENOSPC, a mount taken away gives room again. QemuOnly: it lowers the machine-wide number for
//! a moment (a live desktop mounting then would be refused), and puts it back.

use crate::mount_ns::{MountNs, mount_max};
use crate::ops::Ctx;
use crate::tmpfs;
use alloc::format;
use ktest::{TestResult, kassert, ktest};
use uapi::errno::*;

const KNOB: &str = "/proc/sys/fs/mount-max";

fn set(v: &str) -> Result<(), i64> {
    crate::root_ns().write_file(KNOB, v.as_bytes(), None).map(|_| ())
}

/// /proc/sys/fs/mount-max reads the kernel's number and takes 1..INT_MAX from root; a view at the limit answers a
/// mount or a bind ENOSPC, and an unmount gives room again.
fn mount_max_holds() -> TestResult {
    let before = mount_max();
    let text = crate::root_ns().read_file(KNOB, 64).map_err(|e| format!("{KNOB}: errno {e}"))?;
    kassert!(text == format!("{before}\n").as_bytes(), "{KNOB} reads {:?}, the kernel holds {before}", core::str::from_utf8(&text));
    let ns = MountNs::new_empty();
    let c = Ctx::kernel(&ns);
    for d in [b"/a" as &[u8], b"/b", b"/c"] {
        c.mkdir(None, d, 0o755).map_err(|e| format!("mkdir: errno {e}"))?;
    }
    let at = |p: &[u8]| c.lookup(None, p, true).map_err(|e| format!("lookup: errno {e}"));
    let r = (|| -> TestResult {
        kassert!(set("0") == Err(EINVAL) && mount_max() == before, "0 was taken");
        kassert!(set("2147483648") == Err(EINVAL), "past INT_MAX was taken");
        set("3").map_err(|e| format!("3: errno {e}"))?;
        for (n, d) in [(2, b"/a" as &[u8]), (3, b"/b")] {
            let (sb, root) = tmpfs::new_fs(0o755);
            ns.add_mount(&at(d)?, sb, root, 0).map_err(|e| format!("mount {n}: errno {e}"))?;
        }
        let (sb, root) = tmpfs::new_fs(0o755);
        kassert!(ns.add_mount(&at(b"/c")?, sb, root, 0).err() == Some(ENOSPC), "the fourth mount of a view at mount-max 3");
        kassert!(ns.bind(&at(b"/c")?, &at(b"/a")?, false).err() == Some(ENOSPC), "a bind past mount-max");
        ns.umount(&at(b"/b")?).map_err(|e| format!("umount: errno {e}"))?;
        ns.bind(&at(b"/c")?, &at(b"/a")?, false).map_err(|e| format!("a mount taken away gave no room: errno {e}"))?;
        Ok(())
    })();
    let back = set(&format!("{before}"));
    r?;
    back.map_err(|e| format!("{KNOB} back to {before}: errno {e}"))?;
    Ok(())
}
ktest!("fs.mount.max", QemuOnly, mount_max_holds);
