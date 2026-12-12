//! The listing against made-up sysfs trees: a machine with internal disks, a stick, a live system on USB, a card
//! reader and fixed or 4Kn USB disks.

use super::*;

struct Fake {
    root: PathBuf,
}

impl Fake {
    fn new() -> Fake {
        let root = std::env::temp_dir().join(format!("bi-sysfs-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["sys/block", "proc/self", "dev"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        Fake { root }
    }
    fn w(&self, rel: &str, text: &str) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, format!("{text}\n")).unwrap();
    }
    /// A disk at `devpath` (below sys/devices) with partitions (name, dev).
    fn disk(&self, name: &str, devpath: &str, dev: &str, sectors: u64, removable: bool, parts: &[(&str, &str)]) {
        let node = format!("sys/devices/{devpath}/block/{name}");
        self.w(&format!("{node}/size"), &sectors.to_string());
        self.w(&format!("{node}/queue/logical_block_size"), "512");
        self.w(&format!("{node}/removable"), if removable { "1" } else { "0" });
        self.w(&format!("{node}/dev"), dev);
        std::fs::create_dir_all(self.root.join(&node).join("holders")).unwrap();
        std::os::unix::fs::symlink(self.root.join(format!("sys/devices/{devpath}")), self.root.join(&node).join("device")).unwrap();
        for (p, pd) in parts {
            self.w(&format!("{node}/{p}/partition"), "1");
            self.w(&format!("{node}/{p}/dev"), pd);
            std::fs::create_dir_all(self.root.join(&node).join(p).join("holders")).unwrap();
        }
        std::os::unix::fs::symlink(self.root.join(&node), self.root.join("sys/block").join(name)).unwrap();
    }
    fn usb(&self, devpath_usb: &str, vendor: &str, model: &str, serial: &str) {
        self.w(&format!("sys/devices/{devpath_usb}/idVendor"), "0781");
        self.w(&format!("sys/devices/{devpath_usb}/serial"), serial);
        self.w(&format!("sys/devices/{devpath_usb}/manufacturer"), vendor);
        self.w(&format!("sys/devices/{devpath_usb}/product"), model);
    }
    fn list(&self) -> Vec<Disk> {
        Linux { root: self.root.clone() }.list().unwrap()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const USB_STICK: &str = "pci0000:00/0000:00:14.0/usb2/2-1";
const USB_DISK: &str = "pci0000:00/0000:00:14.0/usb2/2-2";
const USB_SD: &str = "pci0000:00/0000:00:14.0/usb1/1-4";

fn machine() -> Fake {
    let f = Fake::new();
    // Internal NVMe and SATA: never USB, never removable.
    f.disk("nvme0n1", "pci0000:00/0000:00:02.4/0000:02:00.0/nvme/nvme0", "259:0", 2_000_409_264, false, &[("nvme0n1p1", "259:1"), ("nvme0n1p2", "259:2")]);
    f.disk("sda", "pci0000:00/0000:00:17.0/ata1/host0/target0:0:0/0:0:0:0", "8:0", 976_773_168, false, &[("sda1", "8:1")]);
    // The USB stick to write.
    f.usb(USB_STICK, "SanDisk", "Cruzer Blade", "4C530001230726111403");
    f.disk("sdb", &format!("{USB_STICK}/2-1:1.0/host6/target6:0:0/6:0:0:0"), "8:16", 60_555_264, true, &[("sdb1", "8:17")]);
    f.w(&format!("sys/devices/{USB_STICK}/2-1:1.0/host6/target6:0:0/6:0:0:0/vendor"), "SanDisk ");
    f.w(&format!("sys/devices/{USB_STICK}/2-1:1.0/host6/target6:0:0/6:0:0:0/model"), "Cruzer Blade    ");
    // A USB disk that holds the running system's root (a live system started from it).
    f.usb(USB_DISK, "Samsung", "Portable SSD T7", "S6WYNS0T123456");
    f.disk("sdc", &format!("{USB_DISK}/2-2:1.0/host7/target7:0:0/7:0:0:0"), "8:32", 1_953_525_168, true, &[("sdc1", "8:33"), ("sdc2", "8:34")]);
    // A USB card reader: one slot with a card, one empty slot.
    f.usb(USB_SD, "Generic", "SD Reader", "000000000819");
    f.disk("sdd", &format!("{USB_SD}/1-4:1.0/host8/target8:0:0/8:0:0:0"), "8:48", 0, true, &[]);
    // The laptop's own SD slot on the MMC bus: removable, but not USB.
    f.disk("mmcblk0", "pci0000:00/0000:00:1c.0/0000:01:00.0/mmc_host/mmc0/mmc0:aaaa", "179:0", 62_333_952, true, &[("mmcblk0p1", "179:1")]);
    f.w(
        "proc/self/mountinfo",
        "22 1 0:34 / / rw,relatime shared:1 - btrfs /dev/sdc2 rw,ssd\n\
         23 22 259:1 / /boot rw,relatime shared:2 - vfat /dev/nvme0n1p1 rw\n\
         40 22 8:17 / /run/media/me/STICK rw,nosuid shared:9 - vfat /dev/sdb1 rw\n\
         41 22 179:1 / /run/media/me/SD rw shared:10 - vfat /dev/mmcblk0p1 rw",
    );
    f.w("proc/swaps", "Filename\tType\tSize\tUsed\tPriority\n/dev/nvme0n1p2\tpartition\t8388604\t0\t-2");
    f
}

#[test]
fn only_removable_usb_sticks_are_offered() {
    let f = machine();
    let all = f.list();
    let names: Vec<&str> = all.iter().map(|d| d.id.rsplit_once('-').unwrap().0).collect();
    // NVMe, SATA and the MMC slot are not even listed; the system disk and the empty slot are listed, not offered.
    assert_eq!(names, ["sdb-31.0G", "sdc-1000.2G", "sdd-0.0G"]);
    assert_eq!(all[0].id, disk_id("sdb", 60_555_264 * 512, "SanDisk", "Cruzer Blade", "4C530001230726111403"));
    let offered: Vec<&Disk> = all.iter().filter(|d| d.offered()).collect();
    assert_eq!(offered.len(), 1);
    let s = offered[0];
    assert_eq!((s.vendor.as_str(), s.model.as_str(), s.serial.as_str()), ("SanDisk", "Cruzer Blade", "4C530001230726111403"));
    assert_eq!(s.size, 60_555_264 * 512);
    assert_eq!(s.mounted, ["/run/media/me/STICK"]);
    assert_eq!(s.path, f.root.join("dev/sdb"));
    let sys = all.iter().find(|d| d.id.starts_with("sdc")).unwrap();
    assert!(sys.system.as_deref().unwrap().contains("running system's /"), "{:?}", sys.system);
}

#[test]
fn a_disk_under_device_mapper_or_swap_is_the_systems() {
    let f = machine();
    // The stick's partition carries a LUKS mapping that is mounted somewhere harmless: still in use.
    std::fs::create_dir_all(f.root.join("sys/devices/virtual/block/dm-0")).unwrap();
    f.w("sys/devices/virtual/block/dm-0/dev", "254:0");
    std::os::unix::fs::symlink(f.root.join("sys/devices/virtual/block/dm-0"), f.root.join("sys/block/dm-0")).unwrap();
    let holder = f.root.join(format!("sys/devices/{USB_STICK}/2-1:1.0/host6/target6:0:0/6:0:0:0/block/sdb/sdb1/holders/dm-0"));
    std::fs::create_dir_all(holder).unwrap();
    let sdb = f.list().into_iter().find(|d| d.id.starts_with("sdb")).unwrap();
    assert!(!sdb.offered() && sdb.system.is_some());
    // Swap on the stick.
    let f = machine();
    f.w("proc/swaps", "Filename\tType\tSize\tUsed\tPriority\n/dev/sdb1\tpartition\t100\t0\t-2");
    let sdb = f.list().into_iter().find(|d| d.id.starts_with("sdb")).unwrap();
    assert!(sdb.system.as_deref().unwrap().contains("swap"));
}

#[test]
fn fixed_and_4k_usb_disks_are_listed_but_not_offered() {
    let f = machine();
    f.usb("pci0000:00/0000:00:14.0/usb2/2-3", "Samsung", "Portable SSD T5", "S49WNP0N1234");
    f.disk("sde", "pci0000:00/0000:00:14.0/usb2/2-3/2-3:1.0/host9/target9:0:0/9:0:0:0", "8:64", 1_000_215_216, false, &[("sde1", "8:65")]);
    f.usb("pci0000:00/0000:00:14.0/usb2/2-4", "Generic", "4Kn Stick", "4K0001");
    f.disk("sdf", "pci0000:00/0000:00:14.0/usb2/2-4/2-4:1.0/host10/target10:0:0/10:0:0:0", "8:80", 60_555_264, true, &[]);
    f.w("sys/devices/pci0000:00/0000:00:14.0/usb2/2-4/2-4:1.0/host10/target10:0:0/10:0:0:0/block/sdf/queue/logical_block_size", "4096");
    let all = f.list();
    let sde = all.iter().find(|d| d.id.starts_with("sde-")).expect("a fixed USB disk is listed");
    assert!(sde.why_not().unwrap().contains("fixed disk"), "{:?}", sde.why_not());
    let sdf = all.iter().find(|d| d.id.starts_with("sdf-")).unwrap();
    assert!(sdf.why_not().unwrap().contains("4096-byte sectors"), "{:?}", sdf.why_not());
    assert!(Linux { root: f.root.clone() }.open(sdf).err().unwrap().contains("4096"));
}

#[test]
fn mounted_sticks_are_not_opened() {
    let f = machine();
    let sdb = f.list().into_iter().find(|d| d.id.starts_with("sdb")).unwrap();
    let e = Linux { root: f.root.clone() }.open(&sdb).err().unwrap();
    assert!(e.contains("unmount") && e.contains("sudo umount /run/media/me/STICK"), "{e}");
    assert_eq!(shell_word("/run/media/me/MY STICK"), "'/run/media/me/MY STICK'");
}

#[test]
fn mountinfo_escapes() {
    let m = mounts("40 22 8:17 / /run/media/me/MY\\040STICK rw - vfat /dev/sdb1 rw");
    assert_eq!(m[0].point, "/run/media/me/MY STICK");
    assert_eq!(m[0].source, "/dev/sdb1");
}

/// Outcome 3 (build rule 6): an attribute that cannot be read is noted on stderr and the listing is what it always
/// was (here: the stick's serial is empty); an attribute a device does not have is no note.
#[test]
fn an_unreadable_attribute_is_noted_and_the_list_stays() {
    use std::os::unix::fs::PermissionsExt;
    let f = machine();
    let serial = f.root.join(format!("sys/devices/{USB_STICK}/serial"));
    std::fs::set_permissions(&serial, std::fs::Permissions::from_mode(0)).unwrap();
    assert!(std::fs::File::open(&serial).is_err(), "still readable at mode 0: the host tests do not run as root");
    crate::ui::take_notes();
    let all = f.list();
    let notes = crate::ui::take_notes();
    assert!(notes.iter().any(|n| n.starts_with("bitsos-install: note: cannot read") && n.contains("serial")), "{notes:?}");
    assert!(notes.iter().all(|n| n.contains("serial")), "{notes:?}");
    assert!(all.iter().any(|d| d.vendor == "SanDisk" && d.serial.is_empty()));
    std::fs::set_permissions(&serial, std::fs::Permissions::from_mode(0o644)).unwrap();
}

fn sdb(f: &Fake) -> Disk {
    f.list().into_iter().find(|d| d.id.starts_with("sdb")).expect("the stick is listed")
}

const SDB: &str = "sys/devices/pci0000:00/0000:00:14.0/usb2/2-1/2-1:1.0/host6/target6:0:0/6:0:0:0/block/sdb";

/// A /proc/swaps that cannot be read offers no disk (as on Windows); a kernel without one has no swap.
#[test]
fn unreadable_swaps_offer_no_disk() {
    let f = machine();
    std::fs::remove_file(f.root.join("proc/swaps")).unwrap();
    assert!(sdb(&f).system.is_none(), "no /proc/swaps: no swap");
    std::fs::create_dir(f.root.join("proc/swaps")).unwrap();
    let e = Linux { root: f.root.clone() }.list().unwrap_err();
    assert!(e.contains("proc/swaps") && e.ends_with("no disk is offered"), "{e}");
    std::fs::remove_dir(f.root.join("proc/swaps")).unwrap();
    std::fs::write(f.root.join("proc/swaps"), b"Filename\n/dev/\xff\xfe partition 1 0 -2\n").unwrap();
    assert!(Linux { root: f.root.clone() }.list().unwrap_err().contains("proc/swaps"));
}

/// A disk whose partitions or what sits on them cannot be read is listed with the reason and not offered (nor
/// opened); a partition without a holders folder or dev file is nothing stacked and no number.
#[test]
fn a_disk_whose_family_cannot_be_read_is_not_offered() {
    let f = machine();
    for p in ["sdb1/holders", "holders"] {
        std::fs::remove_dir(f.root.join(SDB).join(p)).unwrap();
    }
    std::fs::remove_file(f.root.join(SDB).join("sdb1/dev")).unwrap();
    let ok = sdb(&f);
    assert!(ok.system.is_none(), "{:?}", ok.system);
    assert_eq!(ok.mounted, ["/run/media/me/STICK"], "the mount is still found by its name");
    let cases: [(&str, fn(&Path)); 3] = [
        // Holders that are a file cannot be listed (ENOTDIR).
        ("sdb1/holders", |p| std::fs::write(p, b"x").unwrap()),
        // A dev attribute that is a folder cannot be read (EISDIR).
        ("sdb1/dev", |p| std::fs::create_dir(p).unwrap()),
        // A partition marker whose type cannot be read (a link to itself: ELOOP).
        ("sdb1/partition", |p| {
            std::fs::remove_file(p).unwrap();
            std::os::unix::fs::symlink(p, p).unwrap();
        }),
    ];
    for (rel, break_it) in cases {
        let f = machine();
        let p = f.root.join(SDB).join(rel);
        if rel.ends_with("dev") {
            std::fs::remove_file(&p).unwrap();
        } else if rel.ends_with("holders") {
            std::fs::remove_dir(&p).unwrap();
        }
        break_it(&p);
        let d = sdb(&f);
        let why = d.why_not().unwrap_or_default();
        assert!(!d.offered() && why.contains("cannot be read") && why.contains(rel), "{rel}: {why}");
        assert!(Linux { root: f.root.clone() }.open(&d).err().unwrap().contains("not offered"), "{rel}");
    }
}

/// The partition walk's decisions on an entry: not a folder is no partition; a type that cannot be read (no file
/// system here makes that happen, so the error is handed in) is an error.
#[test]
fn an_entry_whose_type_cannot_be_read_stops_the_walk() {
    let f = machine();
    let node = f.root.join(SDB);
    let mut seen = 0;
    for e in entries(&node).unwrap() {
        let name = e.file_name().to_string_lossy().into_owned();
        assert_eq!(is_partition(e.file_type(), &e.path()).unwrap(), name == "sdb1", "{name}");
        seen += 1;
    }
    assert!(seen > 3);
    let e = is_partition(Err(io::Error::other("injected")), &node.join("sdb1")).unwrap_err();
    assert!(e.contains("sdb1") && e.contains("injected"), "{e}");
    assert!(entries(&node.join("size")).unwrap_err().contains("size"), "a file is no folder");
    assert!(entries(&node.join("nothing")).unwrap().is_empty(), "not there: no entries");
}

/// A family too large to walk whole is not judged on a part of it: the disk is not offered, naming why. One at the
/// bound is walked whole (here its holders are device mapper devices, which is the reason it is not offered).
#[test]
fn a_family_too_large_to_walk_is_not_offered() {
    for (holders, too_many) in [(MAX_FAMILY - 2, false), (MAX_FAMILY - 1, true)] {
        let f = machine();
        // The disk and sdb1 are two of the family.
        for i in 0..holders {
            f.w(&format!("{SDB}/sdb1/holders/dm-{i}"), "");
        }
        let why = sdb(&f).why_not().unwrap_or_default();
        assert_eq!(why.contains(&format!("more than {MAX_FAMILY} devices sit on sdb")), too_many, "{holders}: {why}");
        assert_eq!(why.contains("device mapper"), !too_many, "{holders}: {why}");
    }
}
