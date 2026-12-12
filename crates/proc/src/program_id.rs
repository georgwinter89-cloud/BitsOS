//! PM-3: which program a process belongs to after execve (B2, PACKAGES.md section 8). A program file that lies in
//! a package version (`/apps/<name>/<version>/...` of the root view, reached through any bind of it: bitsrun's
//! `/usr` is one) gives the process that package's id from `/apps/<name>/id`. Only BitsOS's own programs
//! (`ProgramId::is_own`) and the package itself switch so: a foreign program that starts another package's file
//! keeps its own id, so it never takes the other package's rules. Every other file keeps the id the process had.
//! The kernel's own starts of a package's file (`spawn_with`: MCP's and the console's `run`) take the id the same
//! way. Whether MCP started the line is not the id: `Process::mcp` keeps that, whatever id the process takes.
//!
//! The package is found by the file's place, never by a name: the walk goes up the file's own directory entries
//! to the directory the root view's `/apps` shows (the same file system and the very entry), so a folder named
//! `apps` elsewhere names no package.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use policy::ProgramId;
use vfs::Path;

/// The id a process running `current` has after executing `file` (`path` names it in the log).
pub(crate) fn at_exec(path: &str, current: ProgramId, file: &Path) -> ProgramId {
    let Some(name) = package_of(file) else { return current };
    let id = match read_id(&name) {
        Ok(id) => id,
        Err(why) => {
            klog::event!(Warn, "proc", "exec.program_unknown", path = path, package = name.as_str(), why = why.as_str(); "a package's file without a readable id: the process keeps its program");
            return current;
        }
    };
    if id == current {
        return current;
    }
    if !current.is_own() {
        klog::event!(Info, "proc", "exec.program_kept", path = path, program = current.0, package = name.as_str(), package_id = id.0; "a program started another package's file: it keeps its own id and rules");
        return current;
    }
    klog::event!(Info, "proc", "exec.program", path = path, program = id.0, package = name.as_str(), was = current.0);
    id
}

/// The package whose version folder holds `file` (None: not below the root view's `/apps`).
fn package_of(file: &Path) -> Option<String> {
    let apps = vfs::root_ns().lookup_path(b"/apps", true).ok()?;
    if !Arc::ptr_eq(&apps.mnt.sb, &file.mnt.sb) {
        return None;
    }
    let mut d = file.dentry.clone();
    loop {
        let up = d.parent()?;
        if Arc::ptr_eq(&up, &apps.dentry) {
            let name = String::from_utf8(d.name()).ok()?;
            // `.store`, `.pkgs`, `.trash`: shared content, no package of their own.
            return (!name.starts_with('.')).then_some(name);
        }
        d = up;
    }
}

fn read_id(name: &str) -> Result<ProgramId, String> {
    let bytes = vfs::root_ns().read_file(&format!("/apps/{name}/id"), 32).map_err(|e| format!("errno {e}"))?;
    let text = core::str::from_utf8(&bytes).map_err(|_| String::from("not text"))?;
    let id = text.trim().parse::<u32>().map_err(|_| format!("{:?} is no number", text.trim()))?;
    let id = ProgramId(id);
    if id.is_own() {
        return Err(format!("{} is one of BitsOS's own ids", id.0));
    }
    Ok(id)
}
