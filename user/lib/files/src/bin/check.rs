//! `bitsfiles-check EXT4_DIR FAT_DIR`: the file view's engine on V2's own kernel, as the person runs it (uid 1000,
//! outside any tree), for the QEMU scenario host/tests/fv/10-engine.sh: a folder on /data (ext4) and one on a FAT
//! volume (the boot stick's \BITSOS2\home, the FAT folder uid 1000 may write). A test tool of its own (build rule
//! 4): the file view never starts it. Also "Öffnen mit" from a launcher tree of its own (V2 ships no globs2 yet),
//! the names the view proposes, the six pinned folders (the kernel made them in the home), the file view's
//! removals named "Dateiansicht" in the Papierkorb's record while the remover with a chat (as the assistant's
//! `loeschen` calls it; its yes is Georg's alone, so the assistant itself is not driven here) stays `rm`, a delete
//! in /tmp (tmpfs, no Papierkorb) that deletes nothing until the yes, and a copy into its own folder on FAT in a
//! Windows room ("Name - Kopie"). Prints `ok: ...` per check and `trashed-ext DIR`, `trashed-fat DIR` for the
//! scenario's restore; ends with `GREEN: ...`, or `RED: ...` and exit 1.
#![forbid(unsafe_code)]

use bitsfiles::{By, Candidate, Choice, End, Job, Kind, Mounts, Notify, Op, Opens, Order, Outcome, Progress, Room, RoomKind, Sources, Watch, Why};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

// The host tests' step-by-step notify, the same file (no copy of it here).
#[path = "../tests/step.rs"]
mod step;
use step::stepped;

type R = Result<(), String>;
const MIB: u64 = 1 << 20;

fn need(cond: bool, what: &str) -> R {
    if cond {
        println!("ok: {what}");
        Ok(())
    } else {
        Err(what.to_string())
    }
}

fn io<T>(r: std::io::Result<T>, what: &str) -> Result<T, String> {
    r.map_err(|e| format!("{what}: {e}"))
}

fn quiet() -> Notify {
    Arc::new(|| {})
}

fn start(op: Op) -> Result<Job, String> {
    let m = Mounts::read().map_err(|e| e.to_string())?;
    io(Job::start(op, m, quiet()), "start a job")
}

