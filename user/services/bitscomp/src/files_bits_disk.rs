//! Wave 61: the BitsOS look's own reads of the disk, each run on a thread of its own by the process
//! (files_bits_proc), never on the loop's: what a folder's listing does not say (each entry's mode, each
//! subfolder's count, the free space, the file system), the places and devices, a folder's subfolders with the
//! person's rights for the tree and the completion, a PNG's size from its header.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use bitsfiles::Mounts;

use crate::files_bits::{Count, Devices, Facts, Node, ORTE, ToCount, Write};

const EROFS: usys::Errno = usys::Errno(30);
const W_OK: usize = 2;

/// The person's right to change folder `p`, as access(2) answers for the process's own (real) user: W_OK, and
/// EROFS told apart (a read-only mount is "nur lesen" even for the system).
pub fn write_of(p: &Path) -> Write {
    match p.to_str().map(|s| usys::access(s, W_OK)) {
        Some(r) => write_from(r.map(drop)),
        // A name that is no text (access is asked with text): seen, not changed.
        None => Write::No,
    }
}

/// access(2)'s answer as the tree's mark: EROFS is the read-only mount, any other refusal not the person's.
pub fn write_from(r: Result<(), usys::Errno>) -> Write {
    match r {
        Ok(()) => Write::Yes,
        Err(EROFS) => Write::ReadOnly,
        Err(_) => Write::No,
    }
}

/// Folder `dir`'s subfolders (links to folders too, as Dolphin's tree has them) with the person's rights.
pub fn subfolders(dir: &Path) -> Result<Vec<Node>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for item in rd {
        let item = item.map_err(|e| e.to_string())?;
        let path = item.path();
        if std::fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
            out.push(Node { name: item.file_name(), write: write_of(&path), path });
        }
    }
    Ok(out)
}

/// Folder `dir`'s subfolders' names (links to folders too).
pub fn folder_names(dir: &Path) -> Result<Vec<OsString>, String> {
    subfolders(dir).map(|v| v.into_iter().map(|n| n.name).collect())
}

/// What this look shows of a folder beside its listing, read with it: each entry's mode, the free space, the file
/// system, and each subfolder's count that `old` (the last listing's) still holds by its change time. The other
/// subfolders come back to be counted after the listing is shown (`count`), as Dolphin's counter does; so a relist
/// (the watch's, while a copy writes into the folder) reads no subfolder that did not change. An entry that went
/// meanwhile gets no mode and no count: its column stays empty.
pub fn facts(dir: &Path, entries: &[bitsfiles::Entry], old: &HashMap<OsString, Count>) -> (Facts, Vec<ToCount>) {
    let mut modes = HashMap::new();
    let mut inside = HashMap::new();
    let mut todo = Vec::new();
    for e in entries {
        if let Ok(m) = std::fs::symlink_metadata(&e.path) {
            modes.insert(e.name.raw.clone(), m.mode());
        }
        if e.folder_like()
            && let Ok(at) = std::fs::metadata(&e.path).and_then(|m| m.modified())
        {
            match old.get(&e.name.raw) {
                Some(c) if c.at == at => {
                    inside.insert(e.name.raw.clone(), *c);
                }
                _ => todo.push((e.name.raw.clone(), e.path.clone(), at)),
            }
        }
    }
    let free = Some(bitsfiles::space(dir).map_err(|e| e.to_string()));
    let fs = Some(
        Mounts::read()
            .and_then(|m| m.fs_of(dir))
            .map(|f| (f.fstype.clone(), f.fold() != bitsfiles::Fold::None))
            .map_err(|e| e.to_string()),
    );
    (Facts { modes, inside, free, fs }, todo)
}

/// The subfolders' counts, one after the other while `wanted` (the pane did not move on); a folder the person
/// may not read gets none: its column stays empty, as Dolphin's does.
pub fn count(todo: Vec<ToCount>, wanted: impl Fn() -> bool) -> Vec<(OsString, Count)> {
    let mut out = Vec::new();
    for (name, path, at) in todo {
        if !wanted() {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&path) else { continue };
        let (mut shown, mut all) = (0, 0);
        for i in rd.filter_map(Result::ok) {
            all += 1;
            if !i.file_name().as_encoded_bytes().starts_with(b".") {
                shown += 1;
            }
        }
        out.push((name, Count { at, shown, all }));
    }
    out
}

/// The places' folders that exist, the data volume and the sticks of the drive map (C: lies inside the data:
/// only the tree marks it), each with its space.
pub fn devices(home: &Path) -> Devices {
    let orte = ORTE.into_iter().map(|n| (n, home.join(n))).filter(|(_, p)| p.is_dir()).collect();
    match bitsfiles::room_map(&laufwerke::Layout::bitsos()) {
        Ok(built) => {
            let c_root = built.map.root(laufwerke::Letter::C).map(Path::to_path_buf);
            let drives =
                bitsfiles::drives(&built.map).into_iter().filter(|d| d.letter != laufwerke::Letter::C).collect();
            Devices { orte, drives, c_root, error: None }
        }
        Err(e) => Devices { orte, drives: Vec::new(), c_root: None, error: Some(e.to_string()) },
    }
}

/// A PNG's width and height from its header (the signature, then IHDR's two big-endian words); None: not a PNG
/// or not readable, and the information panel leaves its "Abmessung" out, as for any file of another type.
pub fn png_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    // A FIFO or a device named *.png would make open wait (or wake the device): only a plain file is read, opened
    // without waiting, and looked at again on the handle (the name may lead elsewhere by then).
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut f =
        std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC).open(path).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut head = [0u8; 24];
    f.read_exact(&mut head).ok()?;
    header_size(&head)
}

pub fn header_size(head: &[u8; 24]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    if head[..8] != SIG || &head[12..16] != b"IHDR" {
        return None;
    }
    let word = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    Some((word(16), word(20)))
}

#[cfg(test)]
#[path = "files_bits_disk_tests.rs"]
mod tests;
