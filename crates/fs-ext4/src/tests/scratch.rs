//! Where the tests' scratch directories live, and the sweep of those a killed test process left behind.

use std::format;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::string::{String, ToString};

/// tmpfs: mkfs.ext4 and e2fsck fsync each image they write, which on a disk is most of a cut test's time; the
/// images and the checks are the same. One tree per user and pid namespace: a process id names a process only in
/// its own namespace, and /proc may hide other users' processes (hidepid), so the sweep could not see them alive.
pub fn base() -> PathBuf {
    static SWEPT: std::sync::Once = std::sync::Once::new();
    assert!(Path::new("/dev/shm").is_dir(), "/dev/shm is missing on this host: the fs-ext4 tests keep their images there");
    let ns = std::fs::read_link("/proc/self/ns/pid").unwrap_or_else(|e| panic!("/proc/self/ns/pid: {e}"));
    let ns: String = ns.to_string_lossy().chars().filter(char::is_ascii_digit).collect();
    let uid = std::fs::metadata("/proc/self").unwrap_or_else(|e| panic!("/proc/self: {e}")).uid();
    let base = Path::new("/dev/shm").join(format!("fs-ext4-tests-{uid}")).join(ns);
    SWEPT.call_once(|| sweep(&base));
    base
}

/// This process in folder names, `<pid>-<start time>`: a later process may get the same id, never the same pair.
pub fn me() -> &'static str {
    static ME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ME.get_or_init(|| {
        let pid = std::process::id().to_string();
        let start = start_of(&pid).unwrap_or_else(|| panic!("/proc/{pid}/stat of this very process is missing"));
        format!("{pid}-{start}")
    })
}

/// A process's start time (field 22 of /proc/<pid>/stat), None when no process has this id.
fn start_of(pid: &str) -> Option<u64> {
    let stat = match std::fs::read_to_string(Path::new("/proc").join(pid).join("stat")) {
        Ok(s) => s,
        // ESRCH: the process ended while its stat was read.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(3) => return None,
        Err(e) => panic!("/proc/{pid}/stat: {e}"),
    };
    // The command name (field 2) may hold spaces and parentheses; the fields after its last `)` start at field 3.
    let after = stat.rsplit_once(')').map(|(_, a)| a).unwrap_or_else(|| panic!("/proc/{pid}/stat: {stat}"));
    let field = after.split_whitespace().nth(22 - 3).unwrap_or_else(|| panic!("/proc/{pid}/stat: {stat}"));
    Some(field.parse().unwrap_or_else(|e| panic!("/proc/{pid}/stat start time {field}: {e}")))
}

/// The process a folder name starts with: `<pid>-<start time>`, then anything.
fn key(name: &str) -> Option<(&str, u64)> {
    let (pid, rest) = name.split_once('-')?;
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    Some((pid, rest[..digits].parse().ok()?))
}

/// Removes the folders of test processes that are gone (killed, so their `Scratch` never dropped), so a stopped
/// run does not keep its images in memory. A folder whose name is no process's stays.
pub fn sweep(base: &Path) {
    let rd = match std::fs::read_dir(base) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => panic!("{}: {e}", base.display()),
    };
    for e in rd {
        let e = e.unwrap_or_else(|err| panic!("{}: {err}", base.display()));
        let name = e.file_name().to_string_lossy().into_owned();
        let Some((pid, start)) = key(&name) else { continue };
        if start_of(pid) == Some(start) {
            continue;
        }
        // Claimed by a rename first: another test process may sweep at the same time, and the claim's name is this
        // process's, so a sweep cut short here is finished by the next one.
        let claim = base.join(format!("{}.claim.{name}", me()));
        match std::fs::rename(e.path(), &claim) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => panic!("a dead run's scratch {}: {err}", e.path().display()),
        }
        std::fs::remove_dir_all(&claim).unwrap_or_else(|err| panic!("a dead run's scratch {}: {err}", claim.display()));
    }
}

/// The sweep removes the scratch of a process that is gone (also one whose id was reused) and keeps a live one's.
#[test]
fn a_dead_runs_scratch_goes_and_a_live_ones_stays() {
    let s = super::util::Scratch::new();
    let b = s.path("sweep");
    // Process ids stay below pid_max, so that id never runs.
    let max = std::fs::read_to_string("/proc/sys/kernel/pid_max").unwrap();
    let max = max.trim();
    let (pid, start) = key(me()).unwrap();
    // Gone: an id no process has, this process's id with another start time (a reused id), a cut-short claim.
    let gone = [format!("{max}-1-0"), format!("{pid}-{}-0", start + 1), format!("{max}-1.claim.{max}-2-0")];
    let stay = [format!("{}-7", me()), String::from("notes")];
    for n in gone.iter().chain(&stay) {
        std::fs::create_dir_all(b.join(n)).unwrap();
        std::fs::write(b.join(n).join("mk.img"), b"image").unwrap();
    }
    sweep(&b);
    for n in &gone {
        assert!(!b.join(n).exists(), "{n}: a dead process's scratch stays");
    }
    for n in &stay {
        assert!(b.join(n).join("mk.img").is_file(), "{n}: swept although no dead process's");
    }
    let left: std::vec::Vec<String> = std::fs::read_dir(&b).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left.len(), stay.len(), "no claim stays: {left:?}");
}