/// Waits for the job's question (a bound against a hang only).
fn question(job: &Job) -> Result<bitsfiles::Conflict, String> {
    let end = Instant::now() + Duration::from_secs(300);
    loop {
        if let Some(q) = job.question() {
            return Ok(q);
        }
        if job.finished() || Instant::now() > end {
            return Err(format!("no question came: {:?}", job.progress()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn names(dir: &Path) -> Result<Vec<String>, String> {
    let mut v: Vec<String> = io(std::fs::read_dir(dir), "list")?.map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned())).collect::<std::io::Result<_>>().map_err(|e| e.to_string())?;
    v.sort();
    Ok(v)
}

fn ended(o: &Outcome, what: &str) -> R {
    need(o.end == End::Done, &format!("{what} ended done ({:?})", o.end))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [ext, fat] = a.as_slice() else {
        eprintln!("usage: bitsfiles-check EXT4_DIR FAT_DIR (both empty folders of uid 1000)");
        std::process::exit(2);
    };
    match run(Path::new(ext), Path::new(fat)) {
        Ok(()) => println!("GREEN: the engine on V2: listing, FAT meetings, Papierkorb on ext4 and FAT named Dateiansicht, cancel, moves, Name - Kopie, statx, watch, open with, names, the six pinned, a removal with a chat, the question before a delete in /tmp, drives"),
        Err(e) => {
            println!("RED: {e}");
            std::process::exit(1);
        }
    }
}

fn run(ext: &Path, fat: &Path) -> R {
    let m = Mounts::read().map_err(|e| e.to_string())?;
    let (fe, ff) = (m.fs_of(ext).map_err(|e| e.to_string())?, m.fs_of(fat).map_err(|e| e.to_string())?);
    need(fe.fstype == "ext4" && ff.fstype == "vfat", &format!("the two folders lie on ext4 ({}) and vfat ({})", fe.fstype, ff.fstype))?;
    need(papierkorb::kernel_keeps(), "the kernel's Papierkorb node is there")?;
    let src = ext.join("src");
    io(std::fs::create_dir_all(src.join("Ordner/innen")), "src")?;
    io(std::fs::write(src.join("Hafen.JPG"), "gross"), "Hafen.JPG")?;
    io(std::fs::write(src.join("Hafen.jpg"), "klein"), "Hafen.jpg")?;
    io(std::fs::write(src.join(OsStr::from_bytes(b"caf\xe9.txt")), "roh"), "a name that is no text")?;
    io(std::fs::write(src.join("Ordner/innen/x.txt"), "innen"), "x.txt")?;
    io(std::fs::write(src.join("gross.bin"), vec![7u8; 8 * MIB as usize]), "gross.bin")?;
    io(std::os::unix::fs::symlink("Hafen.JPG", src.join("verweis")), "a link")?;
    listing(&src)?;
    fat_folds_as_the_engine(fat)?;
    meetings_and_replace_on_fat(&src, fat)?;
    let t = io(std::fs::metadata(src.join("Ordner/innen/x.txt")), "x.txt")?;
    let o = start(Op::Delete { paths: vec![src.join("Ordner")] })?.wait();
    ended(&o, "delete on ext4")?;
    let entry = o.report.trashed.first().and_then(|t| t.entry.clone()).ok_or("the ext4 removal has no Papierkorb entry")?;
    need(entry.starts_with(fe.point.join(".papierkorb")) && !src.join("Ordner").exists(), &format!("Ordner is in {} ({} bytes kept)", entry.display(), t.len()))?;
    let rec = io(std::fs::read_to_string(entry.join("record.json")), "record.json")?;
    need(rec.contains("\"command\":\"Dateiansicht\""), &format!("the file view's removal is named Dateiansicht, not rm: {rec}"))?;
    println!("trashed-ext {}", entry.display());
    cancel_in_the_middle(&src, fat)?;
    moves(&src, ext, fat)?;
    kopie_on_fat(fat)?;
    let p = bitsfiles::properties(&src.join("Hafen.JPG"), &Room::BitsOs).map_err(|e| e.to_string())?;
    need(p.created.is_some(), "statx gives the birth time of a file on ext4")?;
    let pf = bitsfiles::properties(&fat.join("Hafen.jpg"), &Room::BitsOs).map_err(|e| e.to_string())?;
    println!("ok: properties on FAT (created {:?}, modified {:?})", pf.created.is_some(), pf.modified);
    watch(&src)?;
    open_with(ext)?;
    names_and_pinned(ext, fat)?;
    removal_with_a_chat(ext, &fe.point)?;
    forever_in_tmp()?;
    drives()
}

fn listing(src: &Path) -> R {
    let l = bitsfiles::list(src, &Room::BitsOs, false, Order { by: By::Name, descending: false }).map_err(|e| e.to_string())?;
    let shown: Vec<&str> = l.entries.iter().map(|e| e.name.shown.as_str()).collect();
    need(shown == ["Ordner", "caf\\xe9.txt", "gross.bin", "Hafen.JPG", "Hafen.jpg", "verweis"], &format!("the listing keeps the case and the bytes: {shown:?}"))?;
    let odd = l.entries.iter().find(|e| !e.name.is_text).ok_or("no entry for the name that is no text")?;
    need(io(std::fs::read_to_string(&odd.path), "open it")? == "roh", "the name that is no text opens")
}

/// V2's FAT takes names that differ in ASCII case for one, and not those that differ in other letters (the engine's
/// `Fold::Ascii`); it refuses a name with `:` as the engine does.
fn fat_folds_as_the_engine(fat: &Path) -> R {
    io(std::fs::write(fat.join("Probe.TXT"), "p"), "Probe.TXT")?;
    let same = std::fs::metadata(fat.join("probe.txt")).map(|m| m.ino()).ok() == Some(io(std::fs::metadata(fat.join("Probe.TXT")), "Probe")?.ino());
    need(same, "V2's FAT finds Probe.TXT as probe.txt")?;
    io(std::fs::write(fat.join("Ärger"), "1"), "Ärger")?;
    need(!fat.join("ärger").exists(), "V2's FAT keeps Ärger and ärger apart (ASCII folding, as the engine)")?;
    let e = std::fs::write(fat.join("a:b"), "x").err().map(|e| e.raw_os_error());
    need(e == Some(Some(22)), &format!("V2's FAT refuses a:b (EINVAL) as the engine does: {e:?}"))?;
    let o = start(Op::Rename { path: fat.join("Probe.TXT"), name: "a:b".into() })?.wait();
    need(matches!(&o.end, End::Failed(e) if matches!(e.kind, Kind::NameInvalid(_))), &format!("the engine refuses it first with a plain line: {:?}", o.end))?;
    io(std::fs::remove_file(fat.join("Probe.TXT")), "Probe")?;
    io(std::fs::remove_file(fat.join("Ärger")), "Ärger")
}

fn meetings_and_replace_on_fat(src: &Path, fat: &Path) -> R {
    let job = start(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("Hafen.JPG"), src.join("Hafen.jpg")], to: fat.to_path_buf() })?;
    let q = question(&job)?;
    let p = job.progress();
    need(p.meetings.len() == 1 && p.meetings[0].names.len() == 2 && p.meetings[0].fstype == "vfat", &format!("the meeting of Hafen.JPG and Hafen.jpg is found first: {:?}", p.meetings))?;
    need(q.why == Why::Meets { fstype: "vfat".into() } && q.source.name.shown == "Hafen.jpg" && q.target.name.shown == "Hafen.JPG", &format!("the second asks why: {q:?}"))?;
    need(q.replace.is_ok(), &format!("FAT keeps a Papierkorb, so replace is possible: {:?}", q.replace))?;
    job.answer(Choice::Skip, false);
    ended(&job.wait(), "the copy with a skip")?;
    need(names(fat)? == ["Hafen.JPG"] && io(std::fs::read_to_string(fat.join("Hafen.JPG")), "read")? == "gross", "only Hafen.JPG is on FAT")?;
    let job = start(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("Hafen.jpg")], to: fat.to_path_buf() })?;
    question(&job)?;
    job.answer(Choice::Replace, false);
    let o = job.wait();
    ended(&o, "the copy with a replace")?;
    let entry = o.report.trashed.first().and_then(|t| t.entry.clone()).ok_or("the replaced file has no Papierkorb entry")?;
    need(entry.to_string_lossy().contains("BITSOS2/home/.papierkorb"), &format!("the old Hafen.JPG is in the stick's Papierkorb {}", entry.display()))?;
    need(names(fat)? == ["Hafen.jpg"] && io(std::fs::read_to_string(fat.join("Hafen.jpg")), "read")? == "klein", "the new one has its name")?;
    println!("trashed-fat {}", entry.display());
    Ok(())
}

