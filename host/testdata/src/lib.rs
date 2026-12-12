//! QEMU test images only (wave 65, item MA; Georg 02.12.2026): `\BITSOS2\data.img` made on the host the way the
//! kernel makes it at a first boot (fs-ext4 `data::format_pool`: a bitsvol pool with the volume "data", ext4 in
//! it), with one MC-10 full-access grant already kept where bitsinstall keeps it (`/data/bitsos-access/grants`,
//! root's alone: the directory 0700, the file 0600, mcp-wire's file form). A scenario booted from such an image
//! reaches full access over TLS with nothing typed at the keyboard.
//!
//! `cargo xtask image --test-pairing` runs it; every release path refuses an image that carries it
//! (host/xtask/src/test_pairing.rs). Nothing of BitsOS itself changes: the kernel takes an existing data.img as it
//! takes the one it made, and bitsinstall reads the grant through its own checks.
//!
//! `add_grant` puts the same grant into a pool that exists already (a scenario's NVMe window, made by its own boot:
//! /data then lies there and bitsinstall reads the grant from it).

use bitsvol::{Config, Pool, PoolHandle};
use devmodel::DevError;
use devmodel::block::{BlockDevice, BlockInfo, IoPriority};
use fs_ext4::dir::{FT_DIR, FT_REG};
use fs_ext4::imgblk::BlockDev;
use fs_ext4::inode::ROOT;
use fs_ext4::{Options, Volume, data, mount};
use mcp_wire::access::{Grant, from_text, to_text};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::Arc;
use vfs::abi::Time;
use vfs::ops::Ctx;

/// bitsinstall's place for the grants (`access::DIR` below /data, file `grants`).
pub const DIR: &str = "bitsos-access";
pub const FILE: &str = "grants";
/// The pool's block size on an image file (fs-ext4 `imgblk::BS`; a pool keeps the block size it was made on).
const BS: u32 = 4096;

/// The image file on the host (from byte `base`, blocks of `bs`) as a block device.
struct HostFile {
    file: std::fs::File,
    base: u64,
    bs: u32,
    blocks: u64,
    writable: bool,
}

impl BlockDevice for HostFile {
    fn name(&self) -> &str {
        "data.img"
    }
    fn info(&self) -> BlockInfo {
        BlockInfo { block_size: self.bs, blocks: self.blocks, read_only: !self.writable, max_blocks_per_request: 256, supports_discard: false, has_volatile_cache: true }
    }
    fn read_blocks(&self, lba: u64, buf: &mut [u8], _p: IoPriority) -> Result<(), DevError> {
        self.file.read_exact_at(buf, self.base + lba * u64::from(self.bs)).map_err(|_| DevError::Io)
    }
    fn write_blocks(&self, lba: u64, buf: &[u8], _fua: bool, _p: IoPriority) -> Result<(), DevError> {
        if !self.writable {
            return Err(DevError::Refused);
        }
        self.file.write_all_at(buf, self.base + lba * u64::from(self.bs)).map_err(|_| DevError::Io)
    }
    fn flush(&self) -> Result<(), DevError> {
        if self.writable { self.file.sync_data().map_err(|_| DevError::Io) } else { Ok(()) }
    }
}

/// The host's wall clock in ns (the kernel's vfs clock is CLOCK_REALTIME too). A clock before 1970 reads as 0,
/// as the kernel's does before its RTC is read.
fn wall_ns() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

fn now() -> Time {
    Time::from_ns(wall_ns())
}

/// Where a pool lies: a whole image file (`Place::image`) or a partition of one (an NVMe image's window: `len`
/// bytes from `base`; nothing outside it is read or written).
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub base: u64,
    pub len: Option<u64>,
    pub bs: u32,
}

impl Place {
    pub const fn image() -> Place {
        Place { base: 0, len: None, bs: BS }
    }
}

/// The pool's device: the partition, or the whole file.
fn open(img: &Path, at: Place, writable: bool) -> Result<Arc<dyn BlockDevice>, String> {
    let file = std::fs::OpenOptions::new().read(true).write(writable).open(img).map_err(|e| format!("{}: {e}", img.display()))?;
    let len = file.metadata().map_err(|e| format!("{}: {e}", img.display()))?.len();
    let bytes = match at.len {
        None => len,
        Some(n) => at.base.checked_add(n).filter(|end| *end <= len).map(|_| n).ok_or_else(|| format!("{}: {len} bytes, no {n} at {}", img.display(), at.base))?,
    };
    if bytes == 0 || bytes % u64::from(at.bs) != 0 {
        return Err(format!("{}: {bytes} bytes are no whole number of {}-byte blocks", img.display(), at.bs));
    }
    Ok(Arc::new(HostFile { file, base: at.base, bs: at.bs, blocks: bytes / u64::from(at.bs), writable }))
}

