use super::{disk, done, mounts, names, put, quiet, run, until};
use crate::{Choice, End, Fold, Job, Kind, Op, RoomKind, Why, fold_key};
use std::ffi::OsStr;

/// On a file system that ignores case (FAT, told from the mount table) names that meet are found before the first byte and each asks as a conflict with the reason
#[test]
fn names_that_meet_on_fat_are_found_first_and_asked_with_the_reason() {
    let (src, stick) = (disk("meet-src"), disk("meet-stick"));
    put(&src.join("Hafen.JPG"), "gross");
    put(&src.join("Hafen.jpg"), "klein");
    put(&src.join("Bild.png"), "neu");
    put(&stick.join("bild.PNG"), "alt");
    let m = mounts(&[(&stick, "vfat")]);
    let sources = vec![src.join("Bild.png"), src.join("Hafen.JPG"), src.join("Hafen.jpg")];
    let job = Job::start(Op::Copy { room: RoomKind::BitsOs, sources, to: stick.clone() }, m, quiet()).unwrap();
    until(&job, "a question", |j| j.question().is_some());
    let p = job.progress();
    assert_eq!(p.bytes_done, 0, "the meetings are known before the first byte is written");
    let mut met: Vec<Vec<String>> = p.meetings.iter().map(|x| x.names.iter().map(|n| n.shown.clone()).collect()).collect();
    met.sort();
    assert_eq!(met, [vec!["Bild.png".to_string(), "bild.PNG".into()], vec!["Hafen.JPG".to_string(), "Hafen.jpg".into()]]);
    assert!(p.meetings.iter().all(|x| x.fstype == "vfat" && x.dir == stick));
    let q = job.question().unwrap();
    assert_eq!(q.why, Why::Meets { fstype: "vfat".into() });
    assert_eq!((q.source.name.shown.as_str(), q.target.name.shown.as_str()), ("Bild.png", "bild.PNG"));
    job.answer(Choice::Skip, false);
    until(&job, "the second question", |j| j.question().is_some_and(|q| q.source.name.shown == "Hafen.jpg"));
    let q = job.question().unwrap();
    assert_eq!(q.target.name.shown, "Hafen.JPG", "the first of the two, copied by this job");
    assert!(matches!(q.why, Why::Meets { .. }));
    job.answer(Choice::Skip, false);
    done(&job.wait());
    assert_eq!(names(&stick), ["Hafen.JPG", "bild.PNG"]);
    assert_eq!(std::fs::read_to_string(stick.join("bild.PNG")).unwrap(), "alt");
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&stick);
}

/// FAT keeps no links and refuses * ? < > | " : \ control characters, a trailing space or dot: such sources are left out with the reason, the rest is copied
#[test]
fn what_fat_cannot_hold_is_left_out_with_its_reason() {
    let (src, stick) = (disk("fatname-src"), disk("fatname-stick"));
    for n in ["a:b.txt", "frage?.txt", "ende.", "leer ", "gut.txt"] {
        put(&src.join("Ordner").join(n), "x");
    }
    std::os::unix::fs::symlink("gut.txt", src.join("Ordner/verweis")).unwrap();
    let o = run(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("Ordner")], to: stick.clone() }, mounts(&[(&stick, "vfat")]));
    done(&o);
    assert_eq!(names(&stick.join("Ordner")), ["gut.txt"]);
    let mut why: Vec<String> = o.report.left_out.iter().map(|e| e.to_string()).collect();
    why.sort();
    assert_eq!(why.len(), 5, "{why:?}");
    assert!(why.iter().any(|w| w.contains("„a:b.txt“") && w.contains("„:“")), "{why:?}");
    assert!(why.iter().any(|w| w.contains("„ende.“") && w.contains("Punkt")), "{why:?}");
    assert!(why.iter().any(|w| w.contains("„leer “") && w.contains("Leerzeichen")), "{why:?}");
    assert!(o.report.left_out.iter().any(|e| e.kind == Kind::NoLinks), "{why:?}");
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&stick);
}

/// Rename and new folder on FAT refuse the names FAT refuses with a plain line; a change of case alone goes through
#[test]
fn rename_on_fat_refuses_what_fat_refuses_and_changes_case() {
    let stick = disk("fatrename");
    put(&stick.join("Hafen.jpg"), "x");
    let m = || mounts(&[(&stick, "vfat")]);
    for bad in ["a*b.jpg", "x.", "y ", "q\"t"] {
        let o = run(Op::Rename { path: stick.join("Hafen.jpg"), name: bad.into() }, m());
        let End::Failed(e) = &o.end else { panic!("{bad}: {o:?}") };
        assert!(matches!(e.kind, Kind::NameInvalid(_)), "{bad}: {e:?}");
        assert!(e.to_string().contains("FAT"), "{e}");
    }
    let long = "x".repeat(256);
    assert!(matches!(run(Op::Rename { path: stick.join("Hafen.jpg"), name: long.into() }, m()).end, End::Failed(_)));
    let nf = run(Op::NewFolder { dir: stick.clone(), name: "a|b".into() }, m());
    assert!(matches!(&nf.end, End::Failed(e) if matches!(e.kind, Kind::NameInvalid(_))));
    // Windows' device names are fine on FAT: only what FAT itself refuses is refused.
    done(&run(Op::NewFolder { dir: stick.clone(), name: "CON".into() }, m()));
    done(&run(Op::Rename { path: stick.join("Hafen.jpg"), name: "Hafen.JPG".into() }, m()));
    assert_eq!(names(&stick), ["CON", "Hafen.JPG"]);
    assert_eq!(fold_key(OsStr::new("Hafen.jpg.."), Fold::Ascii), b"HAFEN.JPG");
    assert_ne!(fold_key(OsStr::new("Ärger"), Fold::Ascii), fold_key(OsStr::new("ärger"), Fold::Ascii), "V2's FAT folds ASCII only");
    assert_eq!(fold_key(OsStr::new("Ärger"), Fold::Unicode), fold_key(OsStr::new("ärger"), Fold::Unicode));
    let _ = std::fs::remove_dir_all(&stick);
}
