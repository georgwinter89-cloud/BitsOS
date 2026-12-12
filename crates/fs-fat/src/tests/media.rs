//! A stick as `media` mounts it: owned by the person (vfat's uid=1000,gid=1000), its label and id as this host's
//! blkid reads the same image.
use super::util::*;
use crate::vol::{Clock, Options, Volume};
use block::mounted::Facts;
use std::path::Path;
use std::process::Command;
use std::string::String;
use std::vec::Vec;
use std::sync::Arc;
use uapi::errno::*;
use vfs::inode::Cred;
use vfs::ops::Ctx;
use vfs::setattr;

fn image(dir: &Path, args: &[&str]) -> std::path::PathBuf {
    let img = dir.join("stick.img");
    let _ = std::fs::remove_file(&img);
    let out = Command::new("mkfs.fat").args(["-F", "32", "-s", "1"]).args(args).arg("-C").arg(&img).arg("40960").output().unwrap();
    assert!(out.status.success(), "mkfs.fat: {}", String::from_utf8_lossy(&out.stderr));
    img
}

/// blkid's raw bytes for `tag` of an image (`-o value`; None when it reports none).
fn blkid_raw(img: &Path, tag: &str) -> Option<Vec<u8>> {
    let out = Command::new("blkid").args(["-p", "-o", "value", "-s", tag]).arg(img).output().expect("blkid (util-linux) runs");
    out.stdout.strip_suffix(b"\n").filter(|t| !t.is_empty()).map(<[u8]>::to_vec)
}

/// blkid's LABEL and UUID of an image, unescaped (None when it reports none).
fn blkid(img: &Path) -> (Option<String>, Option<String>) {
    let text = |tag: &str| blkid_raw(img, tag).map(|b| String::from_utf8(b).expect("an ASCII label"));
    (text("LABEL"), text("UUID"))
}

/// Overwrites the first entries of the root directory (cluster 2, as mkfs.fat lays out FAT32) with `entries`.
fn patch_root(img: &Path, entries: &[[u8; 32]]) {
    let mut b = std::fs::read(img).unwrap();
    let le16 = |o: usize| u64::from(u16::from_le_bytes([b[o], b[o + 1]]));
    let le32 = |o: usize| u64::from(u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]));
    assert_eq!(le32(44), 2, "the root starts at cluster 2");
    let at = ((le16(14) + u64::from(b[16]) * le32(36)) * 512) as usize;
    for (i, e) in entries.iter().enumerate() {
        b[at + i * 32..at + (i + 1) * 32].copy_from_slice(e);
    }
    std::fs::write(img, b).unwrap();
}

/// A volume-label-like root entry: `name`, `attr`, the cluster words at 20 and 26.
fn entry(name: &[u8; 11], attr: u8, high: u8, low: u8) -> [u8; 32] {
    let mut e = [0u8; 32];
    e[..11].copy_from_slice(name);
    e[11] = attr;
    e[20] = high;
    e[26] = low;
    e
}

fn mount_person(img: &Path) -> (Arc<crate::MemDev>, Arc<Volume>) {
    let dev = load(img);
    let vol = Volume::mount(dev.clone(), Options { writable: true, stick: false, owner: crate::media::PERSON }, Clock::UTC_EPOCH).unwrap();
    (dev, vol)
}

/// A volume's label and id are what the host's blkid reads from the same image.
#[test]
fn label_and_id_are_what_blkid_reads() {
    let dir = scratch("media-blkid");
    for (args, label) in [
        (&["-n", "MEIN STICK", "-i", "1A2B3C4D"][..], Some("MEIN STICK")),
        (&["-i", "00000000"][..], None),
        (&["-n", "X", "-i", "DEADBEEF"][..], Some("X")),
    ] {
        let img = image(&dir, args);
        let (_dev, vol) = mount_person(&img);
        let (want_label, want_id) = blkid(&img);
        assert_eq!(vol.label().as_deref(), label, "{args:?}");
        assert_eq!(vol.label(), want_label, "{args:?}: blkid's LABEL");
        assert_eq!(vol.id(), want_id, "{args:?}: blkid's UUID");
    }
}

/// A label set only in the root directory (mlabel changes the root entry and the boot sector; a root entry over
/// mkfs's "NO NAME" boot label is what Windows' label command leaves): blkid's rule takes the root's.
#[test]
fn a_root_directory_label_wins_over_the_boot_sectors() {
    let dir = scratch("media-rootlabel");
    let img = image(&dir, &["-i", "11112222"]);
    let out = Command::new("mlabel").args(["-N", "11112222", "-i"]).arg(&img).arg("::Wurzel").output().unwrap();
    assert!(out.status.success(), "mlabel: {}", String::from_utf8_lossy(&out.stderr));
    let (_dev, vol) = mount_person(&img);
    assert_eq!(vol.label(), blkid(&img).0);
    assert_eq!(vol.label().as_deref().map(str::to_ascii_uppercase).as_deref(), Some("WURZEL"));
}