fn cancel_in_the_middle(src: &Path, fat: &Path) -> R {
    let (notify, step) = stepped();
    let m = Mounts::read().map_err(|e| e.to_string())?;
    let job = io(Job::start(Op::Copy { room: RoomKind::BitsOs, sources: vec![src.join("gross.bin")], to: fat.to_path_buf() }, m, notify), "start")?;
    step.until(&job, |p| p.bytes_done >= MIB)?;
    let parts = names(fat)?.into_iter().filter(|n| n.ends_with(".part")).count();
    need(parts == 1 && !fat.join("gross.bin").exists(), "in the middle the copy is under its temporary name only")?;
    job.cancel();
    step.free();
    let o = job.wait();
    need(o.end == End::Cancelled, &format!("cancelled: {:?}", o.end))?;
    need(names(fat)? == ["Hafen.jpg"], "the cancelled copy left no temporary file and no half file on FAT")
}

fn moves(src: &Path, ext: &Path, fat: &Path) -> R {
    io(std::fs::write(src.join("rueber.txt"), "r"), "rueber")?;
    let odd = src.join(OsStr::from_bytes(b"caf\xe9.txt"));
    let o = start(Op::Move { sources: vec![src.join("rueber.txt"), odd.clone(), src.join("verweis")], to: fat.to_path_buf() })?.wait();
    ended(&o, "the move onto FAT")?;
    need(fat.join("rueber.txt").exists() && !src.join("rueber.txt").exists(), "moved across: copied, then the source removed")?;
    let kinds: Vec<Kind> = o.report.left_out.iter().map(|e| e.kind.clone()).collect();
    need(kinds.len() == 2 && kinds.contains(&Kind::NoLinks) && kinds.iter().any(|k| matches!(k, Kind::NameInvalid(_))), &format!("FAT takes no link and no name that is no text: {kinds:?}"))?;
    need(odd.exists() && std::fs::symlink_metadata(src.join("verweis")).is_ok(), "what was left out stays where it was")?;
    let ino = io(std::fs::metadata(src.join("gross.bin")), "gross")?.ino();
    let to: PathBuf = ext.join("ziel");
    io(std::fs::create_dir_all(&to), "ziel")?;
    ended(&start(Op::Move { sources: vec![src.join("gross.bin")], to: to.clone() })?.wait(), "the move on ext4")?;
    need(io(std::fs::metadata(to.join("gross.bin")), "moved")?.ino() == ino, "a move on one file system is a rename (same inode)")
}

