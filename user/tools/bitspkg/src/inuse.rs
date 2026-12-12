//! Whether a program is in use (`bitspkg clean NAME` empties its cache folders only when not): a process whose
//! working folder, program file or one of its open files lies in the program's folders, read the way fuser(1)
//! reads it (linux-7.3.1/fs/proc/base.c proc_cwd_link and proc_exe_link, fs/proc/fd.c proc_fd_link). Emptying
//! the caches of a running program pulls files from under it. A process that cannot be read stops the clean:
//! that it holds nothing would be a guess (wave 51).

use crate::fsx;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const PROC: &str = "/proc";

/// The first process holding something in `places` (its pid and the path it holds), or None.
pub fn holder(places: &[PathBuf]) -> Result<Option<(u32, String)>, String> {
    let mut real = Vec::new();
    for p in places {
        match fs::canonicalize(p) {
            Ok(c) => real.push(c),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(fsx::err(p, e)),
        }
    }
    if real.is_empty() {
        return Ok(None);
    }
    let me = std::process::id();
    let proc = Path::new(PROC);
    for e in fs::read_dir(proc).map_err(|e| fsx::err(proc, e))? {
        let e = e.map_err(|e| fsx::err(proc, e))?;
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if pid == me {
            continue;
        }
        if let Some(at) = held(&e.path(), &real)? {
            return Ok(Some((pid, at)));
        }
    }
    Ok(None)
}

/// What process `dir` (`/proc/<pid>`) holds in `real`; a process that ended meanwhile holds nothing.
fn held(dir: &Path, real: &[PathBuf]) -> Result<Option<String>, String> {
    let mut links = vec![dir.join("cwd"), dir.join("exe")];
    let fd = dir.join("fd");
    match fs::read_dir(&fd) {
        Ok(rd) => {
            for e in rd {
                match e {
                    Ok(e) => links.push(e.path()),
                    Err(e) if gone(&e) => return Ok(None),
                    Err(e) => return Err(unreadable(&fd, e)),
                }
            }
        }
        Err(e) if gone(&e) => return Ok(None),
        Err(e) => return Err(unreadable(&fd, e)),
    }
    for l in links {
        let t = match fs::read_link(&l) {
            Ok(t) => t,
            // A kernel thread has no program file, a closed descriptor is gone: nothing held there.
            Err(e) if gone(&e) => continue,
            Err(e) => return Err(unreadable(&l, e)),
        };
        if real.iter().any(|r| t.starts_with(r)) {
            return Ok(Some(t.to_string_lossy().into_owned()));
        }
    }
    Ok(None)
}

/// ENOENT and ESRCH: the process or the descriptor is gone.
fn gone(e: &std::io::Error) -> bool {
    e.kind() == ErrorKind::NotFound || e.raw_os_error() == Some(3)
}

fn unreadable(p: &Path, e: std::io::Error) -> String {
    format!("{}; ob dieser Prozess das Programm benutzt, lässt sich nicht sagen", fsx::err(p, e))
}
