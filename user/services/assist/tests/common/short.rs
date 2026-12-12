//! A short private folder for the tests' Unix sockets. A socket address holds 107 bytes of path (sun_path), and
//! cargo's target folder in a worktree with a long path is longer than that already, so the sockets lie in
//! `$TMPDIR/ast-<pid>-<n>` (mode 0700, as Linux's own tests make theirs with mkdtemp) wherever the tree lies.
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

/// The bytes of path a socket address holds: sun_path less the closing NUL.
const SUN_PATH_MAX: usize = std::mem::size_of::<libc::sockaddr_un>() - std::mem::offset_of!(libc::sockaddr_un, sun_path) - 1;

pub struct ShortDir(PathBuf);

impl ShortDir {
    pub fn new() -> ShortDir {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("ast-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        match std::fs::remove_dir_all(&d) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("{}: {e}", d.display()),
            _ => {}
        }
        std::fs::create_dir(&d).unwrap_or_else(|e| panic!("{}: {e}", d.display()));
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        ShortDir(d)
    }

    /// A socket's path in the folder. A TMPDIR too long for it is said plainly here, not by an opaque bind error.
    pub fn join(&self, name: &str) -> PathBuf {
        let p = self.0.join(name);
        let n = p.as_os_str().len();
        assert!(n <= SUN_PATH_MAX, "{}: {n} bytes, a socket address holds {SUN_PATH_MAX}: TMPDIR is too long for the tests' sockets", p.display());
        p
    }
}

impl Drop for ShortDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("test socket folder {} left behind: {e}", self.0.display());
        }
    }
}
