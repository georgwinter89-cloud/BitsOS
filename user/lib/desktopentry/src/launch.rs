//! How BitsOS starts the program of a `.desktop` file: a package's through bitsrun in its own view (PK-3, D8), a
//! stick launcher through sh from the stick's bin folder (LO-1). `exe` is the caller's "is an executable file".

use crate::link::{resolve, view_link};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// bitsrun (PK-3): starts an installed program in its own view; every package entry goes through it.
pub const BITSRUN: &str = "/bin/bitsrun";

/// The tree a package generation's programs live in: `current/root` from format 2 on, else `current`.
pub fn package_root(current: &Path) -> PathBuf {
    if current.join("root").is_dir() { current.join("root") } else { current.to_path_buf() }
}

/// A program of a `.desktop` file inside the package's root: absolute paths under the root, bare names in its
/// usr/bin (as bitsrun's `--exec` takes them); bitsrun starts it in the view (`--exec` with its path there). The path
/// found is the one named, a link kept as a link (bitsrun takes one, the view follows it); only a first folder that
/// is one of the view's own links (`/bin/x`) is named by its target (`/usr/bin/x`), the folder bitsrun starts
/// programs from. `exe` judges where its links lead inside the root.
pub fn in_root(root: &Path, prog: &str, exe: &dyn Fn(&Path) -> bool) -> Result<PathBuf, String> {
    if prog.split('/').any(|c| c == "..") {
        return Err(format!("{prog} climbs out of the package"));
    }
    let rel = if let Some(abs) = prog.strip_prefix('/') {
        let abs = abs.trim_start_matches('/');
        let (first, rest) = abs.split_once('/').unwrap_or((abs, ""));
        match view_link(root, OsStr::new(first)).map_err(|e| e.why(prog))? {
            Some(t) if rest.is_empty() => t.to_string(),
            Some(t) => format!("{t}/{rest}"),
            None => abs.to_string(),
        }
    } else if prog.contains('/') {
        return Err(format!("{prog} is neither absolute nor a bare name"));
    } else {
        format!("usr/bin/{prog}")
    };
    match resolve(root, &rel) {
        Ok(real) if exe(&real) => Ok(root.join(rel)),
        Ok(_) => Err(format!("{prog} is no executable file in the package")),
        Err(e) => Err(e.why(prog)),
    }
}

/// What starts `exec` (an entry's arguments, the program first) of package `pkg` whose tree is `root`: bitsrun with
/// the program's path in its own view (there the tree is /usr and /opt, as the program's scripts and libraries
/// expect; CachyOS's brave starts /opt/brave-bin/brave, started directly it was not found). Err: the program is not
/// in the package.
pub fn package_argv(root: &Path, pkg: &str, exec: &[String], exe: &dyn Fn(&Path) -> bool) -> Result<Vec<String>, String> {
    let Some((prog, args)) = exec.split_first() else { return Err("Exec names no program".into()) };
    let found = in_root(root, prog, exe)?;
    let rel = found.strip_prefix(root).map_err(|_| format!("{} lies outside the package", found.display()))?;
    let mut argv = vec![BITSRUN.to_string(), "--exec".into(), format!("/{}", rel.to_string_lossy()), pkg.to_string()];
    argv.extend(args.iter().cloned());
    Ok(argv)
}

/// What starts `exec` of a stick launcher's `.desktop` file in `bin`: a launcher named without a path is started
/// through sh from the bin folder. Err: the launcher is not there.
pub fn stick_argv(bin: &Path, exec: &[String], exe: &dyn Fn(&Path) -> bool) -> Result<Vec<String>, String> {
    let Some((prog, args)) = exec.split_first() else { return Err("Exec names no program".into()) };
    let launcher = if prog.contains('/') { PathBuf::from(prog) } else { bin.join(prog) };
    if !exe(&launcher) {
        return Err(format!("its launcher {} is not there", launcher.display()));
    }
    let mut argv = vec!["/bin/sh".to_string(), launcher.to_string_lossy().into_owned()];
    argv.extend(args.iter().cloned());
    Ok(argv)
}
