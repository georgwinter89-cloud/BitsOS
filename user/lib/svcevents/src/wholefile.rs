//! A service's small state file written whole (fritzd's fritz.state): `<file>.new`, fsync, rename over the file,
//! fsync of the folder, so a crash or a power cut leaves the old file or the new one, never a part of either.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Writes `data` as the whole of `path` with `mode` (the folder must exist).
pub fn write(path: &Path, data: &[u8], mode: u32) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".new");
    let tmp = PathBuf::from(tmp);
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(&tmp).map_err(|e| err(&tmp, e))?;
    f.write_all(data).map_err(|e| err(&tmp, e))?;
    f.sync_all().map_err(|e| err(&tmp, e))?;
    drop(f);
    fs::rename(&tmp, path).map_err(|e| err(path, e))?;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    File::open(dir).and_then(|d| d.sync_all()).map_err(|e| err(dir, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// The file holds exactly the new bytes with the mode asked for, and no `.new` is left beside it; a folder that
    /// is not there is the error, not a silent success.
    #[test]
    fn the_whole_file_replaces_the_old_one() {
        let d = std::env::temp_dir().join(format!("svcevents-wholefile-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let p = d.join("state");
        fs::write(&p, "a much longer old content\n").unwrap();
        write(&p, b"new\n", 0o600).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"new\n");
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!d.join("state.new").exists());
        assert!(write(&d.join("gone/state"), b"x", 0o600).unwrap_err().contains("gone/state.new"));
        fs::remove_dir_all(&d).unwrap();
    }
}
