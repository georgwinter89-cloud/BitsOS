use super::{disk, done, mounts, names, no_part_files, put, quiet, run, temp, until};
use crate::{Choice, End, Job, Kind, Mounts, Op};
use std::os::unix::fs::MetadataExt;

fn real() -> Mounts {
    Mounts::read().unwrap()
}

/// A move inside one file system is rename(2) (the same inode); a folder meeting a folder is merged name by name
#[test]
fn a_move_on_one_file_system_renames_and_merges_folders() {
    let d = disk("mv-same");
    put(&d.join("a/Bilder/x.png"), "x");
    put(&d.join("a/brief.txt"), "b");
    put(&d.join("ziel/Bilder/y.png"), "y");
    let ino = std::fs::metadata(d.join("a/brief.txt")).unwrap().ino();
    let o = run(Op::Move { sources: vec![d.join("a/brief.txt"), d.join("a/Bilder")], to: d.join("ziel") }, real());
    done(&o);
    assert_eq!(std::fs::metadata(d.join("ziel/brief.txt")).unwrap().ino(), ino, "renamed, not copied");
    assert_eq!(names(&d.join("ziel/Bilder")), ["x.png", "y.png"]);
    assert_eq!(names(&d.join("a")), Vec::<String>::new(), "the merged source folder is gone");
    let _ = std::fs::remove_dir_all(&d);
}

/// Across file systems a move copies first and removes the sources only after the whole copy; a skipped file and its folder stay
#[test]
fn a_move_across_file_systems_removes_sources_only_after_the_copy() {
    let (src, to) = (temp("mv-across-src"), disk("mv-across-to"));
    assert_ne!(std::fs::metadata(&src).unwrap().dev(), std::fs::metadata(&to).unwrap().dev(), "the test needs two file systems");
    put(&src.join("Urlaub/a.txt"), "a");
    put(&src.join("Urlaub/b.txt"), "b");
    put(&src.join("einzeln.txt"), "e");
    put(&to.join("Urlaub/b.txt"), "alt");
    let job = Job::start(Op::Move { sources: vec![src.join("Urlaub"), src.join("einzeln.txt")], to: to.clone() }, real(), quiet()).unwrap();
    until(&job, "a question", |j| j.question().is_some());
    assert!(src.join("einzeln.txt").exists() && src.join("Urlaub/a.txt").exists(), "nothing is removed before the whole copy succeeded");
    job.answer(Choice::Skip, false);
    let o = job.wait();
    done(&o);
    assert_eq!(names(&to.join("Urlaub")), ["a.txt", "b.txt"]);
    assert_eq!(std::fs::read_to_string(to.join("Urlaub/b.txt")).unwrap(), "alt");
    assert_eq!(names(&src), ["Urlaub"], "the folder keeps the skipped file");
    assert_eq!(names(&src.join("Urlaub")), ["b.txt"]);
    no_part_files(&to.join("Urlaub"));
    // A cancelled move across removes nothing of the sources.
    put(&src.join("zwei.txt"), "z");
    put(&to.join("zwei.txt"), "alt");
    let job = Job::start(Op::Move { sources: vec![src.join("Urlaub"), src.join("zwei.txt")], to: to.clone() }, real(), quiet()).unwrap();
    until(&job, "a question", |j| j.question().is_some());
    job.cancel();
    assert_eq!(job.wait().end, End::Cancelled);
    assert!(src.join("zwei.txt").exists() && src.join("Urlaub/b.txt").exists());
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&to);
}

/// A link to a mount point is moved as the link it is (rename(2) moves the name); the mount point itself is refused
#[test]
fn a_link_to_a_mount_point_moves_as_a_link() {
    let d = disk("mv-link-mount");
    std::fs::create_dir_all(d.join("eingehaengt")).unwrap();
    std::fs::create_dir_all(d.join("ziel")).unwrap();
    std::os::unix::fs::symlink(d.join("eingehaengt"), d.join("verweis")).unwrap();
    let m = || mounts(&[(&d.join("eingehaengt"), "ext4")]);
    done(&run(Op::Move { sources: vec![d.join("verweis")], to: d.join("ziel") }, m()));
    assert_eq!(std::fs::read_link(d.join("ziel/verweis")).unwrap(), d.join("eingehaengt"), "the link moved");
    assert!(d.join("eingehaengt").is_dir(), "its target stays");
    match run(Op::Move { sources: vec![d.join("eingehaengt")], to: d.join("ziel") }, m()).end {
        End::Failed(e) => assert_eq!(e.kind, Kind::MountPoint),
        other => panic!("{other:?}"),
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Delete goes only to the Papierkorb: without one (tmpfs, or no kernel node) nothing is deleted; the trash itself and a mount point are refused
#[test]
fn delete_without_a_papierkorb_deletes_nothing() {
    assert!(!papierkorb::kernel_keeps(), "this host has BitsOS's trash node: the test expects a host without it");
    let (d, t) = (disk("del"), temp("del"));
    put(&d.join("a.txt"), "a");
    put(&t.join("b.txt"), "b");
    put(&d.join(".papierkorb/1-1/files/x"), "x");
    std::fs::create_dir(d.join("eingehaengt")).unwrap();
    let m = || mounts(&[(&d, "ext4"), (&t, "tmpfs"), (&d.join("eingehaengt"), "vfat")]);
    let fail = |p: std::path::PathBuf| match run(Op::Delete { paths: vec![p] }, m()).end {
        End::Failed(e) => e,
        other => panic!("{other:?}"),
    };
    let e = fail(d.join("a.txt"));
    assert!(matches!(&e.kind, Kind::NoTrash(w) if w.contains("System") && w.contains("nichts wurde gelöscht")), "{e:?}");
    let e = fail(t.join("b.txt"));
    assert!(matches!(&e.kind, Kind::NoTrash(w) if w.contains("tmpfs")), "{e:?}");
    assert_eq!(fail(d.join(".papierkorb/1-1/files/x")).kind, Kind::InTrash);
    assert_eq!(fail(d.join("eingehaengt")).kind, Kind::MountPoint);
    assert_eq!(fail(d.join("nichts")).kind, Kind::NotFound);
    assert!(d.join("a.txt").exists() && t.join("b.txt").exists() && d.join(".papierkorb/1-1/files/x").exists());
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&t);
}
