//! Wave 61: the folder tree's marks come from the person's real rights (build rule 11: as the user the file view
//! runs as, never as root), and its rows follow the place shown (Baum.dc.html).

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use super::*;
use crate::files_bits_test_fix::{self as fix, HOME};

/// A folder the person may not change is grey, one they may is not: access(2) answers for this test's own user,
/// who must not be root (root may change a 0555 folder: the test would prove nothing).
#[test]
fn the_marks_come_from_the_real_rights() {
    let euid = crate::drop_root::euid();
    assert_ne!(
        euid, 0,
        "this test proves the person's rights only when it runs as the person, not as root (build rule 11)"
    );
    let target = option_env!("CARGO_TARGET_DIR")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"), PathBuf::from);
    let dir = target.join("files-tests").join(format!("bits-tree-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (n, mode) in [("frei", 0o755), ("gesperrt", 0o555)] {
        std::fs::create_dir(dir.join(n)).unwrap();
        std::fs::set_permissions(dir.join(n), std::fs::Permissions::from_mode(mode)).unwrap();
    }
    std::fs::write(dir.join("datei"), b"x").unwrap();
    let mut kids = crate::files_bits_disk::subfolders(&dir).expect("read");
    kids.sort_by(|a, b| a.name.cmp(&b.name));
    let got: Vec<(String, Write)> = kids.iter().map(|k| (k.name.to_string_lossy().into_owned(), k.write)).collect();
    assert_eq!(
        got,
        [("frei".to_string(), Write::Yes), ("gesperrt".to_string(), Write::No)],
        "folders only, with their rights"
    );
    std::fs::set_permissions(dir.join("gesperrt"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The rows of the Baum board: `/` open down to the person's folder (it selected, closed, "Persönlich"), the
/// system's folders grey, the read-only ones marked "nur lesen", the Windows room's prefix marked; hidden folders
/// only with Strg+H.
#[test]
fn the_trees_rows_and_marks() {
    let v = fix::tree_view();
    let rows = v.tree_rows();
    let names: Vec<&str> = rows.iter().map(|(r, _)| r.name.as_str()).collect();
    assert_eq!(names, ["/", "bin", "data", "appdata", "home", "1000", "system", "windows", "dev", "tmp", "usr"]);
    let row = |n: &str| rows.iter().find(|(r, _)| r.name == n).map(|(r, _)| r.clone()).unwrap();
    assert_eq!(row("1000").tag, Some(("Persönlich".into(), true)));
    assert!(row("1000").selected && !row("1000").open && row("home").open);
    assert_eq!(row("1000").depth, 3);
    assert_eq!(row("bin").tag, Some(("nur lesen".into(), false)));
    assert!(
        row("bin").grey && row("dev").grey && row("dev").tag.is_none(),
        "grey without the mark: not the person's, not read-only"
    );
    assert_eq!(row("windows").tag, Some(("C: im Windows-Raum".into(), false)));
    assert!(!row("tmp").grey);
    let mut v = fix::tree_view();
    v.tree_read(
        PathBuf::from(HOME),
        Ok(vec![Node { name: ".cache".into(), path: PathBuf::from(HOME).join(".cache"), write: Write::Yes }]),
    );
    v.b_mut().tree.open.insert(PathBuf::from(HOME));
    assert!(v.tree_rows().iter().any(|(r, _)| r.name == ".cache"), "hidden shown");
    v.show_hidden = false;
    assert!(!v.tree_rows().iter().any(|(r, _)| r.name == ".cache"), "and not without Strg+H");
}

/// A disclosure opens a folder (asking for it) and closes it again; a row's click shows its folder.
#[test]
fn a_twist_opens_and_a_click_goes() {
    let mut v = fix::tree_view();
    let usr = v.tree_rows().iter().position(|(r, _)| r.name == "usr").unwrap();
    assert_eq!(
        v.tree_twist(usr),
        [crate::files_model::Cmd::Bits(crate::files_bits::BitsCmd::Tree(PathBuf::from("/usr")))]
    );
    assert!(v.b().tree.open.contains(&PathBuf::from("/usr")));
    v.tree_twist(usr);
    assert!(!v.b().tree.open.contains(&PathBuf::from("/usr")));
    let tmp = v.tree_rows().iter().position(|(r, _)| r.name == "tmp").unwrap();
    let out = v.tree_go(tmp);
    assert!(out.contains(&crate::files_model::Cmd::List(PathBuf::from("/tmp"))), "{out:?}");
}
