//! The person's session bus: busd on a socket that becomes reachable only once portald owns the portal's name.
//! The socket is bound under a temporary name beside its place (one name for every run, so a run that was killed
//! before the rename leaves nothing that the next run does not clear) and renamed to its place after the name is
//! owned (rename(2) is atomic), so no program can connect earlier and take the name first.

use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A bus listening at its temporary name, to be put in place with `publish`.
pub struct Own {
    pub bus: busd::bus::Bus,
    pub temp: PathBuf,
    pub path: PathBuf,
}

impl Own {
    /// Binds the bus for `path` (its folder made 0700 when it is not there), owned by this process's user.
    pub async fn bind(path: &Path) -> Result<Own, String> {
        let dir = path.parent().ok_or_else(|| format!("{} has no folder", path.display()))?;
        svcevents::sockfile::private_dir(dir)?;
        svcevents::sockfile::clear_stale(path, "portald")?;
        let name = path.file_name().ok_or_else(|| format!("{} names no file", path.display()))?;
        let temp = dir.join(format!(".{}.new", name.to_string_lossy()));
        svcevents::sockfile::clear_stale(&temp, "portald")?;
        let l = UnixListener::bind(&temp).map_err(|e| format!("binding the bus socket: {e}"))?;
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("bus socket mode: {e}"))?;
        let mut bus = busd::bus::Bus::for_listener(OwnedFd::from(l)).await.map_err(|e| format!("starting the bus: {e}"))?;
        let uid = rustix::process::getuid().as_raw();
        bus.set_policy(Arc::new(crate::policy::for_uid(uid)?)).await;
        Ok(Own { bus, temp, path: path.to_path_buf() })
    }
}

/// Puts the bus socket bound at `temp` in its place: from here on programs reach the bus.
pub fn publish(temp: &Path, path: &Path) -> Result<(), String> {
    std::fs::rename(temp, path).map_err(|e| format!("putting the bus at {}: {e}", path.display()))
}