/// The volume "data" of the pool in `img` at `at`.
fn volume(img: &Path, at: Place, writable: bool) -> Result<Arc<BlockDev>, String> {
    let pool = Pool::open(open(img, at, writable)?, Config::default()).map_err(|e| format!("no bitsvol pool in {}: {e:?}", img.display()))?;
    let id = pool.list().map_err(|e| format!("the pool's volumes: {e:?}"))?.into_iter().find(|v| v.label == data::VOLUME && !v.snapshot).ok_or("the pool holds no volume \"data\"")?.id;
    let vd = PoolHandle::new(pool, data::VOLUME).open_volume(id).map_err(|e| format!("volume data: {e:?}"))?;
    Ok(Arc::new(BlockDev::new(Arc::new(vd))))
}

/// Makes `img` (`mb` MiB, replaced when there) with the pool, ext4 and `grant` in the grants file.
pub fn make(img: &Path, mb: u64, grant: &Grant) -> Result<(), String> {
    let f = std::fs::File::create(img).map_err(|e| format!("{}: {e}", img.display()))?;
    // Sparse: the pool reads only what it wrote, as on the stick (fs-ext4 data.rs `create`).
    f.set_len(mb << 20).map_err(|e| format!("{}: {e}", img.display()))?;
    drop(f);
    // The volume's creation time and the files' times as a first boot writes them (otherwise vfs counts from 0).
    vfs::inode::set_clock(wall_ns);
    data::format_pool(open(img, Place::image(), true)?, b"bitsdata").map_err(|e| format!("making the pool in {}: errno {e}", img.display()))?;
    add_grant(img, Place::image(), grant)
}

/// Keeps `grant` (it replaces what the grants file held) in the existing pool in `img` at `at`.
pub fn add_grant(img: &Path, at: Place, grant: &Grant) -> Result<(), String> {
    vfs::inode::set_clock(wall_ns);
    let ns = vfs::MountNs::new_empty();
    ns.mkdir_p(data::AT).map_err(|e| format!("{}: errno {e}", data::AT))?;
    let (v, _m) = mount::mount_dev(volume(img, at, true)?, None, &ns, data::AT, Options { writable: true, now }).map_err(|e| format!("ext4 in {}: errno {e}", img.display()))?;
    let dir = format!("{}/{DIR}", data::AT);
    match Ctx::kernel(&ns).mkdir(None, dir.as_bytes(), 0o700) {
        Ok(_) => {}
        // bitsinstall's own folder from an earlier boot: kept (its checks hold it to root's 0700).
        Err(e) if e == fs_ext4::errno::EEXIST => {}
        Err(e) => return Err(format!("{dir}: errno {e}")),
    }
    let file = format!("{dir}/{FILE}");
    ns.create_file_bytes(file.as_bytes(), 0o600, to_text(std::slice::from_ref(grant)).as_bytes()).map_err(|e| format!("{file}: errno {e}"))?;
    let pass = vfs::writeback::sync_all();
    if pass.failed != 0 {
        return Err(format!("writing {} back: {} failed", img.display(), pass.failed));
    }
    v.sync_fs().map_err(|e| format!("syncing ext4 in {}: errno {e}", img.display()))
}

/// What `make` kept, read back read-only through the pool and ext4: the grants as mcp-wire reads them, and the
/// directory's and the file's (owner, mode).
pub struct Kept {
    pub grants: Vec<Grant>,
    pub bad_lines: usize,
    pub dir: (u32, u16),
    pub file: (u32, u16),
}

pub fn read_back(img: &Path, at: Place) -> Result<Kept, String> {
    let v = Volume::mount(volume(img, at, false)?, Options { writable: false, now }).map_err(|e| format!("ext4 in {}: errno {e}", img.display()))?;
    let find = |dir: u32, name: &str, kind: u8| -> Result<u32, String> {
        let l = v.list(dir).map_err(|e| format!("{name}: errno {e}"))?;
        l.into_iter().find(|(n, _, ft)| n == name.as_bytes() && *ft == kind).map(|(_, ino, _)| ino).ok_or_else(|| format!("/data: no {name}"))
    };
    let d = find(ROOT, DIR, FT_DIR)?;
    let f = find(d, FILE, FT_REG)?;
    let (ds, fs) = (v.stat(d).map_err(|e| format!("{DIR}: errno {e}"))?, v.stat(f).map_err(|e| format!("{FILE}: errno {e}"))?);
    let mut buf = vec![0u8; usize::try_from(fs.size()).map_err(|_| "the grants file is too big")?];
    let n = v.read(f, 0, &mut buf).map_err(|e| format!("{FILE}: errno {e}"))?;
    let text = String::from_utf8(buf[..n].to_vec()).map_err(|_| "the grants file is no text")?;
    let (grants, bad_lines) = from_text(&text);
    Ok(Kept { grants, bad_lines, dir: (ds.uid(), ds.mode()), file: (fs.uid(), fs.mode()) })
}

#[cfg(test)]
mod tests;