fn watch(src: &Path) -> R {
    let mut w = Watch::open(src).map_err(|e| e.to_string())?;
    let st = io(std::process::Command::new("/bin/sh").arg("-c").arg(format!("echo x > '{}/von-aussen.txt'", src.display())).status(), "sh")?;
    need(st.success(), "another process writes a file")?;
    let c = w.changes().map_err(|e| e.to_string())?;
    need(c.contains(&bitsfiles::Change::Added("von-aussen.txt".into())), &format!("the watch sees it: {c:?}"))
}

fn drives() -> R {
    let built = bitsfiles::room_map(&laufwerke::Layout::bitsos()).map_err(|e| e.to_string())?;
    for s in &built.skipped {
        println!("note: {s}");
    }
    let ds = bitsfiles::drives(&built.map);
    for d in &ds {
        println!("ok: drive {} {} ({}): {:?}", d.name, d.letter, d.root.display(), d.space);
    }
    let space = |c: char| ds.iter().find(|d| d.letter.as_char() == c).map(|d| d.space.clone());
    let dspace = space('D').ok_or("no D:")?.map_err(|e| e.to_string())?;
    need(dspace.total > 0 && dspace.free <= dspace.total, "D: has its statfs numbers")?;
    match space('C').ok_or("no C:")? {
        Ok(c) => need(c.total == dspace.total, "C: and D: show the same volume"),
        Err(e) => {
            println!("ok: C: has no folder yet on this machine ({e})");
            Ok(())
        }
    }
}

fn put(p: &Path, text: &str) -> R {
    io(std::fs::create_dir_all(p.parent().ok_or("a path without a folder")?), "a folder")?;
    io(std::fs::write(p, text), &p.display().to_string())
}

