use super::{disk, done, mounts, names, no_part_files, put, quiet, run, stepped, temp, until};
use crate::{Choice, End, Job, Kind, Mounts, Op, Phase, RoomKind, Why};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, SystemTime};

const MIB: usize = 1 << 20;

fn real() -> Mounts {
    Mounts::read().unwrap()
}

/// A copy keeps links as links, the files' times and modes, counts items and bytes, and leaves no temporary file
#[test]
fn a_copy_keeps_links_times_and_modes_and_counts_its_progress() {
    let (src, to) = (disk("copy-src"), disk("copy-to"));
    put(&src.join("Urlaub/a.txt"), "eins");
    put(&src.join("Urlaub/innen/b.txt"), "zwei!");
    std::os::unix::fs::symlink("a.txt", src.join("Urlaub/verweis")).unwrap();
    std::fs::set_permissions(src.join("Urlaub/a.txt"), std::fs::Permissions::from_mode(0o640)).unwrap();
    std::fs::set_permissions(src.join("Urlaub/innen"), std::fs::Permissions::from_mode(0o750)).unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    std::fs::File::options().write(true).open(src.join("Urlaub/a.txt")).unwrap().set_modified(old).unwrap();
    put(&src.join("brief.txt"), "x");
    let job = Job::start(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("Urlaub"), src.join("brief.txt")], to: to.clone() }, real(), quiet()).unwrap();
    let o = job.wait();
    done(&o);
    assert_eq!(o.report.made, [to.join("Urlaub"), to.join("brief.txt")]);
    assert_eq!(std::fs::read_to_string(to.join("Urlaub/innen/b.txt")).unwrap(), "zwei!");
    assert_eq!(std::fs::read_link(to.join("Urlaub/verweis")).unwrap(), std::path::Path::new("a.txt"), "a link stays a link");
    let m = std::fs::metadata(to.join("Urlaub/a.txt")).unwrap();
    assert_eq!(m.modified().unwrap(), old);
    assert_eq!(m.permissions().mode() & 0o777, 0o640 & !umask());
    assert_eq!(std::fs::metadata(to.join("Urlaub/innen")).unwrap().permissions().mode() & 0o777, 0o750 & !umask());
    no_part_files(&to);
    no_part_files(&to.join("Urlaub"));
    assert!(src.join("Urlaub/a.txt").exists(), "a copy leaves the source");
    let p = Job::start(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("brief.txt")], to: to.join("Urlaub") }, real(), quiet()).unwrap();
    until(&p, "the end", |j| j.progress().phase == Phase::Ended);
    let pr = p.progress();
    assert_eq!((pr.items_done, pr.items_total, pr.bytes_done, pr.bytes_total), (1, 1, 1, 1));
    done(&p.wait());
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&to);
}

/// The process's umask, as the kernel shows it (/proc/self/status, Linux 4.7 on).
fn umask() -> u32 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find_map(|l| l.strip_prefix("Umask:")).expect("no Umask line in /proc/self/status");
    u32::from_str_radix(line.trim(), 8).unwrap()
}

/// A copy gives modes as cp does without -p: the source's permission bits less the umask; set-user-ID, set-group-ID and sticky bits are not taken along
#[test]
fn a_copy_takes_no_set_id_or_sticky_bits_and_the_umask_applies() {
    let (src, to) = (disk("mode-src"), disk("mode-to"));
    put(&src.join("offen/prog"), "#!/bin/sh\n");
    std::fs::set_permissions(src.join("offen/prog"), std::fs::Permissions::from_mode(0o4777)).unwrap();
    std::fs::set_permissions(src.join("offen"), std::fs::Permissions::from_mode(0o1777)).unwrap();
    assert_eq!(std::fs::metadata(src.join("offen/prog")).unwrap().permissions().mode() & 0o7777, 0o4777, "the source has its set-user-ID bit");
    done(&run(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("offen")], to: to.clone() }, real()));
    let mode = |p: &str| std::fs::metadata(to.join(p)).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode("offen/prog"), 0o777 & !umask());
    assert_eq!(mode("offen"), 0o777 & !umask());
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&to);
}

