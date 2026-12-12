//! The Windows answers the installer reads, parsed from their raw bytes so that the host's tests check them: the
//! storage descriptor (bus type, removable, names), the drive geometry, a volume's disk extents, the multi-strings
//! of mount points and page files, and from all that the `Disk` the list shows. Layouts are those of the 64-bit
//! Windows SDK (winioctl.h).

use super::{Disk, disk_id};
use std::io;
use std::path::PathBuf;

/// `STORAGE_BUS_TYPE::BusTypeUsb`.
pub const BUS_USB: i32 = 7;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Descriptor {
    pub bus: i32,
    pub removable: bool,
    pub vendor: String,
    pub product: String,
    pub serial: String,
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..)?.first_chunk().map(|c| u32::from_le_bytes(*c))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..)?.first_chunk().map(|c| u64::from_le_bytes(*c))
}

/// A NUL-terminated ASCII string at `off` inside the descriptor; 0 (and anything outside it) means none.
fn c_str(b: &[u8], off: u32) -> String {
    let off = off as usize;
    if off == 0 || off >= b.len() {
        return String::new();
    }
    let s = &b[off..];
    let s = &s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())];
    String::from_utf8_lossy(s).chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string()
}

/// `STORAGE_DEVICE_DESCRIPTOR` as IOCTL_STORAGE_QUERY_PROPERTY returned it; its own Size field bounds it.
pub fn descriptor(raw: &[u8]) -> Option<Descriptor> {
    let size = (u32_at(raw, 4)? as usize).min(raw.len());
    let b = &raw[..size];
    if b.len() < 36 {
        return None;
    }
    Some(Descriptor {
        removable: b[10] != 0,
        vendor: c_str(b, u32_at(b, 12)?),
        product: c_str(b, u32_at(b, 16)?),
        serial: c_str(b, u32_at(b, 24)?),
        bus: u32_at(b, 28)? as i32,
    })
}

/// `DISK_GEOMETRY_EX`: (bytes per sector, disk size in bytes).
pub fn geometry(b: &[u8]) -> Option<(u64, u64)> {
    let sector = u32_at(b, 20)? as u64;
    let size = u64_at(b, 24)?;
    (sector > 0).then_some((sector, size))
}

/// `VOLUME_DISK_EXTENTS`: the disk numbers a volume lies on.
pub fn extents(b: &[u8]) -> Option<Vec<u32>> {
    let n = u32_at(b, 0)? as usize;
    (0..n).map(|i| u32_at(b, 8 + i * 24)).collect()
}

