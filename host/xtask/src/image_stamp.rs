//! Wave 59, speed-up 1's second step: a C program whose compile ran with the same command and the same inputs
//! before is not compiled again (the ABI-diff set's 113 programs took 11 to 15 s of every image). The compiler
//! and the linker name the files they read (`-MD -MF`, `--dependency-file`); the stamp beside the program keeps
//! the command, those files with their size and hash, the host's package versions (the compiler and its own
//! files), the compiler's search variables, the folder listings of the sources and include folders the command
//! names (a new header there can stand in for one of another folder) and the program's hash. Any difference, a
//! missing or changed program, or a compile that said anything (its words come again each time) compiles again.
//! Never by a time.
use crate::util::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// `c`, a compile and link of one program without its `-o`, into `out` (by a rename: a parallel xtask may be
/// reading the last build). Returns whether it compiled.
pub fn compile(c: &mut Command, out: &Path, what: &str) -> Result<bool, String> {
    sweep(out);
    let stamp = beside(out, "stamp");
    let head = head(c);
    if let Some(text) = report_absent(std::fs::read_to_string(&stamp), || format!("the stamp {}", stamp.display()))
        && still(&text, &head, out)
    {
        eprintln!("xtask: {what}: unchanged since its stamp");
        return Ok(false);
    }
    // Per process: parallel scenario chains compile the same program at once.
    let pid = std::process::id();
    let (tmp, cdeps, ldeps) = (beside(out, &format!("tmp{pid}")), beside(out, &format!("{pid}.d")), beside(out, &format!("{pid}.ld.d")));
    c.arg("-o").arg(&tmp).arg("-MD").arg("-MF").arg(&cdeps).arg(format!("-Wl,--dependency-file={}", ldeps.display()));
    eprintln!("xtask: {what}");
    let o = c.stdout(Stdio::piped()).stderr(Stdio::piped()).output().map_err(|e| format!("{what}: cannot start: {e}"))?;
    print!("{}", String::from_utf8_lossy(&o.stdout));
    eprint!("{}", String::from_utf8_lossy(&o.stderr));
    if !o.status.success() {
        report(clear_file(&tmp), || format!("{what}: the half-made program"));
        return Err(format!("{what}: failed ({})", o.status));
    }
    std::fs::rename(&tmp, out).map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), out.display()))?;
    let mut inputs = deps(&cdeps)?;
    inputs.extend(deps(&ldeps)?);
    for d in [&cdeps, &ldeps] {
        report(std::fs::remove_file(d), || format!("cannot remove {}", d.display()));
    }
    // The compiler's own object of the source in its temporary folder is gone already; the source stands for it.
    inputs.retain(|p| p.exists());
    inputs.sort();
    inputs.dedup();
    clear_file(&stamp)?;
    if o.stdout.is_empty() && o.stderr.is_empty() {
        let text = record(&head, &inputs, out).map_err(|e| format!("{what}: {e}"))?;
        write_whole(&stamp, text.as_bytes())?;
    }
    Ok(true)
}

fn beside(p: &Path, ext: &str) -> PathBuf {
    p.with_file_name(format!("{}.{ext}", p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()))
}

/// Takes away what a run that was stopped during a compile left beside `out`: its half-made program, dependency
/// files and stamp carry that run's PID, and a run that is still there (a parallel chain) keeps its own.
fn sweep(out: &Path) {
    let (Some(dir), Some(name)) = (out.parent(), out.file_name().map(|n| n.to_string_lossy().into_owned())) else { return };
    for e in entries_reported(dir) {
        let f = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = f.strip_prefix(&format!("{name}.")) else { continue };
        let pid = rest.strip_prefix("tmp").or_else(|| rest.strip_prefix("stamp.tmp")).or_else(|| rest.strip_suffix(".ld.d")).or_else(|| rest.strip_suffix(".d"));
        if let Some(pid) = pid.filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            && !Path::new("/proc").join(pid).exists()
        {
            report(std::fs::remove_file(e.path()), || format!("cannot remove what a stopped compile left: {}", e.path().display()));
        }
    }
}

/// Variables the C compilers and linkers read beside their arguments (gcc's and clang's search paths, the PATH
/// that finds the compiler, the assembler and the linker), as the command passes them on.
const SEARCH_VARS: &[&str] = &["PATH", "CPATH", "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH", "OBJC_INCLUDE_PATH", "LIBRARY_PATH", "COMPILER_PATH", "GCC_EXEC_PREFIX", "SOURCE_DATE_EPOCH"];