fn big(p: &std::path::Path, mib: usize) {
    std::fs::write(p, vec![0x5a; mib * MIB]).unwrap();
}

/// Cancel in the middle of a file: the job's own temporary file goes, no final name is left, another job's temporary file stays
#[test]
fn cancel_in_the_middle_removes_only_the_jobs_own_temporary_file() {
    let (src, to) = (disk("cancel-src"), disk("cancel-to"));
    big(&src.join("gross.bin"), 4);
    put(&to.join(".bitsfiles-1-0.part"), "another job's");
    let (notify, step) = stepped();
    let job = Job::start(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("gross.bin")], to: to.clone() }, real(), notify).unwrap();
    let p = step.until(&job, |p| p.bytes_done >= MIB as u64).unwrap();
    assert!(p.bytes_done < p.bytes_total, "in the middle: {p:?}");
    let parts: Vec<String> = names(&to).into_iter().filter(|n| n.ends_with(".part") && n != ".bitsfiles-1-0.part").collect();
    assert_eq!(parts.len(), 1, "the copy is written under a temporary name: {:?}", names(&to));
    assert!(!to.join("gross.bin").exists(), "never a half file under the final name");
    job.cancel();
    step.free();
    let o = job.wait();
    assert_eq!(o.end, End::Cancelled);
    assert_eq!(names(&to), [".bitsfiles-1-0.part"], "only its own temporary file went");
    assert_eq!(std::fs::metadata(src.join("gross.bin")).unwrap().len(), 4 * MIB as u64);
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&to);
}

/// Pause holds a copy between two chunks (nothing more is written), resume finishes it whole
#[test]
fn pause_holds_a_copy_and_resume_finishes_it() {
    let (src, to) = (disk("pause-src"), disk("pause-to"));
    big(&src.join("gross.bin"), 3);
    let (notify, step) = stepped();
    let job = Job::start(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("gross.bin")], to: to.clone() }, real(), notify).unwrap();
    step.until(&job, |p| p.bytes_done >= MIB as u64).unwrap();
    job.pause();
    step.free();
    until(&job, "paused", |j| j.progress().phase == Phase::Paused);
    let held = job.progress().bytes_done;
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(job.progress().bytes_done, held, "nothing is written while paused");
    assert!(held < 3 * MIB as u64 && !to.join("gross.bin").exists());
    job.resume();
    done(&job.wait());
    assert_eq!(std::fs::read(to.join("gross.bin")).unwrap(), vec![0x5a; 3 * MIB]);
    no_part_files(&to);
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&to);
}

/// A name conflict stops the job and asks with both sides for compare; skip keeps the target, for-all answers the next conflicts too
#[test]
fn conflicts_ask_and_skip_keeps_the_target_also_for_all_further() {
    let (src, to) = (disk("conf-src"), disk("conf-to"));
    for n in ["a.txt", "b.txt", "c.txt"] {
        put(&src.join(n), "neu");
    }
    put(&to.join("a.txt"), "alt");
    put(&to.join("b.txt"), "alt");
    let sources = vec![src.join("a.txt"), src.join("b.txt"), src.join("c.txt")];
    let job = Job::start(Op::Copy { room: RoomKind::BitsOs, sources: sources.clone(), to: to.clone() }, real(), quiet()).unwrap();
    until(&job, "a question", |j| j.question().is_some());
    let q = job.question().unwrap();
    assert_eq!(job.progress().phase, Phase::Asking);
    assert_eq!(q.why, Why::Exists);
    assert_eq!((q.source.name.shown.as_str(), q.source.size, q.target.size), ("a.txt", 3, 3));
    assert_eq!(q.target.path, to.join("a.txt"));
    assert!(q.target.modified <= SystemTime::now());
    job.answer(Choice::Skip, true);
    let o = job.wait();
    done(&o);
    assert_eq!(o.report.skipped, [src.join("a.txt"), src.join("b.txt")], "the second was answered by the first answer");
    assert_eq!(std::fs::read_to_string(to.join("a.txt")).unwrap(), "alt");
    assert_eq!(std::fs::read_to_string(to.join("b.txt")).unwrap(), "alt");
    assert_eq!(std::fs::read_to_string(to.join("c.txt")).unwrap(), "neu");
    // Cancel at the question: nothing more is written.
    std::fs::remove_file(to.join("c.txt")).unwrap();
    let job = Job::start(Op::Copy { room: RoomKind::BitsOs, sources, to: to.clone() }, real(), quiet()).unwrap();
    until(&job, "a question", |j| j.question().is_some());
    job.answer(Choice::Cancel, false);
    assert_eq!(job.wait().end, End::Cancelled);
    assert!(!to.join("c.txt").exists());
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&to);
}

