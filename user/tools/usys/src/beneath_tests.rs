//! The walk below a held folder, on the host's own file system as the normal user.
use super::*;
use std::os::unix::fs::symlink;
use std::os::fd::FromRawFd;
use std::path::PathBuf;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("usys-beneath-{name}-{}", std::process::id()));
    if d.exists() {
        std::fs::remove_dir_all(&d).unwrap();
    }
    std::fs::create_dir_all(d.join("a/b")).unwrap();
    std::fs::write(d.join("a/b/f"), b"inside").unwrap();
    d
}

/// openat2(2) with RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS on the host's own kernel (V2's has none): what `walk`
/// must answer.
fn openat2_beneath(dir: BorrowedFd, rel: &str, flags: usize) -> SysResult<OwnedFd> {
    const OPENAT2: usize = 437;
    const RESOLVE_NO_SYMLINKS: u64 = 0x04;
    const RESOLVE_BENEATH: u64 = 0x08;
    let p = crate::cpath(rel)?;
    let how: [u64; 3] = [(flags | O_CLOEXEC) as u64, 0, RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS];
    // SAFETY: the kernel reads p and the 24-byte struct open_how `how`, both alive for the call.
    let fd = ret(unsafe { raw(OPENAT2, [dir.as_raw_fd() as usize, p.as_ptr() as usize, how.as_ptr() as usize, 24, 0, 0]) })?;
    // SAFETY: the kernel just returned this descriptor; nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// Every answer of `walk` is the kernel's openat2 answer for the same path: links on the way or at the end, `..`
/// inside and out, `.`, an empty or absolute path, a trailing slash, doubled slashes; for a plain read and for a
/// folder. Where both open something, it is the same file.
#[test]
fn walk_answers_as_openat2_does() {
    let d = scratch("openat2");
    let outside = d.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("f"), b"outside").unwrap();
    symlink(&outside, d.join("a/mid")).unwrap();
    symlink(outside.join("f"), d.join("a/b/last")).unwrap();
    let top = dir(d.join("a")).unwrap();
    let ino = |f: &OwnedFd| crate::fstat(f.as_raw_fd() as usize).unwrap().ino;
    let paths = [
        "b/f", "mid/f", "b/last", "mid", "b/../../outside/f", "./b/f", "", "/b/f", "b/f/", "b/../b/f", ".", "./", "b", "b/", "b/..",
        "..", "b//f", "b/./f", "b/f/x", "gone", "gone/f",
    ];
    for flags in [O_PLAIN, O_RDONLY | O_DIRECTORY] {
        for rel in paths {
            let (ours, linux) = (walk(top.as_fd(), rel, flags), openat2_beneath(top.as_fd(), rel, flags));
            match (&ours, &linux) {
                (Ok(a), Ok(b)) => assert_eq!(ino(a), ino(b), "{rel:?} {flags:o}: another file"),
                _ => assert_eq!(ours.as_ref().err(), linux.as_ref().err(), "{rel:?} {flags:o}"),
            }
        }
    }
    let mut s = String::new();
    std::io::Read::read_to_string(&mut std::fs::File::from(walk(top.as_fd(), "b/f", O_PLAIN).unwrap()), &mut s).unwrap();
    assert_eq!(s, "inside");
    assert_eq!(walk(top.as_fd(), "mid/f", O_PLAIN).err(), Some(ELOOP), "a link in a middle folder");
    assert_eq!(walk(top.as_fd(), "b/last", O_PLAIN).err(), Some(ELOOP), "a link as the last name");
    assert_eq!(walk(top.as_fd(), "b/../../outside/f", O_PLAIN).err(), Some(EXDEV));
    assert!(dir(d.join("a/mid")).is_err(), "the held folder itself is not taken through a link");
    assert_eq!(at(top.as_fd(), OsStr::new("b/f"), O_PLAIN).err(), Some(crate::EINVAL), "at takes one name");
    assert_eq!(at(top.as_fd(), OsStr::new(""), O_PLAIN).err(), Some(ENOENT));
    std::fs::remove_dir_all(&d).unwrap();
}

/// The listing and the look at one name: links are seen as links, the held descriptor can list again.
#[test]
fn names_and_look() {
    let d = scratch("names");
    symlink("/etc", d.join("a/l")).unwrap();
    let top = dir(d.join("a")).unwrap();
    let mut n = names(top.as_fd()).unwrap();
    n.sort();
    assert_eq!(n, vec![OsString::from("b"), OsString::from("l")]);
    assert_eq!(names(top.as_fd()).unwrap().len(), 2, "a second listing sees the same");
    assert_eq!(look(top.as_fd(), OsStr::new("l")).unwrap().file_type(), "symlink");
    assert_eq!(look(top.as_fd(), OsStr::new("b")).unwrap().file_type(), "directory");
    assert_eq!(look(top.as_fd(), OsStr::new("..")).err(), Some(EXDEV));
    std::fs::remove_dir_all(&d).unwrap();
}
