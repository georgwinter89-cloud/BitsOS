//! W49: the fsx helpers keep a step's outcome when a look, a read or a removal fails, and only "not there" stays
//! without a word; any other failure is an event (here through the progress sink, as bitspkgd sees it).

use bitspkg::fsx;
use bitspkg::progress::{self, Item};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

fn work(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bitspkg-fsx-{name}-{}", std::process::id()));
    let _ = fsx::remove_tree(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The events named `name` for `path` that came through the sink so far.
fn events(rx: &mpsc::Receiver<Item>, seen: &mut Vec<(String, String)>, name: &str, path: &Path) -> usize {
    while let Ok(i) = rx.try_recv() {
        if let Item::Event(n, kv) = i {
            let p = kv.iter().find(|(k, _)| k == "path").map(|(_, v)| v.clone()).unwrap_or_default();
            seen.push((n, p));
        }
    }
    seen.iter().filter(|(n, p)| n == name && p == &path.display().to_string()).count()
}

#[test]
fn a_failure_other_than_absence_keeps_the_outcome_and_is_an_event() {
    let d = work("events");
    let file = d.join("file");
    std::fs::write(&file, b"abcdef").unwrap();
    let folder = d.join("folder");
    std::fs::create_dir_all(&folder).unwrap();
    let missing = d.join("missing");
    // Below a file: ENOTDIR, a failure that is not "not there".
    let below_file = file.join("x");
    let (tx, rx) = mpsc::channel();
    progress::set(Some(tx));
    let mut seen = Vec::new();

    assert!(fsx::look(&missing, "t.look").is_none());
    assert!(fsx::look(&below_file, "t.look").is_none());
    assert!(fsx::look(&file, "t.look").is_some_and(|m| m.is_file()));
    assert_eq!(events(&rx, &mut seen, "t.look", &missing), 0);
    assert_eq!(events(&rx, &mut seen, "t.look", &below_file), 1);

    assert_eq!(fsx::state_text(&missing, 64, "t.state"), None);
    assert_eq!(fsx::state_text(&folder, 64, "t.state"), None);
    assert_eq!(fsx::state_text(&file, 3, "t.state").as_deref(), Some("abc"));
    assert_eq!(events(&rx, &mut seen, "t.state", &missing), 0);
    assert_eq!(events(&rx, &mut seen, "t.state", &folder), 1);

    fsx::drop_file(&missing, "t.drop");
    fsx::drop_file(&folder, "t.drop");
    assert!(folder.is_dir(), "a folder is no file to drop");
    assert_eq!(events(&rx, &mut seen, "t.drop", &missing), 0);
    assert_eq!(events(&rx, &mut seen, "t.drop", &folder), 1);

    fsx::drop_tree(&missing, "t.tree");
    fsx::drop_tree(&below_file, "t.tree");
    assert_eq!(events(&rx, &mut seen, "t.tree", &missing), 0);
    assert_eq!(events(&rx, &mut seen, "t.tree", &below_file), 1);

    progress::set(None);
    // remove_stale returns its failure: the create after it would fail on the leftover anyway.
    assert_eq!(fsx::remove_stale(&missing), Ok(()));
    assert!(fsx::remove_stale(&folder).is_err());
    let left = d.join("left.new");
    std::fs::write(&left, b"x").unwrap();
    assert_eq!(fsx::remove_stale(&left), Ok(()));
    assert!(!left.exists());
    fsx::remove_tree(&d).unwrap();
}
