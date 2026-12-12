use super::{disk, done, mounts, names, no_part_files, put, quiet, run, until};
use crate::{End, Job, Kind, Mounts, Op, RoomKind};
use std::path::{Path, PathBuf};

fn real() -> Mounts {
    Mounts::read().unwrap()
}

/// A copy in a Windows room of `sources` into `to`, without a question (Explorer asks none for its own folder).
fn windows_copy(sources: Vec<PathBuf>, to: &Path, m: Mounts) -> crate::Outcome {
    let job = Job::start(Op::Copy { sources, to: to.to_path_buf(), room: RoomKind::Windows }, m, quiet()).unwrap();
    until(&job, "the end or a question", |j| j.finished() || j.question().is_some());
    assert!(job.question().is_none(), "a question was asked: {:?}", job.question());
    job.wait()
}

fn made(o: &crate::Outcome) -> Vec<String> {
    o.report.made.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

/// Georg 27.11.: in a Windows room a copy into its own folder makes "Name - Kopie.ext", then "Name - Kopie (2).ext", a copy of a copy "Name - Kopie - Kopie.ext", a folder "Name - Kopie" with its contents, as Explorer names them; the original stays
#[test]
fn a_copy_into_its_own_folder_in_a_windows_room_is_named_as_explorer_names_it() {
    let d = disk("kopie");
    put(&d.join("Hafen.jpg"), "bild");
    put(&d.join("Urlaub.2026/a.txt"), "a");
    put(&d.join("archiv.tar.gz"), "z");
    put(&d.join(".bashrc"), "b");
    let o = windows_copy(vec![d.join("Hafen.jpg")], &d, real());
    done(&o);
    assert_eq!(made(&o), ["Hafen - Kopie.jpg"]);
    assert_eq!(std::fs::read_to_string(d.join("Hafen - Kopie.jpg")).unwrap(), "bild");
    assert_eq!(made(&windows_copy(vec![d.join("Hafen.jpg")], &d, real())), ["Hafen - Kopie (2).jpg"]);
    assert_eq!(made(&windows_copy(vec![d.join("Hafen.jpg")], &d, real())), ["Hafen - Kopie (3).jpg"]);
    assert_eq!(made(&windows_copy(vec![d.join("Hafen - Kopie.jpg")], &d, real())), ["Hafen - Kopie - Kopie.jpg"]);
    let o = windows_copy(vec![d.join("Urlaub.2026"), d.join("archiv.tar.gz"), d.join(".bashrc")], &d, real());
    done(&o);
    assert_eq!(made(&o), ["Urlaub.2026 - Kopie", "archiv.tar - Kopie.gz", ".bashrc - Kopie"], "a folder has no extension, a file's is after the last dot, a leading dot is none");
    assert_eq!(std::fs::read_to_string(d.join("Urlaub.2026 - Kopie/a.txt")).unwrap(), "a");
    assert_eq!(std::fs::read_to_string(d.join("Hafen.jpg")).unwrap(), "bild", "the original stays");
    no_part_files(&d);
    let _ = std::fs::remove_dir_all(&d);
}

/// The same name twice in one job gets two numbers; a source from another folder in the same job keeps its own name and the normal way
#[test]
fn a_windows_copy_of_own_and_other_sources_in_one_job() {
    let (d, other) = (disk("kopie-mix"), disk("kopie-mix-other"));
    put(&d.join("a.txt"), "a");
    put(&d.join("a - Kopie.txt"), "schon da");
    put(&other.join("neu.txt"), "n");
    let o = windows_copy(vec![d.join("a.txt"), other.join("neu.txt")], &d, real());
    done(&o);
    assert_eq!(made(&o), ["a - Kopie (2).txt", "neu.txt"]);
    assert_eq!(std::fs::read_to_string(d.join("a - Kopie.txt")).unwrap(), "schon da", "a name in use is never replaced");
    assert_eq!(names(&d), ["a - Kopie (2).txt", "a - Kopie.txt", "a.txt", "neu.txt"]);
    for x in [d, other] {
        let _ = std::fs::remove_dir_all(&x);
    }
}

/// On FAT the copy's name is free only when no name meets it without case: "A - KOPIE.TXT" takes "a - Kopie.txt"
#[test]
fn a_windows_copy_on_fat_takes_the_next_name_that_meets_none() {
    let stick = disk("kopie-fat");
    put(&stick.join("a.txt"), "a");
    put(&stick.join("A - KOPIE.TXT"), "x");
    let o = windows_copy(vec![stick.join("a.txt")], &stick, mounts(&[(&stick, "vfat")]));
    done(&o);
    assert_eq!(made(&o), ["a - Kopie (2).txt"]);
    let _ = std::fs::remove_dir_all(&stick);
}

/// In a BitsOS room the same copy stays refused (cp), and nothing is written: the room's kind is what the caller says
#[test]
fn the_same_copy_in_a_bitsos_room_stays_refused() {
    let d = disk("kopie-bitsos");
    put(&d.join("a.txt"), "a");
    let o = run(Op::Copy { sources: vec![d.join("a.txt")], to: d.clone(), room: RoomKind::BitsOs }, real());
    assert!(matches!(&o.end, End::Failed(e) if e.kind == Kind::SameFolder && e.kind.to_string() == "Das liegt schon in diesem Ordner."), "{:?}", o.end);
    assert_eq!(names(&d), ["a.txt"]);
    let _ = std::fs::remove_dir_all(&d);
}