/// Replace where the volume has no Papierkorb stops the job at that conflict with a plain line and destroys nothing
#[test]
fn replace_without_a_papierkorb_stops_and_destroys_nothing() {
    assert!(!papierkorb::kernel_keeps(), "this host has BitsOS's trash node: the test expects a host without it");
    let (src, to) = (disk("repl-src"), temp("repl-to"));
    put(&src.join("a.txt"), "neu");
    put(&to.join("a.txt"), "alt");
    let m = mounts(&[(&to, "tmpfs")]);
    let job = Job::start(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("a.txt")], to: to.clone() }, m, quiet()).unwrap();
    until(&job, "a question", |j| j.question().is_some());
    let q = job.question().unwrap();
    let why = q.replace.clone().unwrap_err();
    assert!(matches!(&why.kind, Kind::NoTrash(t) if t.contains("tmpfs") && t.contains("keinen Papierkorb")), "{why:?}");
    job.answer(Choice::Replace, false);
    let o = job.wait();
    assert!(matches!(&o.end, End::Failed(e) if matches!(e.kind, Kind::NoTrash(_))), "{o:?}");
    assert_eq!(std::fs::read_to_string(to.join("a.txt")).unwrap(), "alt", "the old file is never destroyed");
    no_part_files(&to);
    // On ext4 without the kernel's node (this host): the same, said for the system.
    let disk_to = disk("repl-disk");
    put(&disk_to.join("a.txt"), "alt");
    let job = Job::start(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("a.txt")], to: disk_to.clone() }, real(), quiet()).unwrap();
    until(&job, "a question", |j| j.question().is_some());
    assert!(matches!(job.question().unwrap().replace, Err(ref e) if matches!(&e.kind, Kind::NoTrash(t) if t.contains("System"))));
    job.answer(Choice::Replace, false);
    assert!(matches!(job.wait().end, End::Failed(_)));
    assert_eq!(std::fs::read_to_string(disk_to.join("a.txt")).unwrap(), "alt");
    for d in [src, to, disk_to] {
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// A folder into itself is refused before anything is written; folders meeting a folder are merged; a pipe is left out and said
#[test]
fn into_itself_is_refused_folders_merge_and_pipes_are_left_out() {
    let d = disk("merge");
    put(&d.join("Bilder/a.png"), "a");
    let o = run(Op::Copy { room: RoomKind::BitsOs, sources: vec![d.join("Bilder")], to: d.join("Bilder") }, real());
    assert!(matches!(&o.end, End::Failed(e) if e.kind == Kind::IntoItself));
    assert_eq!(names(&d.join("Bilder")), ["a.png"]);
    put(&d.join("Ziel/Bilder/b.png"), "b");
    let sock = std::os::unix::net::UnixListener::bind(d.join("Bilder/steckdose")).unwrap();
    let o = run(Op::Copy { room: RoomKind::BitsOs, sources: vec![d.join("Bilder")], to: d.join("Ziel") }, real());
    done(&o);
    assert_eq!(names(&d.join("Ziel/Bilder")), ["a.png", "b.png"], "merged without a question");
    assert_eq!(o.report.left_out.len(), 1);
    assert_eq!(o.report.left_out[0].kind, Kind::Special);
    drop(sock);
    let _ = std::fs::remove_dir_all(&d);
}

/// A copy into the folder its source lies in is refused before anything is written, as cp refuses a file onto itself: no question, no copy, nothing in the Papierkorb, also by another spelling of the folder
#[test]
fn a_copy_into_its_own_folder_is_refused() {
    let d = disk("same");
    put(&d.join("a.txt"), "eins");
    put(&d.join("Bilder/b.png"), "b");
    std::os::unix::fs::symlink(&d, d.join("hier")).unwrap();
    let cases = [(d.join("a.txt"), d.clone()), (d.join("Bilder"), d.clone()), (d.join("Bilder/../a.txt"), d.join("hier"))];
    for (src, to) in cases {
        let job = Job::start(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.clone()], to }, real(), quiet()).unwrap();
        // The old code asked "replace it with itself?": a question ends the wait as well, and fails below.
        until(&job, "the end or a question", |j| j.finished() || j.question().is_some());
        assert!(job.question().is_none(), "{}: a question was asked: {:?}", src.display(), job.question());
        let o = job.wait();
        assert!(matches!(&o.end, End::Failed(e) if e.kind == Kind::SameFolder), "{}: {:?}", src.display(), o.end);
        assert!(o.report.trashed.is_empty() && o.report.made.is_empty(), "{:?}", o.report);
    }
    assert_eq!(names(&d), ["Bilder", "a.txt", "hier"]);
    assert_eq!(names(&d.join("Bilder")), ["b.png"]);
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "eins");
    no_part_files(&d);
    let _ = std::fs::remove_dir_all(&d);
}

