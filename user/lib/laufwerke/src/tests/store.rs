use super::{dir, fat, layout_in, uuid};
use crate::store::lock_path;
use crate::{DriveId, Letter, Letters, LineWhy, StoreError, Volume, load, remember, save};
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::time::Duration;

fn stick(at: &str, serial: u32) -> Volume {
    Volume { mount: at.into(), fstype: "vfat".into(), source: "/dev/msd1p1".into(), id: Some(fat(serial)), label: None }
}

#[test]
fn a_missing_file_is_no_letters_and_a_save_round_trips_its_bytes() {
    let d = dir("store-round");
    let f = d.join("sub/letters");
    assert_eq!(load(&f).unwrap(), Letters::default());
    let mut l = Letters::default();
    l.assign(&fat(7)).unwrap();
    save(&f, &l).unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "laufwerke 1\nE fat 0000-0007\n");
    assert_eq!(load(&f).unwrap(), l);
    let mut names: Vec<_> = fs::read_dir(d.join("sub")).unwrap().map(|e| e.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["letters", "letters.lock"], "no temp file stays; the lock file stays for the next writer");
}

#[test]
fn a_failed_rename_leaves_the_old_state_and_no_temp() {
    let d = dir("store-rename");
    let f = d.join("letters");
    // A folder where the file goes makes the rename fail (EISDIR), also as root.
    fs::create_dir(&f).unwrap();
    fs::write(f.join("keep"), "x").unwrap();
    let e = save(&f, &Letters::default()).unwrap_err();
    assert!(matches!(&e, StoreError::Write { path, also: None, .. } if *path == f), "{e:?}");
    assert_eq!(fs::read_to_string(f.join("keep")).unwrap(), "x");
    assert!(!d.join("letters.new").exists(), "the temp file is removed");
}

#[test]
fn a_temp_file_left_by_a_crash_is_replaced() {
    let d = dir("store-stale");
    let f = d.join("letters");
    fs::write(d.join("letters.new"), "half").unwrap();
    save(&f, &Letters::default()).unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "laufwerke 1\n");
    assert!(!d.join("letters.new").exists());
}

#[test]
fn an_unreadable_file_stops_and_nothing_is_written() {
    let d = dir("store-bad");
    let layout = layout_in(&d);
    let f = &layout.letters_file;
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    let cases: [(&[u8], &str); 5] = [
        (b"laufwerke 1\nE fat 0000-00\xff1\n", "not text"),
        (b"laufwerke 1\nE fat\n", "bad line"),
        (b"laufwerke 1\nE fat 0000-0001\nE fat 0000-0002\n", "same letter"),
        (b"laufwerke 1\nE fat 0000-0001\nF fat 0000-0001\n", "same id"),
        (b"laufwerke 1\nD fat 0000-0001\n", "D with an id"),
    ];
    for (bytes, what) in cases {
        fs::write(f, bytes).unwrap();
        let e = remember(&layout, &[stick("/media/neu", 9)]).unwrap_err();
        assert_eq!(fs::read(f).unwrap(), bytes, "{what}: the file is unchanged");
        let text = e.to_string();
        assert!(text.contains(&f.display().to_string()), "{what}: {text}");
        match (what, &e) {
            ("not text", StoreError::NotText { .. }) => {}
            ("bad line", StoreError::Damaged { line: 2, why: LineWhy::Fields, .. }) => {}
            ("same letter", StoreError::Damaged { line: 3, why: LineWhy::SameLetter(_), .. }) => {}
            ("same id", StoreError::Damaged { line: 3, why: LineWhy::SameId(_), .. }) => {}
            ("D with an id", StoreError::Damaged { line: 2, why: LineWhy::NotForVolumes(Letter::D), .. }) => {}
            _ => panic!("{what}: {e:?}"),
        }
    }
    // A folder in the file's place (EISDIR; holds as root, where chmod 000 would not).
    fs::remove_file(f).unwrap();
    fs::create_dir(f).unwrap();
    let e = remember(&layout, &[stick("/media/neu", 9)]).unwrap_err();
    assert!(matches!(&e, StoreError::Read { path, .. } if path == f), "{e:?}");
    assert!(f.is_dir() && fs::read_dir(f).unwrap().next().is_none(), "nothing written into it");
    assert!(!f.with_file_name("letters.new").exists());
}

