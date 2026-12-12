//! BitsOS's data area read on the host, read only (Georg 25.11.2026: the round's journal read under CachyOS). The
//! bitsvol pool on a partition or in an image file is opened over a device that refuses every write, its volume
//! "data" mounted read-only (a journal that needs recovery is replayed in memory only), and one folder of it copied
//! into a host folder. `copy_out` (ignored) is the tool of host/gaming-pc/datalese.sh, which runs it as root on the
//! Lexar's data partition; `a_folder_of_a_pool_image_is_copied_out_and_nothing_is_written` holds it on an image.

use super::util::*;
use crate::data;
use crate::dir::{FT_DIR, FT_REG};
use crate::imgblk::{BlockDev, ImageBlock};
use crate::inode::ROOT;
use crate::{Options, Volume, mount};
use bitsvol::{Config, Pool, PoolHandle};
use std::io::{Seek, SeekFrom};
use std::path::Path;
use std::string::String;
use std::sync::Arc;
use std::vec::Vec;
use std::{format, vec};
use vfs::ops::Ctx;

/// What was copied: files and their bytes, and the names left out (not a file or folder: links, devices).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Copied {
    pub files: u64,
    pub bytes: u64,
    pub skipped: Vec<String>,
}

/// Volume "data" of the pool on the file or partition `src` (blocks of `bs` bytes), mounted read-only.
fn open_read_only(src: &Path, bs: u32) -> Result<Arc<Volume>, String> {
    let mut f = std::fs::File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
    // A partition's metadata says 0 bytes: its end says how big it is.
    let len = f.seek(SeekFrom::End(0)).map_err(|e| format!("{}: {e}", src.display()))?;
    let pool = Pool::open(Arc::new(HostFile { file: f, len, bs }), Config::default()).map_err(|e| format!("no bitsvol pool on {}: {e:?}", src.display()))?;
    let id = pool.list().map_err(|e| format!("the pool's volumes: {e:?}"))?.into_iter().find(|v| v.label == data::VOLUME && !v.snapshot).ok_or("the pool holds no volume \"data\"")?.id;
    let vd = PoolHandle::new(pool, data::VOLUME).open_volume(id).map_err(|e| format!("volume data: {e:?}"))?;
    Volume::mount(Arc::new(BlockDev::new(Arc::new(vd))), Options { writable: false, now }).map_err(|e| format!("ext4 on volume data: errno {e}"))
}

/// The inode of `path` below the volume's root, by listing.
fn find(v: &Volume, path: &str) -> Result<(u32, u8), String> {
    let mut cur = (ROOT, FT_DIR);
    for part in path.split('/').filter(|p| !p.is_empty()) {
        let l = v.list(cur.0).map_err(|e| format!("{path}: errno {e}"))?;
        let (_, ino, ft) = l.into_iter().find(|(n, _, _)| n == part.as_bytes()).ok_or_else(|| format!("/data/{path}: no {part}"))?;
        cur = (ino, ft);
    }
    Ok(cur)
}

/// `ino` (a file or a folder) copied to `dst` on the host.
fn copy(v: &Volume, ino: u32, ft: u8, name: &str, dst: &Path, out: &mut Copied) -> Result<(), String> {
    match ft {
        FT_DIR => {
            std::fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
            let mut l = v.list(ino).map_err(|e| format!("{name}: errno {e}"))?;
            l.sort();
            for (n, child, cft) in l {
                let n = String::from_utf8_lossy(&n).into_owned();
                if n == "." || n == ".." {
                    continue;
                }
                copy(v, child, cft, &format!("{name}/{n}"), &dst.join(&n), out)?;
            }
        }
        FT_REG => {
            let size = v.stat(ino).map_err(|e| format!("{name}: errno {e}"))?.size();
            let mut bytes = Vec::with_capacity(size as usize);
            let mut buf = vec![0u8; 1 << 20];
            while (bytes.len() as u64) < size {
                let n = v.read(ino, bytes.len() as u64, &mut buf).map_err(|e| format!("{name}: errno {e}"))?;
                if n == 0 {
                    return Err(format!("{name}: ends after {} of its {size} bytes", bytes.len()));
                }
                bytes.extend_from_slice(&buf[..n]);
            }
            std::fs::write(dst, &bytes).map_err(|e| format!("{}: {e}", dst.display()))?;
            out.files += 1;
            out.bytes += size;
        }
        _ => out.skipped.push(String::from(name)),
    }
    Ok(())
}

/// `path` (below /data) of the data area on `src` (blocks of `bs` bytes) copied into `dst`.
pub fn copy_out_of(src: &Path, bs: u32, path: &str, dst: &Path) -> Result<Copied, String> {
    let v = open_read_only(src, bs)?;
    let (ino, ft) = find(&v, path)?;
    let mut out = Copied::default();
    copy(&v, ino, ft, path, dst, &mut out)?;
    Ok(out)
}

