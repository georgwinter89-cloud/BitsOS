//! A service's Unix socket file (atspid's and portald's buses and sockets): one left over from an earlier run goes,
//! one that answers belongs to a running copy; at the end of a run its file goes, and a failure to remove it is said.

use crate::{Events, Level, q};
use std::io::ErrorKind;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::Path;

/// A socket's folder made when it is not there, the user's alone (0700); one that is there keeps its mode.
pub fn private_dir(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("making the folder {}: {e}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("the mode of {}: {e}", dir.display()))
}

/// Clears a socket file nobody answers on; Err when one answers (`who` names the program in the line), when
/// the path is no socket (a file or a link there is not this service's to remove) or cannot be looked at.
pub fn clear_stale(path: &Path, who: &str) -> Result<(), String> {
    let kind = match path.symlink_metadata() {
        Ok(m) => m.file_type(),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("looking at {}: {e}", path.display())),
    };
    if !kind.is_socket() {
        return Err(format!("{} is no socket: {who} leaves it there", path.display()));
    }
    if UnixStream::connect(path).is_ok() {
        return Err(format!("{} answers already: another {who} runs", path.display()));
    }
    std::fs::remove_file(path).map_err(|e| format!("removing a stale socket {}: {e}", path.display()))
}

/// Removes a file: one that is not there is fine.
pub fn remove_if_there(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// A socket file of this run removed at its end; anything but "not there" is the event `socket.left`.
pub fn remove(ev: &Events, path: &Path) {
    if let Err(e) = remove_if_there(path) {
        ev.emit(Level::Warn, "socket.left", &format!("path={} error={}", q(&path.to_string_lossy()), q(&e.to_string())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// A socket nobody listens on is cleared, one that answers is left and named, and removing a gone file is fine.
    #[test]
    fn a_dead_socket_goes_and_a_live_one_stays() {
        let d = std::env::temp_dir().join(format!("svcevents-sockfile-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("s");
        drop(UnixListener::bind(&p).unwrap());
        assert!(clear_stale(&p, "x").is_ok() && !p.exists(), "a socket nobody listens on is removed");
        let l = UnixListener::bind(&p).unwrap();
        let e = clear_stale(&p, "portald").unwrap_err();
        assert!(e.contains("another portald runs") && p.exists(), "{e}");
        drop(l);
        remove_if_there(&p).unwrap();
        remove_if_there(&p).expect("a file that is gone already is fine");
        std::fs::remove_dir(&d).unwrap();
    }

    /// A plain file or a link at the socket's path is no stale socket: it stays and the line names it.
    #[test]
    fn a_file_or_link_in_the_sockets_place_stays() {
        let d = std::env::temp_dir().join(format!("svcevents-notsock-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let file = d.join("bus");
        std::fs::write(&file, b"x").unwrap();
        let e = clear_stale(&file, "portald").unwrap_err();
        assert!(e.contains("is no socket") && file.exists(), "{e}");
        let link = d.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let e = clear_stale(&link, "atspid").unwrap_err();
        assert!(e.contains("is no socket") && link.symlink_metadata().is_ok() && file.exists(), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A new folder is 0700 with its parents made too; one that is there keeps its mode.
    #[test]
    fn a_new_folder_is_the_users_alone() {
        let d = std::env::temp_dir().join(format!("svcevents-private-{}", std::process::id()));
        let inner = d.join("a/b");
        private_dir(&inner).unwrap();
        assert_eq!(std::fs::metadata(&inner).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o750)).unwrap();
        private_dir(&inner).unwrap();
        assert_eq!(std::fs::metadata(&inner).unwrap().permissions().mode() & 0o777, 0o750, "a given folder keeps its mode");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
