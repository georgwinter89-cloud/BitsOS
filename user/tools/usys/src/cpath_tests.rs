//! A path or name with a NUL inside never reaches the kernel: EINVAL, and nothing on disk or in the process changes.
use super::*;
use std::os::unix::fs::PermissionsExt;

const AT_FDCWD: isize = -100;
const AT_EMPTY_PATH: usize = 0x1000;

fn scratch(name: &str) -> String {
    let d = std::env::temp_dir().join(format!("usys-nul-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.to_str().unwrap().to_string()
}

#[test]
fn a_nul_is_refused_before_the_call() {
    assert_eq!(cpath("a\0b"), Err(EINVAL));
    assert_eq!(cpath("a").unwrap().as_bytes_with_nul(), b"a\0");
    assert_eq!(open("a\0b", 0, 0), Err(EINVAL));
    assert_eq!(openat(AT_FDCWD, "a\0b", 0, 0), Err(EINVAL));
    // These take an empty name, which the NUL used to turn into.
    assert_eq!(memfd_create("a\0b", 0), Err(EINVAL));
    assert_eq!(newfstatat(AT_FDCWD, "\0", AT_EMPTY_PATH).err(), Some(EINVAL));
    assert_eq!(mount("x", "y\0z", "tmpfs", 0, None), Err(EINVAL));
    assert_eq!(mount("x", "/usys-nul-gibt-es-nicht", "tmpfs", 0, Some("size=1\0")), Err(EINVAL));
    assert_eq!(pivot_root("/\0", "/"), Err(EINVAL));
    assert_eq!(umount2("/\0x", 0), Err(EINVAL));
    for r in [stat("/\0").err(), lstat("/\0").err(), statfs("/\0").err(), statfs_blocks("/\0").err()] {
        assert_eq!(r, Some(EINVAL));
    }
    assert_eq!(readlink("/proc/self/exe\0", &mut [0u8; 64]), Err(EINVAL));
}

#[test]
fn the_thread_keeps_its_name() {
    let t = std::thread::spawn(|| {
        prctl_set_name("usys-name").unwrap();
        let r = prctl_set_name("a\0b");
        (r, prctl_get_name().unwrap())
    });
    let (r, name) = t.join().unwrap();
    assert_eq!(r, Err(EINVAL));
    assert!(name.starts_with(b"usys-name"), "{:?}", String::from_utf8_lossy(&name));
}

#[test]
fn the_file_before_the_nul_is_untouched() {
    let d = scratch("files");
    let a = format!("{d}/a");
    std::fs::write(&a, "bleibt").unwrap();
    let before = std::fs::metadata(&a).unwrap();
    assert_eq!(unlink(&format!("{a}\0b")), Err(EINVAL));
    assert_eq!(unlinkat(AT_FDCWD, &format!("{a}\0"), 0), Err(EINVAL));
    assert_eq!(rename(&format!("{a}\0x"), &format!("{d}/c")), Err(EINVAL));
    assert_eq!(rename(&a, &format!("{d}/c\0")), Err(EINVAL));
    assert_eq!(renameat2(AT_FDCWD, &a, AT_FDCWD, &format!("{d}/c\0"), 0), Err(EINVAL));
    assert_eq!(link(&a, &format!("{d}/c\0")), Err(EINVAL));
    assert_eq!(symlink(&format!("{a}\0"), &format!("{d}/c")), Err(EINVAL));
    assert_eq!(truncate(&format!("{a}\0"), 0), Err(EINVAL));
    assert_eq!(chmod(&format!("{a}\0"), 0o777), Err(EINVAL));
    assert_eq!(mkdir(&format!("{d}/e\0f"), 0o755), Err(EINVAL));
    assert_eq!(mkdirat(AT_FDCWD, &format!("{d}/e\0"), 0o755), Err(EINVAL));
    assert_eq!(utimensat(AT_FDCWD, Some(&format!("{a}\0")), Some([(1, 0), (1, 0)]), 0), Err(EINVAL));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "bleibt");
    let after = std::fs::metadata(&a).unwrap();
    assert_eq!((after.modified().unwrap(), after.permissions().mode(), after.len()), (before.modified().unwrap(), before.permissions().mode(), 6));
    let left: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["a"]);
    // Everyday: a plain path works, a missing one is still "not there".
    assert!(stat(&a).is_ok_and(|s| s.size == 6));
    assert_eq!(stat(&format!("{d}/gibt-es-nicht")).err(), Some(Errno(2)));
    let fd = open(&a, 0, 0).unwrap();
    let _ = close(fd);
    let _ = std::fs::remove_dir_all(&d);
}
