//! PK-F: a package file Georg opened, planned and installed through the service. The file is read with the
//! asking process's rights, never root's (a reader cannot make the service open a file it could not open
//! itself): as root the service starts itself as that uid (`bitspkgd read-file PATH`), which says the file's
//! size, then sends its bytes. A plan that may run reads them into a copy of its own under `/data/bitspkg/files`
//! (bitspkg's `take_copy`: refused before a byte is written when the volume has no room); `do` installs that copy
//! after checking it still has the planned sum. A reader's plan reads the same bytes and keeps nothing. A copy
//! goes after its install (done or refused) and, unused, once no plan or run can use it any more.

use crate::Ctx;
use bitspkg::fsx;
use bitspkg::kind::{Kind, Refusal};
use bitspkg::repo::localpkg::{self, Facts};
use settingsd::json::Json;
use std::io::{Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// The exit status of `read-file` whose reader stopped reading (its pipe closed): the service's own verdict on the
/// read stands, not the child's.
pub const READER_GONE: i32 = 3;

/// The planned file: the service's copy and its sha256.
#[derive(Clone, Debug, PartialEq)]
pub struct FilePlan {
    pub copy: PathBuf,
    pub sha256: String,
    /// The file's name as Georg saw it (the report and the reader's check name it).
    pub filename: String,
}

/// The file at `src` as the process `uid` reads it: what it is (`Facts`), and with `keep` (a peer that may run
/// the plan) the service's copy of it. `say` gets the progress lines (false: nobody waits, the read stops).
pub fn take(cx: &Ctx, uid: Option<u32>, src: &str, keep: bool, say: Box<dyn Fn(Json) -> bool>) -> Result<(Option<FilePlan>, Facts), Refusal> {
    let path = Path::new(src);
    let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
    if !path.is_absolute() || !localpkg::is_package_file(&filename) {
        return Err(Refusal::new(Kind::Package, format!("{src}: kein voller Pfad einer Paketdatei (…{})", localpkg::SUFFIX)));
    }
    let uid = uid.ok_or_else(|| Refusal::new(Kind::Policy, "kein Gegenüber (SO_PEERCRED): eine Datei wird nur mit den Rechten des Fragenden gelesen"))?;
    let room = localpkg::unpack_room(&cx.store()).map_err(|e| Refusal::new(Kind::Unreadable, e))?;
    let unreadable = |e: String| Refusal::new(Kind::Unreadable, format!("{filename}: nicht lesbar ({e})"));
    let Reader { r, size, child } = read_as(uid, path).map_err(unreadable)?;
    let tick: Box<dyn FnMut(u64) -> bool> = Box::new(move |n| say(Json::obj().with("progress", "file").with("done_bytes", n).with("total_bytes", size)));
    let got = if keep {
        let d = localpkg::copies_dir(&cx.root);
        sweep(&d);
        localpkg::take_copy(r, size, &filename, &d, room, tick).map(|(c, f)| (Some(c), f))
    } else {
        localpkg::take(r, size, &filename, None, room, tick).map(|f| (None, f))
    };
    match (child_verdict(child, got.is_ok()), got) {
        (Ok(()), Ok((copy, facts))) => Ok((copy.map(|copy| FilePlan { copy, sha256: facts.sha256.clone(), filename }), facts)),
        (Ok(()), Err(e)) => Err(e),
        (Err(why), got) => {
            if let Ok((Some(c), _)) = got {
                localpkg::drop_copy(&c);
            }
            Err(unreadable(why))
        }
    }
}

/// The copy read again for `do`: refused when it is gone or no longer has the planned sum.
pub fn again(cx: &Ctx, f: &FilePlan) -> Result<Facts, Refusal> {
    let room = localpkg::unpack_room(&cx.store()).map_err(|e| Refusal::new(Kind::Unreadable, e))?;
    let facts = localpkg::inspect(&f.copy, &f.filename, room)?;
    if facts.sha256 != f.sha256 {
        return Err(Refusal::new(Kind::Package, format!("{}: die Kopie hat nicht mehr die geplante Prüfsumme; bitte neu planen", f.filename)));
    }
    Ok(facts)
}

/// Copies no plan or run can use any more go: older than a plan lives and its run's longest wait (a run reads its
/// copy only after its downloads; `bitspkg install FILE` keeps its copy here for its run too). What cannot be
/// listed or aged is said.
fn sweep(d: &Path) {
    let rd = match std::fs::read_dir(d) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => return fsx::io_event("pkg.file.sweep_unreadable", d, &e),
    };
    for e in fsx::entries(rd, d, "pkg.file.sweep_unreadable") {
        match e.metadata().and_then(|m| m.modified()) {
            Ok(t) => {
                // A time ahead of the clock is no age yet.
                if t.elapsed().is_ok_and(|age| age > crate::plans::TTL + crate::ops::DO_DEADLINE) {
                    localpkg::drop_copy(&e.path());
                }
            }
            Err(x) => fsx::io_event("pkg.file.sweep_unreadable", &e.path(), &x),
        }
    }
}

/// The bytes of a file as the asker reads them, and the size said before the first byte.
struct Reader {
    r: Box<dyn Read>,
    size: u64,
    child: Option<Child>,
}

