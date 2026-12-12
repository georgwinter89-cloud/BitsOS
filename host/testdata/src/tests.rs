//! The prepared data volume read back through the pool and ext4, as the kernel and bitsinstall read it.
use super::*;
use std::os::unix::fs::FileExt;

const C: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("testdata-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join("data.img")
}

/// The grant made on the host reads back root-only where bitsinstall reads it, at the size data_img_mb names.
#[test]
fn the_grant_is_kept_root_only_where_bitsinstall_reads_it() {
    let img = scratch("grant");
    let g = Grant { client: C.into(), until: 1_800_000_000 + mcp_wire::access::MAX_S, set_at: 1_800_000_000, nvme: false };
    make(&img, 64, &g).unwrap();
    assert_eq!(std::fs::metadata(&img).unwrap().len(), 64 << 20, "the size data_img_mb names");
    let k = read_back(&img, Place::image()).unwrap();
    assert_eq!((k.grants, k.bad_lines), (vec![g], 0));
    // bitsinstall's store.rs `owned`: uid 0, no group or other write; the kernel's file tools never reach it.
    assert_eq!(k.dir, (0, 0o040_700));
    assert_eq!(k.file, (0, 0o100_600));
    // A second make replaces the image whole (an image made again for the next run).
    let g2 = Grant { client: C.into(), until: 1_900_000_000 + 60, set_at: 1_900_000_000, nvme: false };
    make(&img, 64, &g2).unwrap();
    assert_eq!(read_back(&img, Place::image()).unwrap().grants, vec![g2]);
    std::fs::remove_dir_all(img.parent().unwrap()).unwrap();
}

/// A file that holds no pool is named as such and not read as a data volume.
#[test]
fn a_file_without_a_pool_is_named_not_read() {
    let img = scratch("plain");
    std::fs::write(&img, vec![0u8; 1 << 20]).unwrap();
    assert!(read_back(&img, Place::image()).err().unwrap().starts_with("no bitsvol pool in "));
    std::fs::remove_dir_all(img.parent().unwrap()).unwrap();
}

/// A pool on a partition of a bigger image (an NVMe window: blocks of 512 from a byte offset), made by the kernel's
/// own code, gets the grant beside what it holds; the bytes before the partition stay as they were.
#[test]
fn a_grant_goes_into_a_pool_on_a_partition() {
    let img = scratch("window");
    let at = Place { base: 1 << 20, len: Some(64 << 20), bs: 512 };
    let f = std::fs::File::create(&img).unwrap();
    f.set_len((1 << 20) + (64 << 20) + 8192).unwrap();
    f.write_all_at(&[0xa5; 4096], 4096).unwrap();
    f.write_all_at(&[0x5a; 4096], (1 << 20) + (64 << 20) + 4096).unwrap();
    drop(f);
    data::format_pool(open(&img, at, true).unwrap(), b"window").unwrap();
    let g = Grant { client: C.into(), until: 1_800_000_060, set_at: 1_800_000_000, nvme: false };
    add_grant(&img, at, &g).unwrap();
    let k = read_back(&img, at).unwrap();
    assert_eq!((k.grants, k.dir.0, k.file), (vec![g.clone()], 0, (0, 0o100_600)));
    // Again (the next run of the scenario): the folder is kept, the file replaced.
    add_grant(&img, at, &g).unwrap();
    assert_eq!(read_back(&img, at).unwrap().grants, vec![g]);
    let mut head = vec![0u8; 4096];
    std::fs::File::open(&img).unwrap().read_exact_at(&mut head, 4096).unwrap();
    assert_eq!(head, vec![0xa5; 4096], "nothing before the partition was written");
    std::fs::File::open(&img).unwrap().read_exact_at(&mut head, (1 << 20) + (64 << 20) + 4096).unwrap();
    assert_eq!(head, vec![0x5a; 4096], "nothing after it either");
    assert!(add_grant(&img, Place { base: 1 << 20, len: Some(1 << 30), bs: 512 }, &Grant { client: C.into(), until: 2, set_at: 1, nvme: false }).unwrap_err().contains("no 1073741824 at"));
    assert!(read_back(&img, Place::image()).err().unwrap().starts_with("no bitsvol pool in "), "the pool is at its offset only");
    std::fs::remove_dir_all(img.parent().unwrap()).unwrap();
}