/// Öffnen mit on V2's file system: two library programs (stick launchers) for text/plain (globs2 ignores the case of
/// `*.txt`), the mimeapps.list default first, and the default's command really opens the file; a `.exe` names V2's
/// bitsrun.
fn open_with(ext: &Path) -> R {
    let d = ext.join("programme");
    put(&d.join("share/mime/globs2"), "50:text/plain:*.txt\n")?;
    for (id, name) in [("zeigen", "Zeigen"), ("schreiben", "Schreiben")] {
        let launcher = d.join("bin").join(id);
        put(&launcher, &format!("cat \"$1\" > \"${{0%/*}}/{id}.gelesen\"\n"))?;
        io(std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)), "chmod")?;
        put(&d.join("bin").join(format!("{id}.desktop")), &format!("[Desktop Entry]\nType=Application\nName={name}\nExec={id} %f\nMimeType=text/plain;\n"))?;
    }
    put(&d.join("config/mimeapps.list"), "[Default Applications]\ntext/plain=schreiben.desktop;\n")?;
    let file = d.join("Brief.TXT");
    put(&file, "Hallo")?;
    let sources = Sources { data_dirs: vec![d.join("share")], config_home: d.join("config"), config_dirs: Vec::new(), desktops: Vec::new() };
    // The library's two programs as bitscomp sends them (its index read their desktop files' MimeType).
    let all: Vec<Candidate> = ["zeigen", "schreiben"]
        .iter()
        .map(|id| Candidate {
            id: id.to_string(),
            name: id.to_string(),
            desktop_ids: vec![format!("{id}.desktop")],
            mime_types: vec!["text/plain".into()],
            opens: Opens::Exec { head: vec!["/bin/sh".into(), d.join("bin").join(id).display().to_string()], line: format!("{id} %f"), icon: String::new(), location: String::new() },
        })
        .collect();
    let c = bitsfiles::choices(&file, None, &all, &sources).map_err(|e| e.to_string())?;
    let got: Vec<(&str, bool)> = c.programs.iter().map(|p| (p.id.as_str(), p.default)).collect();
    need(c.mime.as_deref() == Some("text/plain") && got == [("schreiben", true), ("zeigen", false)], &format!("Öffnen mit takes both library programs, the default first: {:?} {got:?} {:?}", c.mime, c.notes))?;
    let argv = &c.programs[0].argv;
    let st = io(std::process::Command::new(&argv[0]).args(&argv[1..]).status(), "start the default")?;
    need(st.success() && io(std::fs::read_to_string(d.join("bin/schreiben.gelesen")), "read")? == "Hallo", &format!("the default's command {argv:?} opens the file"))?;
    let w = bitsfiles::choices(&d.join("Setup.exe"), None, &all, &sources).map_err(|e| e.to_string())?;
    let wine = w.programs.first().ok_or("no program for Setup.exe")?;
    need(w.programs.len() == 1 && wine.id == "wine" && wine.default && Path::new(&wine.argv[0]).is_file(), &format!("a .exe opens through V2's own {:?}", wine.argv))?;
    io(std::fs::remove_dir_all(&d), "programme")
}

/// The names the view proposes and the pinned folders on V2's file systems: FAT takes "neuer ordner" for
/// "Neuer Ordner", ext4 does not.
fn names_and_pinned(ext: &Path, fat: &Path) -> R {
    let m = Mounts::read().map_err(|e| e.to_string())?;
    for dir in [ext, fat] {
        io(std::fs::create_dir(dir.join("neuer ordner")), "neuer ordner")?;
    }
    let free = |dir: &Path| bitsfiles::free_name(dir, "Neuer Ordner", &m).map_err(|e| e.to_string());
    let (on_ext, on_fat) = (free(ext)?, free(fat)?);
    need(on_ext == "Neuer Ordner" && on_fat == "Neuer Ordner (2)", &format!("a new folder's name: {on_ext:?} on ext4, {on_fat:?} on FAT"))?;
    for dir in [ext, fat] {
        io(std::fs::remove_dir(dir.join("neuer ordner")), "neuer ordner")?;
    }
    need(bitsfiles::pinned(ext).is_empty(), "without the folders nothing is pinned")?;
    io(std::fs::create_dir(ext.join("Downloads")), "Downloads")?;
    let p = bitsfiles::pinned(ext);
    need(p.len() == 1 && p[0].name == "Downloads" && p[0].path == ext.join("Downloads"), &format!("Downloads is pinned once it is there: {p:?}"))?;
    io(std::fs::remove_dir(ext.join("Downloads")), "Downloads")?;
    // The person's home: the kernel made the six at the volume's mount, and they are the person's.
    let home = ext.parent().ok_or("the folder has no home above it")?;
    let p = bitsfiles::pinned(home);
    let shown: Vec<&str> = p.iter().map(|x| x.name).collect();
    need(shown == ["Desktop", "Downloads", "Dokumente", "Bilder", "Musik", "Videos"], &format!("the six folders of {} are pinned in the draft's order: {shown:?}", home.display()))?;
    for x in &p {
        let f = x.path.join(".fv-probe");
        io(std::fs::write(&f, "p"), &format!("write in {}", x.path.display()))?;
        io(std::fs::remove_file(&f), "remove the probe")?;
    }
    need(true, "the person writes in each of them")
}

