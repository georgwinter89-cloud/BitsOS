use super::{disk, done, mounts, put, run, temp};
use crate::{End, Kind, Op};

/// Georg 27.11.: a delete where no Papierkorb is (tmpfs) deletes nothing and names the paths for the question; on a kernel without the Papierkorb's node nothing is offered
#[test]
fn a_delete_without_a_papierkorb_names_what_the_question_asks_for() {
    let (d, t) = (disk("forever-del"), temp("forever-del"));
    put(&t.join("b.txt"), "b");
    put(&t.join("c/innen.txt"), "c");
    put(&d.join("a.txt"), "a");
    let m = || mounts(&[(&d, "ext4"), (&t, "tmpfs")]);
    let o = run(Op::Delete { paths: vec![t.join("b.txt"), t.join("c")] }, m());
    assert!(matches!(&o.end, End::Failed(e) if matches!(&e.kind, Kind::NoTrash(w) if w.contains("tmpfs"))), "{:?}", o.end);
    assert_eq!(o.report.forever, [t.join("b.txt"), t.join("c")]);
    assert!(t.join("b.txt").exists() && t.join("c/innen.txt").exists(), "nothing deleted without the yes");
    let o = run(Op::Delete { paths: vec![d.join("a.txt")] }, m());
    assert!(o.report.forever.is_empty(), "ext4 keeps a Papierkorb (this host's kernel only lacks the node): no question");
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&t);
}

/// After the yes the names go for good, a folder with its contents and a link without what it leads to; what has a Papierkorb, lies in one, is a mount point or holds one deep inside is refused before anything goes
#[test]
fn the_yes_deletes_for_good_only_where_no_papierkorb_is() {
    let (d, t) = (disk("forever-yes"), temp("forever-yes"));
    put(&t.join("b.txt"), "b");
    put(&t.join("c/innen/x.txt"), "x");
    put(&d.join("bleibt.txt"), "bleibt");
    std::os::unix::fs::symlink(d.join("bleibt.txt"), t.join("c/verweis")).unwrap();
    std::fs::create_dir(t.join("eingehaengt")).unwrap();
    let m = || mounts(&[(&d, "ext4"), (&t, "tmpfs"), (&t.join("eingehaengt"), "tmpfs")]);
    let fail = |paths: Vec<std::path::PathBuf>| match run(Op::DeleteForever { paths }, m()).end {
        End::Failed(e) => e.kind,
        other => panic!("{other:?}"),
    };
    assert_eq!(fail(vec![t.join("b.txt"), d.join("bleibt.txt")]), Kind::HasTrash);
    assert_eq!(fail(vec![t.join("b.txt"), t.join("eingehaengt")]), Kind::MountPoint);
    put(&t.join(".papierkorb/1-1/files/y"), "y");
    assert_eq!(fail(vec![t.join(".papierkorb/1-1/files/y")]), Kind::InTrash);
    assert!(t.join("b.txt").exists(), "a refusal deletes nothing, also of the names before it");
    let o = run(Op::DeleteForever { paths: vec![t.join("b.txt"), t.join("c")] }, mounts(&[(&d, "ext4"), (&t, "tmpfs"), (&t.join("c/innen"), "vfat")]));
    assert!(matches!(&o.end, End::Failed(e) if e.kind == Kind::MountPoint && e.path.as_deref() == Some(t.join("c/innen").as_path())), "{:?}", o.end);
    assert!(t.join("b.txt").exists() && t.join("c/innen/x.txt").exists() && t.join("c/verweis").exists(), "a file system mounted deep inside stops the delete before anything goes");
    let o = run(Op::DeleteForever { paths: vec![t.join("b.txt"), t.join("c")] }, m());
    done(&o);
    assert_eq!(o.report.destroyed, [t.join("b.txt"), t.join("c")]);
    assert!(!t.join("b.txt").exists() && !t.join("c").exists());
    assert_eq!(std::fs::read_to_string(d.join("bleibt.txt")).unwrap(), "bleibt", "the link went, not its target");
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&t);
}