#[test]
fn remember_gives_and_keeps_letters_and_writes_only_on_a_new_one() {
    let d = dir("store-remember");
    let layout = layout_in(&d);
    let b = remember(&layout, &[stick("/media/a", 1), stick("/media/b", 2)]).unwrap();
    assert_eq!(b.map.root(Letter::new('F').unwrap()).unwrap(), std::path::Path::new("/media/b"));
    let text = fs::read_to_string(&layout.letters_file).unwrap();
    assert_eq!(text, "laufwerke 1\nE fat 0000-0001\nF fat 0000-0002\n");
    // A write renames a new file over the old one: the same inode proves none happened.
    let ino = || fs::metadata(&layout.letters_file).unwrap().ino();
    let before = ino();
    // Stick a is away, b comes back alone.
    let again = remember(&layout, &[stick("/media/b", 2)]).unwrap();
    assert_eq!(again.map.root(Letter::new('F').unwrap()).unwrap(), std::path::Path::new("/media/b"));
    assert_eq!(ino(), before, "nothing new, nothing written");
    let c = remember(&layout, &[stick("/media/c", 3)]).unwrap();
    assert_eq!(c.map.root(Letter::new('G').unwrap()).unwrap(), std::path::Path::new("/media/c"), "E: stays a's");
    assert_ne!(fs::read_to_string(&layout.letters_file).unwrap(), text);
}

#[test]
fn no_free_letter_stops_before_a_write() {
    let d = dir("store-full");
    let layout = layout_in(&d);
    let all: Vec<Volume> = (0..21).map(|i| stick(&format!("/media/s{i}"), i)).collect();
    remember(&layout, &all).unwrap();
    let before = fs::read(&layout.letters_file).unwrap();
    let e = remember(&layout, &[stick("/media/neu", 99)]).unwrap_err();
    assert!(matches!(e, StoreError::Full { .. }), "{e:?}");
    assert_eq!(fs::read(&layout.letters_file).unwrap(), before);
}

#[test]
fn a_temp_name_that_cannot_be_cleared_stops_the_save() {
    let d = dir("store-stuck");
    let f = d.join("letters");
    fs::write(&f, "laufwerke 1\n").unwrap();
    // A folder under the temp name: its removal fails (EISDIR, also as root), the old file stays.
    fs::create_dir(d.join("letters.new")).unwrap();
    let mut l = Letters::default();
    l.assign(&fat(1)).unwrap();
    let e = save(&f, &l).unwrap_err();
    assert!(matches!(&e, StoreError::Write { path, also: None, .. } if *path == d.join("letters.new")), "{e:?}");
    assert_eq!(fs::read_to_string(&f).unwrap(), "laufwerke 1\n");
    assert!(d.join("letters.new").is_dir());
}

#[test]
fn a_file_larger_than_any_letters_file_is_not_read_on() {
    let d = dir("store-large");
    let f = d.join("letters");
    // The largest real file: all 21 letters E..Y with the longest id kind.
    let mut full = Letters::default();
    for i in 0..21 {
        full.assign(&DriveId::PartUuid(uuid(i))).unwrap();
    }
    save(&f, &full).unwrap();
    assert_eq!(load(&f).unwrap(), full);
    let mut big = fs::read(&f).unwrap();
    big.push(b'\n');
    fs::write(&f, &big).unwrap();
    let e = load(&f).unwrap_err();
    assert!(matches!(&e, StoreError::TooLarge { path } if *path == f), "{e:?}");
    assert!(e.to_string().contains(&f.display().to_string()));
}

#[test]
fn remember_waits_for_another_writer() {
    let d = dir("store-lock");
    let layout = layout_in(&d);
    let f = layout.letters_file.clone();
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    let held = File::create(lock_path(&f).unwrap()).unwrap();
    held.lock().unwrap();
    let other = layout.clone();
    let waiting = std::thread::spawn(move || remember(&other, &[stick("/media/b", 2)]).unwrap());
    // The pause only gives a remember without the lock time to finish wrongly first; with the lock it waits
    // however long this takes.
    std::thread::sleep(Duration::from_millis(200));
    let mut first = Letters::default();
    first.assign(&fat(1)).unwrap();
    fs::write(&f, first.render()).unwrap();
    drop(held);
    let b = waiting.join().unwrap();
    assert_eq!(b.map.root(Letter::new('F').unwrap()), Some(std::path::Path::new("/media/b")), "E: is the other writer's");
    assert_eq!(fs::read_to_string(&f).unwrap(), "laufwerke 1\nE fat 0000-0001\nF fat 0000-0002\n");
}

#[test]
fn a_link_in_place_of_the_letters_folder_is_refused_not_written_through() {
    let d = dir("store-link");
    let layout = layout_in(&d);
    let elsewhere = d.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::create_dir_all(d.join("appdata")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, d.join("appdata/laufwerke")).unwrap();
    let e = remember(&layout, &[stick("/media/a", 1)]).unwrap_err();
    assert!(matches!(&e, StoreError::FolderIsLink { path } if *path == d.join("appdata/laufwerke")), "{e:?}");
    let e = save(&layout.letters_file, &Letters::default()).unwrap_err();
    assert!(matches!(&e, StoreError::FolderIsLink { .. }), "{e:?}");
    assert!(fs::read_dir(&elsewhere).unwrap().next().is_none(), "neither the lock nor the letters written where the link points");
}
