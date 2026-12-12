//! A small state file written whole: the text goes into a file beside it under this process's own name, which is
//! renamed over it, so a reader never sees half a file and two processes writing the same file at once never
//! share the temporary one (the last rename wins, a line of the other may be lost, nothing is cut short). A
//! failed write leaves no temporary file behind.

use std::path::{Path, PathBuf};

/// The temporary file beside `p` for this process (`name.<pid>.tmp`).
pub fn tmp_of(p: &Path) -> PathBuf {
    let name = p.file_name().map_or_else(Default::default, |n| n.to_string_lossy().into_owned());
    p.with_file_name(format!("{name}.{}.tmp", std::process::id()))
}

/// `p`'s text now (a file that is not there is empty).
pub fn read(p: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        r => r,
    }
}

/// Writes `text` as `p`. When the write or the rename fails, the temporary file goes; when even that fails, the
/// error says so beside the first.
pub fn write(p: &Path, text: &str) -> std::io::Result<()> {
    let tmp = tmp_of(p);
    let Err(e) = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, p)) else { return Ok(()) };
    match std::fs::remove_file(&tmp) {
        Err(gone) if gone.kind() != std::io::ErrorKind::NotFound => Err(std::io::Error::new(e.kind(), format!("{e} ({} left: {gone})", tmp.display()))),
        _ => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file is written whole through a temporary file beside it; a failed write leaves nothing beside it.
    #[test]
    fn a_file_is_written_whole_and_a_failed_write_leaves_nothing_beside_it() {
        let dir = std::env::temp_dir().join(format!("swap-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.txt");
        assert_eq!(read(&p).unwrap(), "", "not there yet: empty");
        write(&p, "eins\n").unwrap();
        write(&p, "zwei\n").unwrap();
        assert_eq!(read(&p).unwrap(), "zwei\n");
        assert!(!tmp_of(&p).exists(), "renamed over it");
        assert_ne!(tmp_of(&p), tmp_of(&dir.join("b.txt")), "a temporary name per file");
        assert!(tmp_of(&p).to_string_lossy().ends_with(&format!("a.txt.{}.tmp", std::process::id())), "and per process");
        // A folder in the file's place: the rename fails, the temporary file goes.
        let q = dir.join("ordner");
        std::fs::create_dir_all(q.join("voll")).unwrap();
        assert!(write(&q, "x").is_err());
        assert!(!tmp_of(&q).exists(), "nothing left beside it");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