/// A delete in /tmp (tmpfs: no Papierkorb) deletes nothing and names the file for the question; the delete for
/// good after the yes removes it.
fn forever_in_tmp() -> R {
    let d = PathBuf::from(format!("/tmp/fv-forever-{}", std::process::id()));
    put(&d.join("weg.txt"), "w")?;
    let f = d.join("weg.txt");
    let m = Mounts::read().map_err(|e| e.to_string())?;
    let fs = m.fs_of(&d).map_err(|e| e.to_string())?;
    need(!fs.has_trash(), &format!("/tmp keeps no Papierkorb ({})", fs.fstype))?;
    let o = start(Op::Delete { paths: vec![f.clone()] })?.wait();
    need(matches!(&o.end, End::Failed(e) if matches!(e.kind, Kind::NoTrash(_))) && o.report.forever == [f.clone()] && f.exists(), &format!("a delete there deletes nothing and asks: {:?} {:?}", o.end, o.report.forever))?;
    ended(&start(Op::DeleteForever { paths: vec![f.clone()] })?.wait(), "the delete for good after the yes")?;
    need(!f.exists(), "after the yes it is gone")?;
    io(std::fs::remove_dir(&d), "the folder in /tmp")
}

/// A copy into its own folder on FAT in a Windows room is named as Explorer names it.
fn kopie_on_fat(fat: &Path) -> R {
    let o = start(Op::Copy { room: RoomKind::Windows, sources: vec![fat.join("Hafen.jpg")], to: fat.to_path_buf() })?.wait();
    ended(&o, "the copy into its own folder")?;
    let copy = fat.join("Hafen - Kopie.jpg");
    need(o.report.made == [copy.clone()] && io(std::fs::read_to_string(&copy), "read")? == "klein", &format!("it is \"Hafen - Kopie.jpg\": {:?}", o.report.made))?;
    io(std::fs::remove_file(&copy), "the copy")
}

/// The remover with a chat, as the assistant's `loeschen` calls it: the kernel's record names rm and the chat, and
/// entry_of finds the entry.
fn removal_with_a_chat(ext: &Path, point: &Path) -> R {
    let f = ext.join("vom-assistenten.txt");
    put(&f, "a")?;
    let pid = papierkorb::remove(&f, Some("fv-chat")).map_err(|r| format!("the remover with a chat: {r:?}"))?;
    let found = papierkorb::entry_of(point, pid, &f);
    need(found.unreadable.is_empty(), &format!("every entry reads: {:?}", found.unreadable))?;
    let e = found.entry.ok_or("no entry for the remover with a chat")?;
    let rec = io(std::fs::read_to_string(e.dir.join("record.json")), "record.json")?;
    need(!f.exists() && rec.contains("\"command\":\"rm\"") && rec.contains("\"chat\":\"fv-chat\""), &format!("the entry's record names rm and the chat: {rec}"))
}
