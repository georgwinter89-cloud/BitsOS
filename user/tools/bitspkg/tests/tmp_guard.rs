//! The tests' folder guard (`common::Tmp`): a test's folder goes when the test ends, also when it failed and
//! bitspkg left read-only versions in it, and a folder a killed run left is replaced by the next run.

mod common;

use common::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// A root with demo 1.0 installed by bitspkg; the version folder it returns is read-only, as bitspkg leaves it.
fn installed(d: &Path) -> PathBuf {
    let work = d.join("pkgs");
    fs::create_dir_all(&work).unwrap();
    let pkg = package(&work, "1.0");
    let root = d.join("root");
    let (code, out, err) = run(&root, &["install", pkg.to_str().unwrap()], None);
    assert_eq!(code, 0, "{out}{err}");
    let ro = fs::read_dir(root.join("apps/demo"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| fs::symlink_metadata(p).unwrap().is_dir() && fs::metadata(p).unwrap().permissions().mode() & 0o200 == 0);
    ro.unwrap_or_else(|| panic!("no read-only version folder below {}: {:?}", root.display(), tree_list(&root)))
}

/// A test that fails still removes its scratch folder, read-only version folders inside it included.
#[test]
fn a_failed_tests_folder_goes_with_its_read_only_versions() {
    let mut seen = None;
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let d = tmp("tmp-guard-failed");
        seen = Some((d.to_path_buf(), installed(&d)));
        panic!("this test's own failure on purpose: the folder must go while it unwinds");
    }));
    assert!(failed.is_err());
    let (d, ro) = seen.expect("the folder was made");
    assert!(!ro.exists() && !d.exists(), "{} stays after a failed test", d.display());
}

/// The folder a killed run left behind is replaced, empty, by the next run of that test, and goes with it.
#[test]
fn a_killed_runs_folder_is_replaced_by_the_next_run() {
    let d = tmp("tmp-guard-killed");
    let ro = installed(&d);
    // A killed run never drops its guard.
    std::mem::forget(d);
    let d = tmp("tmp-guard-killed");
    assert!(!ro.exists(), "{} from the killed run stays", ro.display());
    assert_eq!(tree_list(&d), Vec::<String>::new(), "the next run's folder starts empty");
    let path = d.to_path_buf();
    drop(d);
    assert!(!path.exists(), "{} stays after the test", path.display());
}