/// blkid's search for the root's label skips a volume entry that is also a directory and one that points at a
/// cluster; so does the kernel. A label byte above ASCII: blkid hands on the raw byte, BitsOS reads it as code
/// page 437 (blkid.rs says why), so the label is blkid's bytes through that code page.
#[test]
fn crafted_root_labels_are_read_as_blkid_reads_them() {
    let dir = scratch("media-crafted");
    let img = image(&dir, &["-n", "BOOTL", "-i", "33334444"]);
    patch_root(&img, &[entry(b"VOLDIR     ", 0x18, 0, 0), entry(b"CLUSTER    ", 0x08, 0, 5), entry(b"HIGH       ", 0x08, 1, 0), entry(b"RICHTIG    ", 0x08, 0, 0), [0; 32]]);
    let (_dev, vol) = mount_person(&img);
    assert_eq!(vol.label().as_deref(), Some("RICHTIG"));
    assert_eq!(vol.label(), blkid(&img).0);

    let img = image(&dir, &["-n", "BOOTL", "-i", "33334444"]);
    patch_root(&img, &[entry(b"F\x81R        ", 0x08, 0, 0), [0; 32]]);
    let (_dev, vol) = mount_person(&img);
    let raw = blkid_raw(&img, "LABEL").expect("blkid reports the label");
    assert_eq!(raw, b"F\x81R", "blkid's raw byte");
    assert_eq!(vol.label(), Some(raw.iter().map(|&b| crate::name::oem_char(b)).collect::<String>()));
    assert_eq!(vol.label().as_deref(), Some("FüR"));
}

/// A mounted stick is the person's (uid=1000,gid=1000): she writes there and every node she makes is hers.
#[test]
fn a_stick_is_the_persons() {
    let dir = scratch("media-owner");
    let img = image(&dir, &["-n", "PERSON"]);
    let (dev, vol) = mount_person(&img);
    let ns = vfs::MountNs::new_empty();
    let m = crate::glue::mount(&vol, &ns, "/media/PERSON", false).unwrap();
    assert!(m.sb.options().starts_with(",uid=1000,gid=1000,fmask=0022,dmask=0022,"), "{}", m.sb.options());
    let person = Ctx { cred: Cred { uid: 1000, gid: 1000 }, ..Ctx::kernel(&ns) };
    let root = ns.lookup_path(b"/media/PERSON", false).unwrap().attr();
    assert_eq!((root.uid, root.gid, root.mode & 0o7777), (1000, 1000, 0o755));
    // The person writes there (uid 1000's own rights), and every node is hers.
    person.mkdir(None, b"/media/PERSON/Ordner", 0o755).unwrap();
    let f = person.open(None, b"/media/PERSON/Ordner/brief.txt", vfs::abi::O_WRONLY | vfs::abi::O_CREAT, 0o644).unwrap();
    assert_eq!(f.write(b"Hallo"), Ok(5));
    drop(f);
    for p in ["/media/PERSON/Ordner", "/media/PERSON/Ordner/brief.txt"] {
        let a = ns.lookup_path(p.as_bytes(), false).unwrap().attr();
        assert_eq!((a.uid, a.gid, a.mode & 0o7777), (1000, 1000, 0o755), "{p}");
    }
    // vfat keeps its fixed owner: chown to the owner it has passes, to anyone else (root too) is EPERM.
    let p = person.lookup(None, b"/media/PERSON/Ordner/brief.txt", false).unwrap();
    person.setattr(&p, |m| setattr::chown(m, Cred { uid: 1000, gid: 1000 }, 1000, 1000)).unwrap();
    assert_eq!(Ctx::kernel(&ns).setattr(&p, |m| setattr::chown(m, Cred::ROOT, 0, u32::MAX)), Err(EPERM));
    // Another user may read but not write.
    let other = Ctx { cred: Cred { uid: 1001, gid: 1001 }, ..Ctx::kernel(&ns) };
    assert_eq!(other.open(None, b"/media/PERSON/fremd.txt", vfs::abi::O_WRONLY | vfs::abi::O_CREAT, 0o644).err(), Some(EACCES));
    vol.sync(true).unwrap();
    assert_clean(&dir, &dev.image());
}