/// What makes the command: program, arguments, variables, folder, the host's packages, the compiler's file (given
/// by path or found on PATH) and the listings of the folders it searches by name.
fn head(c: &Command) -> String {
    // Per run: a package update reaches the stamps with the next xtask (`pacman -Q` per compile would cost 4 s
    // of the ABI set's 113).
    static INSTALLED: OnceLock<String> = OnceLock::new();
    let installed = INSTALLED.get_or_init(super::package::installed_or_none);
    let mut s = format!("cmd {:?}", c.get_program());
    for a in c.get_args() {
        s.push_str(&format!(" {a:?}"));
    }
    for (k, v) in c.get_envs() {
        s.push_str(&format!("\nenv {k:?}={v:?}"));
    }
    for k in SEARCH_VARS.iter().filter(|k| !c.get_envs().any(|(n, _)| n == **k)) {
        s.push_str(&format!("\ninherited {k}={:?}", std::env::var_os(k)));
    }
    s.push_str(&format!("\ncwd {:?}\npackages {:016x}\n", c.get_current_dir(), h64(installed.as_bytes())));
    let prog = Path::new(c.get_program());
    match tool(c, prog) {
        Some(p) => s.push_str(&file_line("tool", &p).unwrap_or_else(|e| format!("tool {} {e}\n", p.display()))),
        None => s.push_str(&format!("tool {} not found\n", prog.display())),
    }
    for d in searched(c) {
        s.push_str(&listing(&d));
    }
    s
}

/// The compiler's file: the path given, or the first on the PATH the command passes on.
fn tool(c: &Command, prog: &Path) -> Option<PathBuf> {
    if prog.components().count() > 1 {
        return Some(c.get_current_dir().map_or_else(|| prog.to_path_buf(), |d| d.join(prog)));
    }
    let path = c.get_envs().find(|(k, _)| *k == "PATH").map_or_else(|| std::env::var_os("PATH"), |(_, v)| v.map(|v| v.to_os_string()))?;
    std::env::split_paths(&path).map(|d| d.join(prog)).find(|p| p.is_file())
}

/// The folders the command searches by name: each source's own (`#include "x.h"`) and each include folder.
fn searched(c: &Command) -> Vec<PathBuf> {
    let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    let mut v = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let flag = ["-I", "-iquote", "-isystem", "-idirafter"].into_iter().find(|f| a.starts_with(f));
        match flag {
            Some(f) if a.len() == f.len() => {
                v.extend(args.get(i + 1).map(PathBuf::from));
                i += 1;
            }
            Some(f) => v.push(PathBuf::from(&a[f.len()..])),
            None if [".c", ".cc", ".cpp", ".S"].iter().any(|x| a.ends_with(x)) => v.extend(Path::new(a).parent().map(Path::to_path_buf)),
            None => {}
        }
        i += 1;
    }
    v.sort();
    v.dedup();
    v
}

/// The headers below `dir` (sorted, by their path inside it) as one hash: a header that is new there is a new
/// stamp. Only headers: a source folder may hold other programs and their stamps, which change with every compile.
fn listing(dir: &Path) -> String {
    fn walk(d: &Path, rel: &str, out: &mut Vec<String>) -> Result<(), String> {
        for e in list_dir_if_there(d)?.unwrap_or_default() {
            let name = format!("{rel}/{}", e.file_name().to_string_lossy());
            if e.path().is_dir() {
                walk(&e.path(), &name, out)?;
            } else if Path::new(&name).extension().is_some_and(|x| ["h", "hh", "hpp", "hxx", "inc", "def"].iter().any(|h| x == *h)) {
                out.push(name);
            }
        }
        Ok(())
    }
    let mut names = Vec::new();
    match walk(dir, "", &mut names) {
        Ok(()) => {
            names.sort();
            format!("dir {} {} {:016x}\n", dir.display(), names.len(), h64(names.join("\n").as_bytes()))
        }
        Err(e) => format!("dir {} {e}\n", dir.display()),
    }
}

fn file_line(kind: &str, p: &Path) -> Result<String, String> {
    let d = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(format!("{kind} {} {} {:016x}\n", p.display(), d.len(), h64(&d)))
}

/// The stamp's text: the head, every input and the program.
fn record(head: &str, inputs: &[PathBuf], out: &Path) -> Result<String, String> {
    let mut s = head.to_string();
    for l in par_map(inputs, |p| file_line("in", p)) {
        s.push_str(&l?);
    }
    s.push_str(&file_line("out", out)?);
    Ok(s)
}

