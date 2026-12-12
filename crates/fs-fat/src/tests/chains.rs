//! Audit B6: a cluster chain is walked only as far as Linux walks one (the largest file; a directory only as far
//! as V2 holds one in memory, `chain_max`; or just the clusters a read needs), through the real walks (mount,
//! lookup, peek, the crash area's cross-link check), and the FAT sectors read on the way are given back under memory
//! pressure (never one with changes not yet written).

use super::hostile::{base, entry, first_cluster, set_fat};
use super::util::*;
use crate::fat::EOC;
use crate::vol::{Clock, Options, Volume};
use crate::MemDev;
use vfs::ops::Ctx;
use std::sync::Arc;
use std::vec::Vec;
use uapi::errno::*;
use vfs::meta_shrink::{Level, MetaShrink};

/// One link per FAT sector (128 entries of 512 bytes): every link of a walk is a sector read.
const STRIDE: u32 = 128;
const LINKS: u32 = 600;

/// ONE.TXT (100 bytes) with a chain of `LINKS` clusters after its first, each in a FAT sector of its own.
fn long_chain(tag: &str) -> (Arc<MemDev>, u32) {
    let dir = scratch(tag);
    let mut b = base(&dir);
    let one = entry(&b, b"ONE     TXT");
    let c0 = first_cluster(&b, one);
    let mut prev = c0;
    for k in 1..=LINKS {
        let c = 1000 + STRIDE * k;
        set_fat(&mut b, prev, c);
        prev = c;
    }
    set_fat(&mut b, prev, EOC);
    std::fs::remove_dir_all(&dir).ok();
    (Arc::new(MemDev::new(b, 512)), c0)
}

/// Reading the first 64 bytes of a file with a long chain reads one FAT sector and one cluster, not the whole chain.
#[test]
fn a_read_of_a_files_start_walks_only_its_clusters() {
    let (dev, _) = long_chain("chain-peek");
    let vol = mount_plain(&dev);
    let e = vol.peek(&[b"ONE.TXT"]).unwrap().unwrap();
    vol.st.lock().fat.shrink(true);
    let r0 = dev.read_bytes();
    assert_eq!(vol.peek_read(&e, 64).unwrap(), pattern(100, 2)[..64]);
    // One FAT sector and one cluster; the whole chain would be LINKS sectors more.
    assert!(dev.read_bytes() - r0 <= 2 * 512, "read {} bytes", dev.read_bytes() - r0);
}

/// A cluster chain longer than the bound asked for answers EIO after reading at most that many FAT sectors.
#[test]
fn a_chain_past_its_bound_stops_there() {
    let (dev, c0) = long_chain("chain-bound");
    let vol = mount_plain(&dev);
    let mut st = vol.st.lock();
    st.fat.shrink(true);
    let r0 = dev.read_bytes();
    assert_eq!(st.fat.chain(&*vol.dev, c0, 100), Err(EIO));
    assert!(dev.read_bytes() - r0 <= 100 * 512, "walked past the bound: read {} bytes", dev.read_bytes() - r0);
    assert_eq!(st.fat.chain(&*vol.dev, c0, LINKS as usize + 1).map(|c| c.len()), Ok(LINKS as usize + 1));
    assert_eq!(st.fat.head(&*vol.dev, c0, 3).map(|c| c.len()), Ok(3));
}

/// The bounds: a file what 4 GiB - 1 bytes span (Linux's), a directory 2 MiB (65536 entries, V2's).
#[test]
fn the_chain_bounds() {
    let dir = scratch("chain-max");
    let dev = Arc::new(MemDev::new(base(&dir), 512));
    let vol = mount_plain(&dev);
    assert_eq!(crate::vol::chain_max(&vol.geo, true), 4096);
    assert_eq!(crate::vol::chain_max(&vol.geo, false), 8 << 20);
    std::fs::remove_dir_all(&dir).ok();
}