/// BITSDATA_SRC=<partition or pool image> BITSDATA_BS=<its block size> BITSDATA_PATH=<path below /data>
/// BITSDATA_OUT=<host folder>. Decision:
/// ignored in the host tests because it is the tool of host/gaming-pc/datalese.sh on the real partition; the test
/// below holds the same function on an image.
#[test]
#[ignore]
fn copy_out() {
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is not set"));
    let (src, path, dst) = (var("BITSDATA_SRC"), var("BITSDATA_PATH"), var("BITSDATA_OUT"));
    let bs: u32 = var("BITSDATA_BS").parse().unwrap_or_else(|_| panic!("BITSDATA_BS is no number"));
    match copy_out_of(Path::new(&src), bs, &path, Path::new(&dst)) {
        Ok(c) => {
            std::println!("datalese: /data/{path} -> {dst}: {} files, {} bytes", c.files, c.bytes);
            for s in c.skipped {
                std::println!("datalese: left out (no file or folder): {s}");
            }
        }
        Err(e) => panic!("datalese: {e}"),
    }
}

#[test]
fn a_folder_of_a_pool_image_is_copied_out_and_nothing_is_written() {
    let s = Scratch::alone();
    let ns = vfs::MountNs::new_empty();
    ns.mkdir_p("/boot/BITSOS2").unwrap();
    ns.create_file_bytes(data::IMAGE.as_bytes(), 0o644, &[]).unwrap();
    let file = ns.lookup(data::IMAGE).unwrap().inode.clone();
    file.truncate(64 << 20).unwrap();
    data::format_pool(Arc::new(ImageBlock::new("data.img", file.clone(), true).unwrap()), b"bitsdata").unwrap();
    let segment: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 253) as u8).collect();
    {
        let ib: Arc<dyn devmodel::block::BlockDevice> = Arc::new(ImageBlock::new("data.img", file.clone(), true).unwrap());
        let pool = Pool::open(ib, Config::default()).unwrap();
        let id = pool.list().unwrap().into_iter().find(|v| v.label == data::VOLUME).unwrap().id;
        let dev = Arc::new(BlockDev::new(Arc::new(PoolHandle::new(pool, data::VOLUME).open_volume(id).unwrap())));
        let (_v, _m) = mount::mount_dev(dev, None, &ns, data::AT, opts()).unwrap();
        ns.mkdir_p("/data/system/journal/old").unwrap();
        ns.create_file_bytes(b"/data/system/journal/j-01764000000.bj", 0o644, &segment).unwrap();
        ns.create_file_bytes(b"/data/system/journal/old/state", 0o644, b"off=60\n").unwrap();
        ns.create_file_bytes(b"/data/system/other", 0o644, b"not copied").unwrap();
        Ctx::kernel(&ns).symlink(b"j-01764000000.bj", None, b"/data/system/journal/latest").unwrap();
        assert!(vfs::writeback::sync_all().failed == 0);
    }
    let img_path = s.path("pool.img");
    let mut img = vec![0u8; 64 << 20];
    assert_eq!(file.read_at(0, &mut img).unwrap(), img.len());
    std::fs::write(&img_path, &img).unwrap();
    let dst = s.path("out");
    let c = copy_out_of(&img_path, 4096, "system/journal", &dst).unwrap();
    assert_eq!((c.files, c.bytes), (2, segment.len() as u64 + 7));
    assert_eq!(c.skipped, vec![String::from("system/journal/latest")], "a link is named, not followed");
    assert_eq!(std::fs::read(dst.join("j-01764000000.bj")).unwrap(), segment);
    assert_eq!(std::fs::read(dst.join("old/state")).unwrap(), b"off=60\n");
    assert!(!dst.join("other").exists());
    assert_eq!(std::fs::read(&img_path).unwrap(), img, "the image is byte for byte what it was");
    // What is not there is named.
    assert_eq!(copy_out_of(&img_path, 4096, "system/nothing", &s.path("none")).unwrap_err(), "/data/system/nothing: no nothing");
    let plain = s.path("plain.img");
    std::fs::write(&plain, vec![0u8; 1 << 20]).unwrap();
    assert!(copy_out_of(&plain, 4096, "system", &s.path("x")).unwrap_err().starts_with("no bitsvol pool on "));
    // A pool read with another block size than it was made on is refused, not misread.
    assert!(copy_out_of(&img_path, 512, "system/journal", &s.path("y")).unwrap_err().contains("block size differs from the device"));
}