/// The reading child's verdict after the read: one that failed by itself (it could not open or read the file)
/// names the cause; one this service ended, or that saw its pipe closed, because the read stopped here does not.
fn child_verdict(child: Option<Child>, read_ok: bool) -> Result<(), String> {
    let Some(mut c) = child else { return Ok(()) };
    if !read_ok && let Err(e) = c.kill() {
        crate::event("pkg.file.reader_kill", &[("reason", &e.to_string())]);
    }
    let o = c.wait_with_output().map_err(|e| format!("bitspkgd read-file: {e}"))?;
    match (o.status.code(), o.status.signal()) {
        (Some(0), _) => Ok(()),
        (Some(READER_GONE), _) | (None, Some(_)) if !read_ok => Ok(()),
        _ if !o.stderr.is_empty() => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        _ => Err(format!("bitspkgd read-file endete mit {}", o.status)),
    }
}

fn read_as(uid: u32, path: &Path) -> Result<Reader, String> {
    let me = usys::geteuid().map_err(|e| format!("geteuid: {e}"))? as u32;
    if me == uid {
        let f = fsx::open_regular(path)?;
        let size = f.metadata().map_err(|e| fsx::err(path, e))?.len();
        return Ok(Reader { r: Box::new(f), size, child: None });
    }
    if me != 0 {
        return Err(format!("dieser Dienst (uid {me}) kann nicht als uid {uid} lesen"));
    }
    let exe = std::env::current_exe().map_err(|e| format!("eigenes Programm: {e}"))?;
    let mut c = Command::new(exe);
    // The peer's credentials carry no group; init's passwd gives every user the group of its own number.
    c.arg("read-file").arg(path).uid(uid).gid(uid).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("bitspkgd read-file startet nicht: {e}"))?;
    let mut out = child.stdout.take().ok_or("bitspkgd read-file: keine Ausgabe")?;
    let mut head = [0u8; 8];
    if let Err(e) = out.read_exact(&mut head) {
        drop(out);
        // It could not open the file: its own words.
        return Err(match child.wait_with_output() {
            Ok(o) if !o.stderr.is_empty() => String::from_utf8_lossy(&o.stderr).trim().to_string(),
            Ok(o) => format!("bitspkgd read-file endete mit {} ({e})", o.status),
            Err(w) => format!("bitspkgd read-file: {w}"),
        });
    }
    Ok(Reader { r: Box::new(out), size: u64::from_le_bytes(head), child: Some(child) })
}

/// `bitspkgd read-file PATH`: the file's size (8 bytes, little endian), then exactly that many of its bytes, with
/// the rights this process has; a file that grew meanwhile is refused. Err: (exit status, why).
pub fn read_file(path: &Path) -> Result<(), (i32, String)> {
    let f = fsx::open_regular(path).map_err(|e| (1, e))?;
    let size = f.metadata().map_err(|e| (1, fsx::err(path, e)))?.len();
    let mut out = std::io::stdout().lock();
    let gone = |e: std::io::Error| if e.kind() == std::io::ErrorKind::BrokenPipe { (READER_GONE, e.to_string()) } else { (1, e.to_string()) };
    out.write_all(&size.to_le_bytes()).map_err(gone)?;
    let mut f = f.take(size.saturating_add(1));
    let mut buf = vec![0u8; 64 << 10];
    let mut n = 0u64;
    loop {
        let k = match f.read(&mut buf) {
            Ok(0) => return out.flush().map_err(gone),
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err((1, fsx::err(path, e))),
        };
        n += k as u64;
        if n > size {
            return Err((1, fsx::err(path, "die Datei wuchs beim Lesen")));
        }
        out.write_all(&buf[..k]).map_err(gone)?;
    }
}

/// What the page shows of the file before Georg's click.
pub fn facts_json(f: &Facts) -> Json {
    let s = |v: &str| Json::Str(v.to_string());
    let launchers: Vec<Json> = f
        .launchers
        .iter()
        .map(|l| Json::obj().with("file", l.file.as_str()).with("name", l.name.as_str()).with("exec", l.exec.as_str()).with("window", l.window.as_str()).with("serve", Json::Arr(l.serve.iter().map(|x| s(x)).collect())))
        .collect();
    Json::obj()
        .with("name", f.info.name.as_str())
        .with("version", f.info.version.as_str())
        .with("desc", f.info.desc.as_str())
        .with("filename", f.filename.as_str())
        .with("bytes", f.bytes)
        .with("isize", f.info.size)
        .with("sha256", f.sha256.as_str())
        .with("packager", f.info.packager.as_str())
        .with("depends", Json::Arr(f.info.depends.iter().map(|d| s(d)).collect()))
        .with("commands", Json::Arr(f.commands.iter().map(|c| s(c)).collect()))
        .with("launchers", Json::Arr(launchers))
        .with("notes", Json::Arr(f.notes.iter().map(|n| s(n)).collect()))
        .with("origin", "nicht aus den Arch-Quellen: keine Signatur prüft diese Datei; installiert wird nur auf deinen Klick")
}