/// Cached FAT sectors are given back under memory pressure (a light round only after a second pass); changed ones stay until written.
#[test]
fn fat_sectors_go_back_under_pressure_changed_ones_stay() {
    let dir = scratch("chain-shrink");
    let dev = Arc::new(MemDev::new(base(&dir), 512));
    let vol = mount_plain(&dev);
    let ns = view(&vol);
    let read: Vec<u8> = ns.read_file("/boot/D/FILE.BIN", 1 << 20).unwrap();
    assert_eq!(read, pattern(5000, 1));
    // A light round passes over sectors used since the last one, the next takes them.
    assert_eq!(vol.shrink_meta(Level::Idle), 0);
    assert!(vol.shrink_meta(Level::Idle) > 0);
    let fill = |vol: &crate::Volume| {
        let mut st = vol.st.lock();
        for c in [3000, 6000, 9000] {
            st.fat.get(&*vol.dev, c).unwrap();
        }
    };
    fill(&vol);
    // A changed sector (not written out yet) stays through the hardest round.
    let free = {
        let mut st = vol.st.lock();
        let c = st.fat.find_free(&*vol.dev, 1).unwrap()[0];
        st.fat.set(&*vol.dev, c, EOC).unwrap();
        c
    };
    assert!(vol.shrink_meta(Level::All) > 0);
    let mut st = vol.st.lock();
    assert_eq!(st.fat.get(&*vol.dev, free), Ok(EOC & 0x0FFF_FFFF), "the change is still there");
    st.fat.set(&*vol.dev, free, 0).unwrap();
    st.fat.write_out(&*vol.dev).unwrap();
    drop(st);
    // The registration: the reclaim thread's round reaches the mounted volume.
    fill(&vol);
    assert!(vfs::meta_shrink::run(Level::All) > 0);
    assert_eq!(ns.read_file("/boot/D/FILE.BIN", 1 << 20).unwrap(), pattern(5000, 1), "read again from the disk");
    drop(ns);
    std::fs::remove_dir_all(&dir).ok();
}

/// The 40 MiB base image (512-byte clusters: a directory may have 4096) with the chain that starts at `first`
/// made `clusters` long, through free clusters that hold zeros.
fn lengthened(b: &mut [u8], first: u32, clusters: u32) {
    let mut prev = first;
    for k in 1..clusters {
        let c = 30_000 + k;
        set_fat(b, prev, c);
        prev = c;
    }
    set_fat(b, prev, EOC);
}

fn mounted(b: Vec<u8>) -> Result<Arc<Volume>, &'static str> {
    Volume::mount(Arc::new(MemDev::new(b, 512)), Options { writable: true, stick: false, owner: (0, 0) }, Clock::UTC_EPOCH)
}

/// A directory chain one cluster past V2's 2 MiB directory bound answers EIO through lookup and through peek; at the bound it reads.
#[test]
fn a_directory_past_its_bound_is_eio_through_lookup_and_peek() {
    let dir = scratch("chain-dir-bound");
    let image = base(&dir);
    std::fs::remove_dir_all(&dir).ok();
    let d = first_cluster(&image, entry(&image, b"D          "));
    for (clusters, ok) in [(4096, true), (4097, false)] {
        let mut b = image.clone();
        lengthened(&mut b, d, clusters);
        let vol = mounted(b.clone()).unwrap();
        let ns = view(&vol);
        let got = ns.read_file("/boot/D/FILE.BIN", 1 << 20);
        assert_eq!(got.as_ref().map(|v| v.len()).map_err(|e| *e), if ok { Ok(5000) } else { Err(EIO) }, "lookup, {clusters} clusters");
        drop(ns);
        let vol = mounted(b).unwrap();
        let peek = vol.peek(&[b"D", b"FILE.BIN"]).map(|e| e.is_some());
        assert_eq!(peek, if ok { Ok(true) } else { Err(EIO) }, "peek, {clusters} clusters");
    }
}

/// A root directory chain past the directory bound makes the mount fail; at the bound the volume mounts.
#[test]
fn a_root_past_its_bound_is_refused_at_mount() {
    let dir = scratch("chain-root-bound");
    let image = base(&dir);
    std::fs::remove_dir_all(&dir).ok();
    let root = u32::from_le_bytes(image[44..48].try_into().unwrap());
    for (clusters, ok) in [(4096, true), (4097, false)] {
        let mut b = image.clone();
        lengthened(&mut b, root, clusters);
        assert_eq!(mounted(b).is_ok(), ok, "root of {clusters} clusters");
    }
}

/// The crash area's cross-link check walks every directory with the same bound.
#[test]
fn the_cross_link_walk_stops_at_a_directory_past_its_bound() {
    let dir = scratch("chain-cross-bound");
    let image = base(&dir);
    std::fs::remove_dir_all(&dir).ok();
    let d = first_cluster(&image, entry(&image, b"D          "));
    for (clusters, want) in [(4096, Ok(0)), (4097, Err(EIO))] {
        let mut b = image.clone();
        lengthened(&mut b, d, clusters);
        let vol = mounted(b).unwrap();
        let ns = view(&vol);
        let f = Ctx::kernel(&ns).open(None, b"/boot/ONE.TXT", vfs::abi::O_RDONLY, 0).unwrap();
        let ino = f.inode().unwrap().meta.ino;
        assert_eq!(vol.foreign_links(ino), want, "{clusters} clusters");
    }
}
