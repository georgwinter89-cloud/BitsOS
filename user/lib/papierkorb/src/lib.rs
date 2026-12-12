//! The kernel's Papierkorb as a program uses it (PLAN K6, plan/spec/assistent-eins/eins-c.md §2,
//! crates/vfs/src/trash): a removal by a process of a tree moves into `<fs>/.papierkorb/<id>/` with `files/` and
//! `record.json`, on the file systems that keep their files. A program outside any tree has the name removed by a
//! child that enters a fresh tree of its own ([`remove`]) and then finds the entry that child made ([`entry_of`]).
//! The kernel makes the trash folder with the remover's rights even where the person may not write the file
//! system's top (root's /data, the boot stick's FAT top: there `BITSOS2/home/.papierkorb`).

#![forbid(unsafe_code)]

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The trash folder at the top of each file system that keeps one.
pub const FOLDER: &str = ".papierkorb";
/// The kernel's control node of the trash: where it is, the kernel diverts removals of a tree.
pub const NODE: &str = "/dev/bitsos/papierkorb";
/// The trash of a file system whose top takes no writes (the boot stick): crates/fs-fat `trash_home`.
pub const STICK_HOME: &str = "BITSOS2/home";
/// The remover: it enters a fresh tree (a process started inside one stays in it), labels it with the chat when
/// it has one and with its origin when it has one (the record then names that instead of `rm`), then `rm -rf`.
/// 97: the tree could not be entered, 96: the origin could not be set; nothing was removed then.
const REMOVER: &str = "t=/proc/self/bitsos_tree; case $(cat $t) in tree=*) ;; *) echo enter > $t || exit 97;; esac; \
                       if [ -n \"$2\" ]; then echo \"chat $2\" > $t 2>/dev/null; fi; \
                       if [ -n \"$3\" ]; then echo \"origin $3\" > $t || exit 96; fi; exec rm -rf -- \"$1\"";
const NO_TREE: i32 = 97;
const NO_ORIGIN: i32 = 96;

/// Why the remover removed nothing (or not all).
#[derive(Debug)]
pub enum Refused {
    /// The child could not enter a tree, or the kernel took no origin for it: nothing was removed.
    Tree,
    /// The child could not be started or waited for.
    Spawn(std::io::Error),
    /// rm failed: its own words, or its exit status where it said nothing.
    Rm(String),
}

/// Whether the kernel's node is there (a kernel with the Papierkorb).
pub fn kernel_keeps() -> bool {
    Path::new(NODE).exists()
}

/// Removes `real` (a file, a link or a whole folder; its folder resolved, its own name kept) by a child in a
/// tree; the child's pid, which its entry's record names with the command `rm`.
pub fn remove(real: &Path, chat: Option<&str>) -> Result<u32, Refused> {
    remover(real, chat, None)
}

/// The same for a program whose removals the Papierkorb names by `origin` instead of `rm` (Georg 27.11.: the
/// file view's are "Dateiansicht"); the label follows the chat label's rules (letters, digits, `.`, `_`, `-`).
pub fn remove_as(real: &Path, origin: &str) -> Result<u32, Refused> {
    remover(real, None, Some(origin))
}

fn remover(real: &Path, chat: Option<&str>, origin: Option<&str>) -> Result<u32, Refused> {
    let child = Command::new("/bin/sh")
        .args(["-c", REMOVER, "papierkorb"])
        .arg(real)
        .arg(chat.unwrap_or(""))
        .arg(origin.unwrap_or(""))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Refused::Spawn)?;
    let pid = child.id();
    let out = child.wait_with_output().map_err(Refused::Spawn)?;
    match out.status.code() {
        Some(0) => Ok(pid),
        Some(NO_TREE | NO_ORIGIN) => Err(Refused::Tree),
        _ => {
            let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(Refused::Rm(if said.is_empty() { format!("rm endete mit {}", out.status) } else { said }))
        }
    }
}

/// Whether the kernel keeps an entry when a remover in a fresh tree removes this (crates/vfs/src/trash/mod.rs,
/// "Not diverted"): a folder always, a file or link with one name; a further name of a file with more names is
/// only removed, its data stays under the others. Nothing is the fresh tree's own: it made nothing.
pub fn kept(m: &std::fs::Metadata) -> bool {
    m.is_dir() || m.nlink() == 1
}

/// One entry of the trash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub dir: PathBuf,
    /// The record's time (seconds); None where it names none.
    pub time: Option<i64>,
}

/// What [`entry_of`] found, and what it could not read on the way.
#[derive(Debug, Default)]
pub struct Found {
    pub entry: Option<Entry>,
    pub unreadable: Vec<(PathBuf, String)>,
}

/// The newest entry the remover `pid` made for `real` on the file system mounted at `mount`: its record names the
/// pid and a path at or above `real` (one entry holds a whole `rm -r`, its record the common top).
pub fn entry_of(mount: &Path, pid: u32, real: &Path) -> Found {
    let mut f = Found::default();
    for bin in [mount.join(FOLDER), mount.join(STICK_HOME).join(FOLDER)] {
        let rd = match std::fs::read_dir(&bin) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                f.unreadable.push((bin, e.to_string()));
                continue;
            }
        };
        for item in rd {
            let item = match item {
                Ok(i) => i,
                Err(e) => {
                    f.unreadable.push((bin.clone(), e.to_string()));
                    continue;
                }
            };
            let record = item.path().join("record.json");
            let text = match std::fs::read_to_string(&record) {
                Ok(t) => t,
                // An entry being made or restored right now, or another person's (the kernel gives an entry its
                // remover's rights): not this remover's.
                Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied) => continue,
                Err(e) => {
                    f.unreadable.push((record, e.to_string()));
                    continue;
                }
            };
            let v: serde_json::Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => {
                    f.unreadable.push((record, e.to_string()));
                    continue;
                }
            };
            let top = v["path"].as_str().map(Path::new);
            if v["pid"].as_u64() != Some(u64::from(pid)) || !top.is_some_and(|t| real.starts_with(t)) {
                continue;
            }
            let e = Entry { id: item.file_name().to_string_lossy().into_owned(), dir: item.path(), time: v["time"].as_i64() };
            if f.entry.as_ref().is_none_or(|o| (o.time, &o.id) < (e.time, &e.id)) {
                f.entry = Some(e);
            }
        }
    }
    f
}

#[cfg(test)]
mod tests;