/// Whether the stamp's text is what the command, its inputs and the program are now.
fn still(stamp: &str, head: &str, out: &Path) -> bool {
    let inputs: Vec<PathBuf> = stamp.lines().filter_map(|l| l.strip_prefix("in ")).filter_map(|l| l.rsplitn(3, ' ').nth(2)).map(PathBuf::from).collect();
    stamp.starts_with(head) && record(head, &inputs, out).is_ok_and(|now| now == stamp)
}

/// The files a make-style dependency file names (`out: a b \` lines, phony `a:` lines).
fn deps(file: &Path) -> Result<Vec<PathBuf>, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?.replace("\\\n", " ");
    let mut v = Vec::new();
    for l in text.lines() {
        let Some((_, rest)) = l.split_once(": ").or_else(|| l.strip_suffix(':').map(|t| (t, ""))) else { continue };
        let mut word = String::new();
        let mut chars = rest.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' if chars.peek().is_some_and(|n| *n == ' ' || *n == '#') => word.push(chars.next().expect("peeked")),
                ' ' | '\t' => v.extend((!word.is_empty()).then(|| PathBuf::from(std::mem::take(&mut word)))),
                _ => word.push(ch),
            }
        }
        v.extend((!word.is_empty()).then(|| PathBuf::from(word)));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A compiler's dependency file gives its inputs, escaped spaces and continued lines read, phony targets left out.
    #[test]
    fn dependency_files_name_their_files() {
        let d = std::env::temp_dir().join(format!("xt-stamp-deps-{}", std::process::id()));
        unstick(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("x.d"), "out: a.c /usr/include/b\\ c.h \\\n  /x/y.h\n\n/x/y.h:\n").unwrap();
        assert_eq!(deps(&d.join("x.d")).unwrap(), ["a.c", "/usr/include/b c.h", "/x/y.h"].map(PathBuf::from));
        unstick(&d);
    }

    /// The same compile twice runs once; a changed header, source, program, argument, variable, folder or linker
    /// input, or a compile that warned, runs again; the program equals one compiled without the stamp's flags.
    #[test]
    fn a_compile_runs_again_only_when_something_changed() {
        need_tools("a_compile_runs_again_only_when_something_changed", &[("cc", "gcc")]);
        let d = std::env::temp_dir().join(format!("xt-stamp-{}", std::process::id()));
        unstick(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("h.h"), "#define N 1\n").unwrap();
        std::fs::write(d.join("p.c"), "#include \"h.h\"\nint main(void) { return N; }\n").unwrap();
        let out = d.join("p");
        let cc = |extra: &[&str]| {
            let mut c = Command::new("cc");
            c.arg("-O2").args(extra).arg(d.join("p.c"));
            compile(&mut c, &out, "test program").unwrap()
        };
        assert!(cc(&[]));
        let plain = d.join("plain");
        assert!(Command::new("cc").arg("-O2").arg(d.join("p.c")).arg("-o").arg(&plain).status().unwrap().success());
        assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&plain).unwrap(), "the dependency flags change the program");
        assert!(!cc(&[]), "nothing changed");
        std::fs::write(d.join("h.h"), "#define N 2\n").unwrap();
        assert!(cc(&[]), "a header");
        assert!(!cc(&[]));
        assert!(cc(&["-O1"]), "an argument");
        std::fs::write(&out, "changed by hand").unwrap();
        assert!(cc(&["-O1"]), "the program");
        std::fs::remove_file(&out).unwrap();
        assert!(cc(&["-O1"]), "no program");
        // What the linker alone reads: an object named on the command line.
        let obj = |body: &str| {
            std::fs::write(d.join("q.c"), body).unwrap();
            assert!(Command::new("cc").arg("-c").arg(d.join("q.c")).arg("-o").arg(d.join("q.o")).status().unwrap().success());
        };
        obj("int q(void) { return 1; }\n");
        let q = d.join("q.o").to_string_lossy().into_owned();
        assert!(cc(&["-O1", &q]));
        assert!(!cc(&["-O1", &q]));
        obj("int q(void) { return 2; }\n");
        assert!(cc(&["-O1", &q]), "a linker input");
        let with = |f: &dyn Fn(&mut Command)| {
            let mut c = Command::new("cc");
            c.arg("-O1").arg(d.join("p.c"));
            f(&mut c);
            compile(&mut c, &out, "test program").unwrap()
        };
        assert!(with(&|c| { c.env("XT_STAMP_TEST", "1"); }));
        assert!(!with(&|c| { c.env("XT_STAMP_TEST", "1"); }));
        assert!(with(&|c| { c.env("XT_STAMP_TEST", "2"); }), "a variable");
        assert!(with(&|c| { c.env("XT_STAMP_TEST", "2").current_dir(&d); }), "the folder");
        std::fs::write(d.join("p.c"), "#include \"h.h\"\nint main(void) { int x; return N; }\n").unwrap();
        assert!(cc(&["-O1", "-Wall"]), "the source");
        assert!(!beside(&out, "stamp").exists(), "a compile that warned keeps no stamp");
        assert!(cc(&["-O1", "-Wall"]), "and says it again");
        unstick(&d);
    }

    /// The compiler's own file counts, given by path or found on PATH, and so do the host's packages and the
    /// search variables the command passes on.
    #[test]
    fn the_compiler_its_packages_and_variables_count() {
        need_tools("the_compiler_its_packages_and_variables_count", &[("cc", "gcc")]);
        let d = std::env::temp_dir().join(format!("xt-stamp-tool-{}", std::process::id()));
        unstick(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("p.c"), "int main(void) { return 0; }\n").unwrap();
        let wrapper = d.join("mycc");
        std::fs::write(&wrapper, "#!/bin/sh\nexec cc \"$@\"\n").unwrap();
        std::fs::set_permissions(&wrapper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let out = d.join("p");
        let cc = || {
            let mut c = Command::new(&wrapper);
            c.arg(d.join("p.c"));
            compile(&mut c, &out, "test program").unwrap()
        };
        assert!(cc());
        assert!(!cc());
        std::fs::write(&wrapper, "#!/bin/sh\n# another compiler\nexec cc \"$@\"\n").unwrap();
        assert!(cc(), "the compiler's file");
        let h = head(&Command::new("cc"));
        let on_path = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|p| p.join("cc")).find(|p| p.is_file()).unwrap();
        assert!(h.contains(&format!("\ntool {} ", on_path.display())), "a compiler found on PATH: {h}");
        let installed = super::super::package::installed_or_none();
        assert!(h.contains(&format!("\npackages {:016x}\n", h64(installed.as_bytes()))), "{h}");
        for k in SEARCH_VARS {
            assert!(h.contains(&format!("\ninherited {k}={:?}", std::env::var_os(k))), "{k}: {h}");
        }
        assert!(!head(Command::new("cc").env("CPATH", "/x")).contains("inherited CPATH="), "a variable the command sets is its own");
        unstick(&d);
    }

    /// A header that is new in a folder the compile searches can stand in for the one it read: compiled again. A
    /// leftover of a run that was stopped goes; one of a run that is still there stays.
    #[test]
    fn a_new_header_in_a_searched_folder_and_leftovers() {
        need_tools("a_new_header_in_a_searched_folder_and_leftovers", &[("cc", "gcc")]);
        let d = std::env::temp_dir().join(format!("xt-stamp-shadow-{}", std::process::id()));
        unstick(&d);
        std::fs::create_dir_all(d.join("inc")).unwrap();
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("inc/h.h"), "#define N 1\n").unwrap();
        std::fs::write(d.join("src/p.c"), "#include \"h.h\"\nint main(void) { return N; }\n").unwrap();
        let out = d.join("p");
        let cc = || {
            let mut c = Command::new("cc");
            c.arg(format!("-I{}", d.join("inc").display())).arg(d.join("src/p.c"));
            compile(&mut c, &out, "test program").unwrap()
        };
        assert!(cc());
        std::fs::write(d.join("src/other.c"), "int main(void) { return 0; }\n").unwrap();
        assert!(!cc(), "a source beside is no header");
        std::fs::write(d.join("src/h.h"), "#define N 2\n").unwrap();
        assert!(cc(), "a header in the source's folder comes before -I");
        assert!(!cc());
        std::fs::create_dir_all(d.join("inc/sys")).unwrap();
        std::fs::write(d.join("inc/sys/x.h"), "").unwrap();
        assert!(cc(), "a header in an include folder");
        let gone = ["p.tmp999999999", "p.999999999.d", "p.999999999.ld.d", "p.stamp.tmp999999999"];
        for f in gone.iter().chain(&["p.tmp1", "p.other"]) {
            std::fs::write(d.join(f), "left").unwrap();
        }
        assert!(!cc());
        for f in gone {
            assert!(!d.join(f).exists(), "{f} of a stopped run stays");
        }
        assert!(d.join("p.tmp1").exists() && d.join("p.other").exists(), "a living run's file or another's goes");
        unstick(&d);
    }
}