/// New folder (Windows' "Neuer Ordner (2)"), rename refusing a taken name, folder size without following links
#[test]
fn new_folder_rename_and_folder_size() {
    let d = disk("small");
    let m = real();
    assert_eq!(crate::free_name(&d, "Neuer Ordner", &m).unwrap(), "Neuer Ordner");
    done(&run(Op::NewFolder { dir: d.clone(), name: "Neuer Ordner".into() }, real()));
    assert_eq!(crate::free_name(&d, "Neuer Ordner", &m).unwrap(), "Neuer Ordner (2)");
    let again = run(Op::NewFolder { dir: d.clone(), name: "Neuer Ordner".into() }, real());
    assert!(matches!(&again.end, End::Failed(e) if e.kind == Kind::NameTaken));
    put(&d.join("a.txt"), "12345");
    put(&d.join("b.txt"), "");
    let taken = run(Op::Rename { path: d.join("a.txt"), name: "b.txt".into() }, real());
    assert!(matches!(&taken.end, End::Failed(e) if e.kind == Kind::NameTaken), "never replaced: {taken:?}");
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "12345");
    // Windows' own name rules do not hold where the file system takes the name (ext4 here).
    done(&run(Op::Rename { path: d.join("a.txt"), name: "con.txt".into() }, real()));
    done(&run(Op::Rename { path: d.join("con.txt"), name: "a:b?.txt".into() }, real()));
    let slash = run(Op::Rename { path: d.join("a:b?.txt"), name: "x/y".into() }, real());
    assert!(matches!(&slash.end, End::Failed(e) if matches!(e.kind, Kind::NameInvalid(_))));
    put(&d.join("Neuer Ordner/innen/c.bin"), "1234567890");
    std::os::unix::fs::symlink("/usr", d.join("Neuer Ordner/weit")).unwrap();
    let o = run(Op::Size { path: d.clone() }, real());
    done(&o);
    let s = o.report.size.unwrap();
    assert_eq!((s.bytes, s.files, s.folders), (5 + 10 + 4, 4, 2), "the link counts its own 4 bytes, /usr is not entered");
    assert!(s.unreadable.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}
