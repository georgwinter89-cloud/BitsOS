//! Host tests on real folders below the build's target folder, as the person (build rule 11). The host has no
//! kernel trash: the remover's refusal there is what a kernel without trees gives.

use super::*;

fn fresh(name: &str) -> PathBuf {
    let target = option_env!("CARGO_TARGET_DIR").map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target"), PathBuf::from);
    let d = target.join("papierkorb-tests").join(format!("{name}-{}", std::process::id()));
    if d.exists() {
        std::fs::remove_dir_all(&d).unwrap();
    }
    std::fs::create_dir_all(&d).unwrap();
    std::fs::canonicalize(&d).unwrap()
}

fn entry(bin: &Path, id: &str, record: &str) {
    std::fs::create_dir_all(bin.join(id).join("files")).unwrap();
    std::fs::write(bin.join(id).join("record.json"), record).unwrap();
}

/// The entry of a remover is the newest record naming its pid and a path at or above the removed one, in the file system's trash or the stick's; other pids, other paths and a broken record are not it, the broken one is said
#[test]
fn the_entry_of_a_remover_is_its_newest_record_at_or_above_the_path() {
    let fs = fresh("entry");
    let bin = fs.join(FOLDER);
    let removed = fs.join("home/1000/Bilder/Urlaub");
    entry(&bin, "1-1", &format!(r#"{{"v":1,"pid":40,"path":"{}","time":1}}"#, removed.display()));
    entry(&bin, "1-2", &format!(r#"{{"v":1,"pid":41,"path":"{}","time":9}}"#, removed.display()));
    entry(&bin, "1-3", &format!(r#"{{"v":1,"pid":40,"path":"{}","time":9}}"#, fs.join("home/1000/Musik").display()));
    entry(&bin, "1-4", "{nicht json");
    let stick = fs.join(STICK_HOME).join(FOLDER);
    entry(&stick, "2-1", &format!(r#"{{"v":1,"pid":40,"path":"{}","time":5}}"#, fs.join("home/1000/Bilder").display()));
    let f = entry_of(&fs, 40, &removed);
    assert_eq!(f.entry, Some(Entry { id: "2-1".into(), dir: stick.join("2-1"), time: Some(5) }));
    assert_eq!(f.unreadable.len(), 1, "{:?}", f.unreadable);
    assert_eq!(f.unreadable[0].0, bin.join("1-4/record.json"));
    assert_eq!(entry_of(&fs, 42, &removed).entry, None, "no record of that pid");
    let _ = std::fs::remove_dir_all(&fs);
}

/// A file system without a trash folder has no entry and nothing unreadable
#[test]
fn a_file_system_without_a_trash_folder_has_no_entry() {
    let fs = fresh("none");
    let f = entry_of(&fs, 1, &fs.join("a"));
    assert!(f.entry.is_none() && f.unreadable.is_empty(), "{f:?}");
    let _ = std::fs::remove_dir_all(&fs);
}

/// Where the remover cannot enter a tree (a kernel without trees, as on this host), it refuses and removes nothing
#[test]
fn a_remover_without_a_tree_removes_nothing() {
    let d = fresh("no-tree");
    let file = d.join("bleibt.txt");
    std::fs::write(&file, "x").unwrap();
    assert!(matches!(remove(&file, None), Err(Refused::Tree)), "the host has no /proc/self/bitsos_tree");
    assert!(matches!(remove(&file, Some("chat-1")), Err(Refused::Tree)));
    assert!(matches!(remove_as(&file, "Dateiansicht"), Err(Refused::Tree)), "the tree comes first, before the origin");
    assert!(file.exists(), "nothing was removed");
    let _ = std::fs::remove_dir_all(&d);
}

/// The kernel keeps an entry for a folder and for a file or link with one name, not for one more name of a file
#[test]
fn the_kernel_keeps_folders_and_files_with_one_name() {
    let d = fresh("kept");
    let (dir, one, two, link) = (d.join("ordner"), d.join("eins.txt"), d.join("zwei.txt"), d.join("verweis"));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(&one, "1").unwrap();
    std::fs::write(&two, "2").unwrap();
    std::fs::hard_link(&two, d.join("zwei-auch.txt")).unwrap();
    std::os::unix::fs::symlink(&one, &link).unwrap();
    let m = |p: &Path| std::fs::symlink_metadata(p).unwrap();
    assert!(kept(&m(&dir)) && kept(&m(&one)) && kept(&m(&link)));
    assert!(!kept(&m(&two)), "a further name: only removed");
    let _ = std::fs::remove_dir_all(&d);
}