/// A list of NUL-terminated UTF-16 strings ending in an empty one (mount points, REG_MULTI_SZ).
pub fn multi_sz(w: &[u16]) -> Vec<String> {
    w.split(|c| *c == 0).take_while(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

/// The drive of one `ExistingPageFiles` entry (`\??\C:\pagefile.sys` -> `C:\`).
pub fn page_file_drive(s: &str) -> Option<String> {
    let s = s.strip_prefix("\\??\\").unwrap_or(s);
    let b = s.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| format!("{}:\\", b[0].to_ascii_uppercase() as char))
}

/// The drives of the page files in an `ExistingPageFiles` value. No value is no page file; a value that cannot be
/// read, or an entry that names no drive, is an error: the page file could be on any disk.
pub fn page_file_drives(value: io::Result<Vec<u16>>) -> Result<Vec<String>, String> {
    let Some(w) = crate::ui::absent(value).map_err(|e| format!("cannot read where the page files are ({e}); no disk is offered"))? else { return Ok(Vec::new()) };
    multi_sz(&w).iter().map(|p| page_file_drive(p).ok_or_else(|| format!("cannot tell the drive of the page file {p}; no disk is offered"))).collect()
}

/// ERROR_INVALID_FUNCTION, ERROR_NOT_READY and ERROR_NO_MEDIA_IN_DRIVE (winerror.h; `windows-sys` is not built for
/// the host's tests): the disk-extents query on a volume that is no disk volume (an optical drive) or has no medium.
const ERROR_INVALID_FUNCTION: i32 = 1;
const ERROR_NOT_READY: i32 = 21;
const ERROR_NO_MEDIA_IN_DRIVE: i32 = 1112;

/// `DEVICE_TYPE`s of `STORAGE_DEVICE_NUMBER` (winioctl.h).
const FILE_DEVICE_CD_ROM: u32 = 0x02;
const FILE_DEVICE_DISK: u32 = 0x07;
const FILE_DEVICE_DVD: u32 = 0x33;

/// `STORAGE_DEVICE_NUMBER`: (device type, device number).
pub fn device_number(b: &[u8]) -> Option<(u32, u32)> {
    Some((u32_at(b, 0)?, u32_at(b, 4)?))
}

/// The disks volume `name` lies on, from its disk-extents query (`answer`); `None` for a volume that is gone since
/// the list. A volume without extents (no medium, no disk volume) is placed by its storage device (`device`, the
/// raw STORAGE_DEVICE_NUMBER): a disk's volume is that disk's, an optical drive's lies on no disk. Anything else
/// that cannot be read, or an answer cut short, is an error: the volume could lie on the stick and stay unlocked
/// while the stick is written.
pub fn volume_disks(name: &str, answer: io::Result<Vec<u8>>, device: impl FnOnce() -> io::Result<Vec<u8>>) -> Result<Option<Vec<u32>>, String> {
    let cut = |what: &str, n: usize| format!("the {what} of {name} came back cut short ({n} bytes); no disk is offered");
    let why = match answer {
        Ok(b) => return extents(&b).map(Some).ok_or_else(|| cut("disks", b.len())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) if matches!(e.raw_os_error(), Some(ERROR_INVALID_FUNCTION | ERROR_NOT_READY | ERROR_NO_MEDIA_IN_DRIVE)) => e,
        Err(e) => return Err(format!("cannot read which disks {name} lies on ({e}); no disk is offered")),
    };
    let Some(b) = crate::ui::absent(device()).map_err(|e| format!("cannot read which disks {name} lies on ({why}), nor its device ({e}); no disk is offered"))? else { return Ok(None) };
    match device_number(&b) {
        Some((FILE_DEVICE_DISK, n)) => Ok(Some(vec![n])),
        Some((FILE_DEVICE_CD_ROM | FILE_DEVICE_DVD, _)) => Ok(None),
        Some((t, _)) => Err(format!("cannot read which disks {name} lies on ({why}); its device is of type {t:#x}, no disk or optical drive; no disk is offered")),
        None => Err(cut("device number", b.len())),
    }
}

/// One volume as the list sees it.
#[derive(Clone, Debug, Default)]
pub struct Volume {
    /// `\\?\Volume{...}\`.
    pub name: String,
    pub disks: Vec<u32>,
    /// Drive letters and folders it is mounted at.
    pub paths: Vec<String>,
    /// Why it belongs to the running Windows (its own volume, the boot partition, a page file).
    pub role: Option<String>,
}

/// The disk `n` from what Windows said about it; `geom` is `None` when the drive has no medium.
pub fn disk(n: u32, d: &Descriptor, geom: Option<(u64, u64)>, vols: &[Volume]) -> Disk {
    let size = geom.map_or(0, |g| g.1);
    let mine = vols.iter().filter(|v| v.disks.contains(&n));
    let mut mounted: Vec<String> = mine.clone().flat_map(|v| v.paths.iter().cloned()).collect();
    mounted.sort();
    mounted.dedup();
    let system = mine.clone().find_map(|v| v.role.clone());
    Disk {
        id: disk_id(&format!("disk{n}"), size, &d.vendor, &d.product, &d.serial),
        path: PathBuf::from(format!("\\\\.\\PhysicalDrive{n}")),
        vendor: d.vendor.clone(),
        model: d.product.clone(),
        serial: d.serial.clone(),
        size,
        removable: d.removable,
        usb: d.bus == BUS_USB,
        mounted,
        system,
    }
}

/// The volumes of disk `n`, for locking and dismounting.
pub fn volumes_of(n: u32, vols: &[Volume]) -> Vec<Volume> {
    vols.iter().filter(|v| v.disks.contains(&n)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A descriptor as a USB stick's driver fills it in.
    fn raw_descriptor(bus: i32, removable: bool, vendor: &str, product: &str, serial: Option<&str>) -> Vec<u8> {
        let mut b = vec![0u8; 40];
        b[0..4].copy_from_slice(&40u32.to_le_bytes()); // Version: the structure's size
        b[8] = 0; // DIRECT_ACCESS_DEVICE
        b[10] = removable as u8;
        let put = |s: &str, field: usize, b: &mut Vec<u8>| {
            let off = b.len() as u32;
            b.extend_from_slice(s.as_bytes());
            b.push(0);
            b[field..field + 4].copy_from_slice(&off.to_le_bytes());
        };
        put(vendor, 12, &mut b);
        put(product, 16, &mut b);
        put("1.00", 20, &mut b);
        if let Some(s) = serial {
            put(s, 24, &mut b);
        }
        b[28..32].copy_from_slice(&bus.to_le_bytes());
        let size = b.len() as u32;
        b[4..8].copy_from_slice(&size.to_le_bytes());
        b.extend_from_slice(&[0xee; 16]); // bytes past Size are not the descriptor's
        b
    }

    #[test]
    fn descriptors_give_bus_removable_and_names() {
        let d = descriptor(&raw_descriptor(BUS_USB, true, "SanDisk ", "Cruzer Blade    ", Some("4C530001230726111403"))).unwrap();
        assert_eq!(d, Descriptor { bus: BUS_USB, removable: true, vendor: "SanDisk".into(), product: "Cruzer Blade".into(), serial: "4C530001230726111403".into() });
        let nvme = descriptor(&raw_descriptor(17, false, "", "Samsung SSD 990 PRO 2TB", None)).unwrap();
        assert_eq!((nvme.bus, nvme.removable, nvme.serial.as_str(), nvme.vendor.as_str()), (17, false, "", ""));
        assert!(descriptor(&[0u8; 20]).is_none());
        // An offset that points outside the returned bytes is no string, not a crash.
        let mut b = raw_descriptor(BUS_USB, true, "V", "P", None);
        b[24..28].copy_from_slice(&5000u32.to_le_bytes());
        assert_eq!(descriptor(&b).unwrap().serial, "");
    }

    #[test]
    fn geometry_and_extents() {
        let mut g = vec![0u8; 40];
        g[20..24].copy_from_slice(&512u32.to_le_bytes());
        g[24..32].copy_from_slice(&31_004_295_168u64.to_le_bytes());
        assert_eq!(geometry(&g), Some((512, 31_004_295_168)));
        assert_eq!(geometry(&[0u8; 40]), None);
        let mut e = vec![0u8; 8 + 2 * 24];
        e[0..4].copy_from_slice(&2u32.to_le_bytes());
        e[8..12].copy_from_slice(&3u32.to_le_bytes());
        e[32..36].copy_from_slice(&5u32.to_le_bytes());
        assert_eq!(extents(&e), Some(vec![3, 5]));
        assert_eq!(extents(&e[..20]), None);
    }

    #[test]
    fn multi_strings_and_page_files() {
        let w: Vec<u16> = "E:\\\0D:\\Mnt\\stick\\\0\0garbage".encode_utf16().collect();
        assert_eq!(multi_sz(&w), ["E:\\", "D:\\Mnt\\stick\\"]);
        assert!(multi_sz(&[0, 0]).is_empty());
        assert_eq!(page_file_drive("\\??\\c:\\pagefile.sys").as_deref(), Some("C:\\"));
        assert_eq!(page_file_drive("D:\\pagefile.sys").as_deref(), Some("D:\\"));
        assert_eq!(page_file_drive("?:\\pagefile.sys"), None);
    }

    /// No ExistingPageFiles value is no page file; a value that cannot be read, or an entry that names no drive,
    /// offers no disk.
    #[test]
    fn page_files_that_cannot_be_read_offer_no_disk() {
        let value = |s: &str| Ok(s.encode_utf16().collect::<Vec<u16>>());
        assert_eq!(page_file_drives(value("\\??\\C:\\pagefile.sys\0\\??\\d:\\swapfile.sys\0\0")).unwrap(), ["C:\\", "D:\\"]);
        assert!(page_file_drives(Err(io::ErrorKind::NotFound.into())).unwrap().is_empty());
        assert!(page_file_drives(Ok(vec![0, 0])).unwrap().is_empty());
        let e = page_file_drives(Err(io::Error::from(io::ErrorKind::PermissionDenied))).unwrap_err();
        assert!(e.contains("page files") && e.ends_with("no disk is offered"), "{e}");
        let e = page_file_drives(value("\\??\\C:\\pagefile.sys\0\\Device\\HarddiskVolume3\\pagefile.sys\0\0")).unwrap_err();
        assert!(e.contains("HarddiskVolume3") && e.ends_with("no disk is offered"), "{e}");
    }

    /// STORAGE_DEVICE_NUMBER as Windows fills it in: type, number, partition.
    fn raw_number(kind: u32, n: u32) -> io::Result<Vec<u8>> {
        Ok([kind, n, 1].iter().flat_map(|v| v.to_le_bytes()).collect())
    }

    /// A volume gone since the list has no disks; one whose extents cannot be read is placed by its storage device
    /// (a card reader's slot without a card on that disk, an optical drive on none); any other error, or an answer
    /// cut short, offers no disk, so no volume of the stick is left unlocked.
    #[test]
    fn a_volume_whose_disks_cannot_be_read_offers_no_disk() {
        let never = || -> io::Result<Vec<u8>> { panic!("the device is asked only when the extents do not say") };
        let mut e = vec![0u8; 8 + 24];
        e[0..4].copy_from_slice(&1u32.to_le_bytes());
        e[8..12].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(volume_disks("V", Ok(e.clone()), never).unwrap(), Some(vec![2]));
        assert_eq!(volume_disks("V", Err(io::ErrorKind::NotFound.into()), never).unwrap(), None);
        for code in [ERROR_INVALID_FUNCTION, ERROR_NOT_READY, ERROR_NO_MEDIA_IN_DRIVE] {
            let no_extents = || Err(io::Error::from_raw_os_error(code));
            assert_eq!(volume_disks("V", no_extents(), || raw_number(FILE_DEVICE_DISK, 4)).unwrap(), Some(vec![4]), "{code}");
            assert_eq!(volume_disks("V", no_extents(), || raw_number(FILE_DEVICE_CD_ROM, 0)).unwrap(), None, "{code}");
            assert_eq!(volume_disks("V", no_extents(), || raw_number(FILE_DEVICE_DVD, 0)).unwrap(), None, "{code}");
            assert_eq!(volume_disks("V", no_extents(), || Err(io::ErrorKind::NotFound.into())).unwrap(), None, "{code}: gone");
            let r = volume_disks("\\\\?\\Volume{e}\\", no_extents(), || Err(io::Error::from_raw_os_error(5))).unwrap_err();
            assert!(r.contains("Volume{e}") && r.contains("nor its device") && r.ends_with("no disk is offered"), "{code}: {r}");
            let r = volume_disks("V", no_extents(), || raw_number(0x24, 0)).unwrap_err();
            assert!(r.contains("type 0x24") && r.ends_with("no disk is offered"), "{code}: {r}");
            assert!(volume_disks("V", no_extents(), || Ok(vec![7, 0, 0])).unwrap_err().contains("device number of V came back cut short"));
        }
        // ERROR_ACCESS_DENIED, ERROR_MORE_DATA (more extents than the buffer), anything else.
        for code in [5, 234, 1117] {
            let r = volume_disks("\\\\?\\Volume{e}\\", Err(io::Error::from_raw_os_error(code)), never).unwrap_err();
            assert!(r.contains("Volume{e}") && r.ends_with("no disk is offered"), "{code}: {r}");
        }
        assert!(volume_disks("V", Ok(e[..10].to_vec()), never).unwrap_err().contains("cut short"));
        assert!(volume_disks("V", Ok(vec![]), never).unwrap_err().contains("cut short"));
    }

    #[test]
    fn only_removable_usb_without_the_system_is_offered() {
        let stick = Descriptor { bus: BUS_USB, removable: true, vendor: "SanDisk".into(), product: "Cruzer Blade".into(), serial: "4C53".into() };
        let usb_ssd_fixed = Descriptor { bus: BUS_USB, removable: false, ..stick.clone() };
        let nvme = Descriptor { bus: 17, removable: false, ..Descriptor::default() };
        let sd_internal = Descriptor { bus: 12, removable: true, ..Descriptor::default() }; // BusTypeSd
        let vols = [
            Volume { name: "\\\\?\\Volume{c}\\".into(), disks: vec![0], paths: vec!["C:\\".into()], role: Some("it holds the running Windows (C:\\)".into()) },
            Volume { name: "\\\\?\\Volume{e}\\".into(), disks: vec![2], paths: vec!["E:\\".into()], role: None },
            Volume { name: "\\\\?\\Volume{f}\\".into(), disks: vec![2], paths: vec![], role: None },
            Volume { name: "\\\\?\\Volume{w}\\".into(), disks: vec![3], paths: vec!["W:\\".into()], role: Some("it holds the running Windows (W:\\)".into()) },
        ];
        let g = Some((512, 31_004_295_168));
        let d0 = disk(0, &nvme, Some((512, 2_000_398_934_016)), &vols);
        let d1 = disk(1, &sd_internal, g, &vols);
        let d2 = disk(2, &stick, g, &vols);
        let d3 = disk(3, &stick, g, &vols); // Windows To Go: a USB stick that runs Windows
        let d4 = disk(4, &stick, None, &vols); // a card reader slot without a card
        let d5 = disk(5, &usb_ssd_fixed, g, &vols);
        assert!(!d0.offered() && !d1.offered() && !d3.offered() && !d4.offered() && !d5.offered());
        assert!(d2.offered());
        assert_eq!(d2.id, disk_id("disk2", 31_004_295_168, "SanDisk", "Cruzer Blade", "4C53"));
        assert!(d5.why_not().unwrap().contains("fixed disk"));
        assert_eq!(d2.path, PathBuf::from("\\\\.\\PhysicalDrive2"));
        assert_eq!(d2.mounted, ["E:\\"]);
        assert!(d3.system.as_deref().unwrap().contains("running Windows"));
        assert_eq!(d4.size, 0);
        assert_eq!(volumes_of(2, &vols).len(), 2);
        assert!(d2.describe().starts_with(&format!("{}  31.0 GB  SanDisk Cruzer Blade, serial 4C53, mounted at E:\\", d2.id)));
    }
}
