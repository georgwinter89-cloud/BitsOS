//! Wave 61: the BitsOS look's own reads of the disk against a real folder, as this test's own user (build rule
//! 11): the rights from the real modes, the subfolders' counts after the listing (counted again only where a
//! folder changed, and no further once its pane moved on), the person's right to change a folder, and a PNG's
//! size only from a plain file.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::*;
use crate::files_bits_model_look::rights;

fn folder(name: &str) -> PathBuf {
    let target = option_env!("CARGO_TARGET_DIR")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"), PathBuf::from);
    let dir = target.join("files-tests").join(format!("{name}-{}", std::process::id()));
    if dir.exists() {
        free(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Every folder below `dir` the person's to change again, so it can go.
fn free(dir: &Path) {
    for e in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
        if e.file_type().unwrap().is_dir() {
            std::fs::set_permissions(e.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
            free(&e.path());
        }
    }
}

fn mode(p: &Path, m: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
}

fn not_root() {
    assert_ne!(
        crate::drop_root::euid(),
        0,
        "this test proves the person's rights only when it runs as the person, not as root (build rule 11)"
    );
}

fn listed(dir: &Path) -> Vec<bitsfiles::Entry> {
    let order = bitsfiles::Order { by: bitsfiles::By::Name, descending: false };
    bitsfiles::list(dir, &bitsfiles::Room::BitsOs, true, order).expect("listed").entries
}

/// The rights column's text comes from each entry's real mode; the subfolders are left to be counted after the
/// listing, then counted with and without their dot files; a relist takes the counts of the folders that did not
/// change and leaves only the changed one to be counted again.
#[test]
fn the_facts_of_a_real_folder() {
    not_root();
    let dir = folder("bits-facts");
    for n in ["privat", "offen"] {
        std::fs::create_dir(dir.join(n)).unwrap();
    }
    std::fs::write(dir.join("privat").join("brief.txt"), b"x").unwrap();
    std::fs::write(dir.join("privat").join(".geheim"), b"x").unwrap();
    std::fs::write(dir.join("notiz.txt"), b"x").unwrap();
    mode(&dir.join("privat"), 0o700);
    mode(&dir.join("offen"), 0o555);
    mode(&dir.join("notiz.txt"), 0o644);
    let entries = listed(&dir);
    let (first, todo) = facts(&dir, &entries, &HashMap::new());
    let text = |n: &str| first.modes.get(std::ffi::OsStr::new(n)).map(|m| rights(*m));
    assert_eq!(
        (text("privat"), text("offen"), text("notiz.txt")),
        (Some("rwx------".into()), Some("r-xr-xr-x".into()), Some("rw-r--r--".into()))
    );
    assert!(first.inside.is_empty(), "no subfolder is counted with the listing");
    let mut names: Vec<_> = todo.iter().map(|(n, _, _)| n.clone()).collect();
    names.sort();
    assert_eq!(names, ["offen", "privat"]);
    let counts: HashMap<_, _> = count(todo, || true).into_iter().collect();
    let privat = counts[std::ffi::OsStr::new("privat")];
    assert_eq!((privat.of(false), privat.of(true)), (1, 2), "the dot file only when hidden files show");
    assert_eq!(counts[std::ffi::OsStr::new("offen")].of(true), 0);
    let (again, todo) = facts(&dir, &entries, &counts);
    assert!(todo.is_empty() && again.inside == counts, "nothing changed: nothing is counted again");
    std::fs::write(dir.join("privat").join("neu.txt"), b"x").unwrap();
    // The change time set apart from the count's: the file system's clock may not have moved yet.
    let later = counts[std::ffi::OsStr::new("privat")].at + Duration::from_secs(5);
    std::fs::File::open(dir.join("privat")).unwrap().set_modified(later).unwrap();
    let (_, todo) = facts(&dir, &entries, &counts);
    assert_eq!(todo.iter().map(|(n, _, at)| (n.to_str().unwrap(), *at)).collect::<Vec<_>>(), [("privat", later)]);
    free(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A count whose pane moved on stops before its next folder.
#[test]
fn a_count_stops_when_its_pane_moved_on() {
    let todo = vec![("a".into(), PathBuf::from("/"), SystemTime::UNIX_EPOCH)];
    assert!(count(todo, || false).is_empty());
}

/// The tree's marks: access(2)'s answer for the person, a read-only mount (EROFS) told apart from "not theirs".
#[test]
fn the_right_to_change_a_folder() {
    not_root();
    assert_eq!(write_from(Ok(())), Write::Yes);
    assert_eq!(write_from(Err(usys::Errno(30))), Write::ReadOnly, "EROFS: nur lesen");
    assert_eq!(write_from(Err(usys::Errno(13))), Write::No, "EACCES: not the person's");
    let dir = folder("bits-write");
    std::fs::create_dir(dir.join("zu")).unwrap();
    mode(&dir.join("zu"), 0o555);
    assert_eq!((write_of(&dir), write_of(&dir.join("zu"))), (Write::Yes, Write::No));
    free(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A PNG's size from a plain file's header; a FIFO named *.png is not read, not even one whose writer has already
/// put a whole PNG header in it.
#[test]
fn a_pngs_size_only_from_a_plain_file() {
    let dir = folder("bits-png");
    let mut head = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0, 0, 0, 13];
    head.extend_from_slice(b"IHDR");
    head.extend_from_slice(&640u32.to_be_bytes());
    head.extend_from_slice(&480u32.to_be_bytes());
    std::fs::write(dir.join("bild.png"), &head).unwrap();
    assert_eq!(png_size(&dir.join("bild.png")), Some((640, 480)));
    let fifo = dir.join("rohr.png");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo runs");
    assert!(made.success(), "mkfifo made the FIFO");
    assert_eq!(png_size(&fifo), None);
    // O_NONBLOCK alone opens this one at once and reads the header: only the plain-file checks keep it out. Linux
    // opens a FIFO read-write without waiting (fifo(7)), so the test holds the writer itself.
    let full = dir.join("voll.png");
    let made = std::process::Command::new("mkfifo").arg(&full).status().expect("mkfifo runs");
    assert!(made.success(), "mkfifo made the second FIFO");
    let mut writer =
        std::fs::OpenOptions::new().read(true).write(true).open(&full).expect("the FIFO opens read-write");
    std::io::Write::write_all(&mut writer, &head).expect("the header fits in the FIFO's buffer");
    assert_eq!(png_size(&full), None, "a FIFO holding a PNG header is not read");
    drop(writer);
    std::fs::remove_dir_all(&dir).unwrap();
}
