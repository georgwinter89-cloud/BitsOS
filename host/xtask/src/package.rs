//! UL-5: packaging. The manifest (`user/packaging/manifest.txt`) adds programs from outside the user workspace
//! and places each in the initramfs `/bin` or on the stick (`\BITSOS2\bin`, `/boot/BITSOS2/bin` on V2). The glibc
//! library set (`user/packaging/libset.txt` plus what `ldd` names for the image's dynamic programs) is copied
//! from CachyOS into the initramfs `/usr/lib/<soname>`, with CachyOS's merged-/usr links (`/lib`, `/lib64` ->
//! `usr/lib`, `/usr/lib64` -> `lib`), the licence texts pacman names and a list of every packaged file with size
//! and SHA-256 (`/usr/share/bitsos/package.txt`). The library lines are compared with `user/packaging/libset.lock`
//! (`cargo xtask initrd --lock` rewrites it): CachyOS is a rolling release, so a changed set is a loud note, an
//! error only with V2_PKG_STRICT_LOCK=1. CachyOS is the build host (V2-PLAN 1a): a missing tool (ldd, gcc, g++),
//! manifest source, library or licence text is an error, so no test can pass on an image without the set;
//! V2_PKG_OPTIONAL=1 turns those into notes, the list says `mode optional` and only then the `ul.pkg` ktests skip.
//! YT-2: a `tree` entry puts a whole directory onto the stick (`\BITSOS2\<dir>\`, Brave's ~480 MB), with the
//! libraries its programs need beyond the initramfs set in its own `lib\` (`package/tree.rs`).
//! PK-B D1/D2: bitspkg's first keyrings and mirror lists come from the build host too (`package/trust.rs`).

#[path = "package/tree.rs"]
mod tree;
#[path = "package/trust.rs"]
mod trust;
#[path = "package/initrd.rs"]
mod initrd;
pub use initrd::initrd_extra;
#[path = "package/origin.rs"]
mod origin;
use origin::*;
#[path = "package/key.rs"]
mod key;
#[path = "package/lock.rs"]
mod lock;
pub use lock::write_lock;
use lock::{check_lock, strict_lock};
pub use key::{installed, installed_or_none, key_inputs};

use crate::cpio;
use crate::util::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const MANIFEST: &str = "user/packaging/manifest.txt";
pub const LIBSET: &str = "user/packaging/libset.txt";
pub const LOCK: &str = "user/packaging/libset.lock";
/// The list in the initramfs (cpio form, no leading slash).
pub const LIST: &str = "usr/share/bitsos/package.txt";
/// The stick's program directory in the ESP tree; V2 mounts the stick at /boot (crates/fs-fat/src/stick.rs MOUNT).
pub const STICK_BIN: &str = "BITSOS2/bin";
const STICK_BIN_V2: &str = "/boot/BITSOS2/bin";
/// YT-2: the stick's system directory; a `tree` entry's files go below `BITSOS2/<dir>/` (V2: `/boot/BITSOS2/<dir>`).
const STICK_SYS: &str = "BITSOS2";
/// The build host's Mozilla CA bundle (UL-4a) and where the initramfs carries it.
const CA_HOST: &str = "/etc/ssl/certs/ca-certificates.crt";
const CA_DEST: &str = "etc/ssl/certs/ca-certificates.crt";

/// V2_PKG_OPTIONAL=1: a host without the package's tools or sources still builds an image (notes, not errors).
pub fn optional() -> bool {
    env_var("V2_PKG_OPTIONAL").is_some_and(|v| v == "1")
}

/// The zone file /etc/localtime links to (manifest line `data /usr/share/zoneinfo/Europe/Berlin`).
const LOCALTIME_ZONE: &str = "/usr/share/zoneinfo/Europe/Berlin";

/// A missing part of the package: an error, or a note under V2_PKG_OPTIONAL=1.
fn missing(what: String) -> Result<(), String> {
    if optional() {
        note(format!("{what} (V2_PKG_OPTIONAL=1)"));
        Ok(())
    } else {
        Err(format!("{what}; V2_PKG_OPTIONAL=1 builds the image without it"))
    }
}

thread_local! {
    static NOTES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A note of the package build, kept so that a kept initramfs (image_cache.rs) says it again on every hit.
fn note(what: String) {
    eprintln!("xtask: note: {what}");
    NOTES.with(|n| n.borrow_mut().push(what));
}

/// The notes this thread said since the last call.
pub fn take_notes() -> Vec<String> {
    NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Initrd,
    Stick,
    /// WY-1a: a data file or directory tree in the initramfs at an absolute V2 path (`name`).
    Data,
    /// YT-2: a whole directory tree on the stick at `\BITSOS2\<name>\` (`tree.rs`).
    Tree,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Source {
    Host(PathBuf),
    Gcc(PathBuf),
    Gxx(PathBuf),
    /// WY-1a: the binary of the same name from the cargo package in this directory (`compile`).
    Cargo(PathBuf),
    /// YT-2: a file of this repository copied unchanged (a launcher script).
    File(PathBuf),
    /// UL-6: a glibc locale directory made by the host's `localedef -i <input> -f <charmap> --no-archive` (only
    /// for `data`; CachyOS keeps de_DE/en_US only inside its locale-archive, which cannot be split into files).
    Localedef { input: String, charmap: String },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Item {
    pub place: Place,
    pub name: String,
    pub source: Source,
}

fn body(l: &str) -> &str {
    before(l, "#").trim()
}

pub fn parse_manifest(text: &str) -> Result<Vec<Item>, String> {
    let mut v: Vec<Item> = Vec::new();
    for (n, l) in text.lines().enumerate() {
        let l = body(l);
        if l.is_empty() {
            continue;
        }
        let at = format!("{MANIFEST}:{}", n + 1);
        let f: Vec<&str> = l.split_whitespace().collect();
        let [place, name, src] = f[..] else { return Err(format!("{at}: want <place> <name> <source>")) };
        let place = match place {
            "initrd" => Place::Initrd,
            "stick" => Place::Stick,
            "data" => Place::Data,
            "tree" => Place::Tree,
            p => return Err(format!("{at}: place '{p}': initrd, stick, data or tree")),
        };
        let rel = |p: &str| !p.is_empty() && !p.starts_with('/') && !p.split('/').any(|c| c == "..");
        if place == Place::Data {
            // An absolute V2 path below a directory (never /, never with an empty, . or .. component).
            let p = name.strip_prefix('/').unwrap_or("");
            if !name.starts_with('/') || p.is_empty() || p.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
                return Err(format!("{at}: data name '{name}': an absolute path like /usr/share/x/y"));
            }
            match src.split_once(':') {
                Some(("host", h)) if h.starts_with('/') => {}
                Some(("localedef", _)) => {}
                // INT-W9 (SN-9 CR 1): a configuration file of this repository (/etc/asound.conf).
                Some(("file", f)) if rel(f) => {}
                _ => return Err(format!("{at}: data source '{src}': host:/abs/path (a file or a directory), file:rel/path or localedef:<locale>/<charmap>")),
            }
        } else if place == Place::Tree {
            if !tree::name_ok(name) {
                return Err(format!("{at}: tree name '{name}': one directory name under \\BITSOS2\\ (not bin, sys, home, ...)"));
            }
            match src.split_once(':') {
                Some(("host", h)) if h.starts_with('/') => {}
                _ => return Err(format!("{at}: tree source '{src}': host:/abs/dir")),
            }
        } else if name.starts_with('.') || name.contains('/') || lib_dest(name).is_some() {
            return Err(format!("{at}: name '{name}': a file name without '/' or '.so', not starting with '.'"));
        }
        let source = match src.split_once(':') {
            Some(("host", p)) if p.starts_with('/') => Source::Host(p.into()),
            Some(("gcc", p)) if rel(p) => Source::Gcc(p.into()),
            Some(("g++", p)) if rel(p) => Source::Gxx(p.into()),
            Some(("cargo", p)) if rel(p) => Source::Cargo(p.into()),
            Some(("file", p)) if rel(p) => Source::File(p.into()),
            Some(("localedef", p)) if place == Place::Data => {
                let word = |w: &str| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "_@.-".contains(c));
                match p.split_once('/') {
                    Some((i, c)) if word(i) && word(c) => Source::Localedef { input: i.into(), charmap: c.into() },
                    _ => return Err(format!("{at}: source '{src}': localedef:<locale>/<charmap>, e.g. localedef:de_DE/UTF-8")),
                }
            }
            _ => return Err(format!("{at}: source '{src}': host:/abs/path, gcc:rel/path.c, g++:rel/path.cc, cargo:rel/dir or file:rel/path")),
        };
        // A tree's name is a directory under \BITSOS2\, apart from the programs' names (`brave` is both).
        if v.iter().any(|i| i.name == name && (i.place == Place::Tree) == (place == Place::Tree)) {
            return Err(format!("{at}: '{name}' twice"));
        }
        v.push(Item { place, name: name.to_string(), source });
    }
    Ok(v)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum When {
    Always,
    Needed,
}

pub fn parse_libset(text: &str) -> Result<Vec<(String, When)>, String> {
    let mut v = Vec::new();
    for (n, l) in text.lines().enumerate() {
        let l = body(l);
        if l.is_empty() {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        let when = match f[..] {
            [so, "always"] if lib_dest(so).is_some() => When::Always,
            [so, "needed"] if lib_dest(so).is_some() => When::Needed,
            _ => return Err(format!("{LIBSET}:{}: want <soname> always|needed", n + 1)),
        };
        v.push((f[0].to_string(), when));
    }
    Ok(v)
}

/// Where a library of the set lives (cpio path): usr/lib, the loader too, as on CachyOS (merged /usr: PT_INTERP's
/// /lib64/ld-linux-x86-64.so.2 reaches it through the lib64 -> usr/lib link); None for a program. AB-8's
/// `abi_dyn::lib_path` (/lib64 for the loader) names the same file through that link.
pub fn lib_dest(name: &str) -> Option<String> {
    name.contains(".so").then(|| format!("usr/lib/{name}"))
}

/// The little-endian u64 at `o`, if `b` reaches that far.
fn le64(b: &[u8], o: usize) -> Option<u64> {
    b.get(o..)?.first_chunk().map(|c| u64::from_le_bytes(*c))
}

/// An ELF file with a PT_INTERP header: a dynamic program.
pub fn is_dynamic(elf: &[u8]) -> bool {
    if elf.len() < 64 || !elf.starts_with(b"\x7fELF") || elf[4] != 2 {
        return false;
    }
    let u16_at = |o: usize| u16::from_le_bytes([elf[o], elf[o + 1]]) as usize;
    let phoff = le64(elf, 0x20).expect("an ELF header of 64 bytes") as usize;
    let (ent, num) = (u16_at(0x36), u16_at(0x38));
    (0..num).any(|i| {
        let o = phoff.saturating_add(i * ent);
        elf.get(o..o.saturating_add(4)).is_some_and(|t| t == 3u32.to_le_bytes())
    })
}

/// WY-14: the program interpreter (PT_INTERP) of a 64-bit ELF, if it has one.
pub fn interp(elf: &[u8]) -> Option<String> {
    if elf.len() < 64 || !elf.starts_with(b"\x7fELF") || elf[4] != 2 {
        return None;
    }
    let u16_at = |o: usize| u16::from_le_bytes([elf[o], elf[o + 1]]) as usize;
    let u64_at = |o: usize| le64(elf, o).map(|v| v as usize);
    let phoff = u64_at(0x20)?;
    let (ent, num) = (u16_at(0x36), u16_at(0x38));
    (0..num).find_map(|i| {
        let o = phoff.saturating_add(i * ent);
        if elf.get(o..o.saturating_add(4))? != 3u32.to_le_bytes() {
            return None;
        }
        let (off, len) = (u64_at(o + 8)?, u64_at(o + 32)?);
        let raw = elf.get(off..off.checked_add(len)?)?;
        Some(String::from_utf8_lossy(raw.split(|&b| b == 0).next().unwrap_or(&[])).into_owned())
    })
}

/// BR-2: an ELF shared object (ET_DYN with a PT_DYNAMIC and no PT_INTERP): a library, not a program.
pub fn is_shared_lib(elf: &[u8]) -> bool {
    if elf.len() < 64 || !elf.starts_with(b"\x7fELF") || elf[4] != 2 || u16::from_le_bytes([elf[0x10], elf[0x11]]) != 3 {
        return false;
    }
    let u16_at = |o: usize| u16::from_le_bytes([elf[o], elf[o + 1]]) as usize;
    let phoff = le64(elf, 0x20).expect("an ELF header of 64 bytes") as usize;
    let (ent, num) = (u16_at(0x36), u16_at(0x38));
    let has = |t: u32| (0..num).any(|i| elf.get(phoff.saturating_add(i * ent)..).and_then(|b| b.get(..4)).is_some_and(|b| b == t.to_le_bytes()));
    has(2) && !has(3)
}

/// `ldd file`: (soname, the real file) of every library and the loader; the vDSO has no file.
pub fn ldd(file: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    ldd_in(file, None)
}

/// `ldd` with LD_LIBRARY_PATH=`lib_path` (BR-2: a tree's library finds its neighbours in the tree's lib/ as the
/// launcher's LD_LIBRARY_PATH or an RPATH $ORIGIN does on V2).
pub fn ldd_in(file: &Path, lib_path: Option<&Path>) -> Result<Vec<(String, PathBuf)>, String> {
    ldd_paths(file, lib_path.as_slice())
}

/// `ldd` with LD_LIBRARY_PATH=`lib_paths` joined by ':' (none: no LD_LIBRARY_PATH).
pub fn ldd_paths(file: &Path, lib_paths: &[&Path]) -> Result<Vec<(String, PathBuf)>, String> {
    let (found, not_found) = ldd_report(file, lib_paths)?;
    match not_found.first() {
        Some(name) => Err(no_host_lib(name)),
        None => Ok(found),
    }
}

/// The error for a library `ldd` did not find.
pub fn no_host_lib(name: &str) -> String {
    format!("needs {name}, which this host does not have")
}

/// `ldd_paths` that also returns the sonames `ldd` did not find instead of failing on them: (found, not found).
pub fn ldd_report(file: &Path, lib_paths: &[&Path]) -> Result<(Vec<(String, PathBuf)>, Vec<String>), String> {
    let mut c = Command::new("ldd");
    c.arg(file).env("LC_ALL", "C");
    if !lib_paths.is_empty() {
        c.env("LD_LIBRARY_PATH", std::env::join_paths(lib_paths).map_err(|e| format!("LD_LIBRARY_PATH: {e}"))?);
    }
    let o = c.output().map_err(|e| format!("ldd: {e}"))?;
    if !o.status.success() {
        return Err(format!("ldd {}: {}", file.display(), String::from_utf8_lossy(&o.stderr).trim()));
    }
    let (mut v, mut not_found) = (Vec::new(), Vec::new());
    for l in String::from_utf8_lossy(&o.stdout).lines() {
        let l = l.trim();
        // "libc.so.6 => /usr/lib/libc.so.6 (0x...)", "/lib64/ld-linux-x86-64.so.2 (0x...)" or "libx.so.1 => not found"
        let (name, file) = match l.split_once(" => ") {
            Some((n, rest)) => (n.trim(), rest.split(" (").next().unwrap_or("").trim()),
            None => {
                let n = l.split(" (").next().unwrap_or("").trim();
                (n, n)
            }
        };
        if file == "not found" {
            not_found.push(name.to_string());
            continue;
        }
        if !file.starts_with('/') {
            continue;
        }
        let soname = Path::new(name).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let real = std::fs::canonicalize(file).map_err(|e| format!("{file}: {e}"))?;
        v.push((soname, real));
    }
    Ok((v, not_found))
}

/// A program on PATH (util's `have_tool` is for tests only).
fn have_tool(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// The host file of a library the set names but no program needs. Not in a folder is the usual answer; any other
/// error is reported and that folder passed over, as always.
fn find_lib(soname: &str) -> Option<PathBuf> {
    ["/usr/lib", "/lib64", "/usr/lib64"].iter().find_map(|d| {
        let p = Path::new(d).join(soname);
        report_absent(std::fs::canonicalize(&p), || format!("cannot resolve {}", p.display())).filter(|p| p.is_file())
    })
}

/// What the manifest adds to an image.
#[derive(Default)]
pub struct Built {
    /// Programs for the initramfs /bin and the library set (soname, file): appended to the image's programs.
    pub initrd: Vec<(String, PathBuf)>,
    pub stick: Vec<StickFile>,
}

/// What a stick file is, for package.txt: a tree's library is listed with its package's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickKind {
    /// A stick program of `\BITSOS2\bin`.
    Prog,
    /// A file of a tree's stage.
    File,
    /// A host library a tree's programs need (`BITSOS2/<tree>/lib/<soname>`).
    Lib,
}

impl StickKind {
    pub fn word(self) -> &'static str {
        match self {
            StickKind::Prog => "prog",
            StickKind::File => "file",
            StickKind::Lib => "lib",
        }
    }
}

/// One file for the stick: `rel` is its path below the stick's root (`BITSOS2/bin/<name>` for a stick program, a
/// copy in `stick_dir`; `BITSOS2/<dir>/<path>` for a tree's file, the host file itself, and its libraries).
#[derive(Clone, Debug, PartialEq)]
pub struct StickFile {
    pub kind: StickKind,
    pub rel: String,
    pub file: PathBuf,
}

impl StickFile {
    pub fn new(kind: StickKind, rel: impl Into<String>, file: impl Into<PathBuf>) -> StickFile {
        StickFile { kind, rel: rel.into(), file: file.into() }
    }
}

/// A stick file of a tree (not a program of `\BITSOS2\bin`).
pub fn is_tree_file(rel: &str) -> bool {
    !rel.starts_with(&format!("{STICK_BIN}/"))
}

/// One line per stick program and one per tree (files, bytes) for xtask's build summary.
pub fn stick_summary(stick: &[StickFile]) -> Vec<String> {
    let mut trees: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
    let mut v = Vec::new();
    for StickFile { rel, file: f, .. } in stick {
        match rel.strip_prefix(&format!("{STICK_BIN}/")) {
            Some(n) => v.push(format!("{STICK_BIN_V2}/{n} <- {}", f.display())),
            None => {
                let top = rel.splitn(3, '/').take(2).last().unwrap_or("");
                let t = trees.entry(top).or_default();
                t.0 += 1;
                t.1 += report(std::fs::metadata(f), || format!("build summary: {}", f.display())).map_or(0, |m| m.len());
            }
        }
    }
    for (top, (n, bytes)) in trees {
        v.push(format!("/boot/{STICK_SYS}/{top}/ ({n} files, {} MB)", bytes.div_ceil(1 << 20)));
    }
    v
}

/// Where the stick programs of the last build are (the initramfs list names them).
pub fn stick_dir(root: &Path) -> PathBuf {
    xdir(root).join("pkg/stick")
}

/// WY-1a: `cargo:rel/dir` builds the binary named like the entry from the package in `dir` for the host
/// (x86_64-unknown-linux-gnu, dynamic; bitscomp links against the Mesa tree's glibc, its build.rs): release, without
/// the package's default features, stripped, x86-64-v3 (R10), from the lock and the local cache only (`--locked
/// --offline`, no download), in the package's directory so its rust-toolchain file applies, own target directory.
fn cargo_build(root: &Path, dir: &Path, name: &str) -> Result<PathBuf, String> {
    let pkg = root.join(dir);
    if !pkg.join("Cargo.toml").is_file() {
        return Err(format!("{}: no Cargo.toml", pkg.display()));
    }
    if !have_tool("cargo") {
        return Err("no cargo on this host".into());
    }
    let tdir = xdir(root).join("pkg/cargo");
    let mut c = Command::new("cargo");
    c.current_dir(&pkg).args(["build", "--release", "--locked", "--offline", "--no-default-features", "-q"]);
    c.arg("--bin").arg(name).arg("--manifest-path").arg(pkg.join("Cargo.toml"));
    for v in ["RUSTUP_TOOLCHAIN", "RUSTC", "RUSTC_WRAPPER", "RUSTDOC", "RUSTFLAGS", "CARGO_BUILD_TARGET", "CARGO_MANIFEST_DIR"] {
        c.env_remove(v);
    }
    c.env("CARGO_TARGET_DIR", &tdir)
        .env("CARGO_PROFILE_RELEASE_DEBUG", "0")
        .env("CARGO_PROFILE_RELEASE_STRIP", "symbols")
        .env("CARGO_ENCODED_RUSTFLAGS", "-Ctarget-cpu=x86-64-v3");
    run_status(&mut c, &format!("building {name} (cargo, CachyOS glibc, {})", dir.display()))?;
    Ok(tdir.join("release").join(name))
}

fn compile(root: &Path, item: &Item, out: &Path) -> Result<PathBuf, String> {
    let (cc, std, src) = match &item.source {
        Source::Gcc(p) => ("gcc", "-std=gnu11", root.join(p)),
        Source::Gxx(p) => ("g++", "-std=c++17", root.join(p)),
        Source::Cargo(p) => return cargo_build(root, p, &item.name),
        Source::File(p) => {
            let f = root.join(p);
            return if f.is_file() { Ok(f) } else { Err(format!("{} is not in this repository", f.display())) };
        }
        Source::Host(p) => return if p.is_file() { Ok(p.clone()) } else { Err(format!("{} is not on this host", p.display())) },
        Source::Localedef { .. } => return Err(format!("{}: localedef only makes data directories", item.name)),
    };
    if !have_tool(cc) {
        return Err(format!("no {cc} on this host"));
    }
    let exe = out.join(&item.name);
    let mut c = Command::new(cc);
    c.args(["-O2", "-Wall", "-Werror", std, "-pthread", "-fPIE", "-pie"]).arg(&src);
    super::stamp::compile(&mut c, &exe, &format!("building {} ({cc}, CachyOS glibc)", item.name))?;
    Ok(exe)
}

/// Builds the manifest's programs and the library set for `programs` (the image's other programs). A missing
/// source, tool or library is an error (a note under V2_PKG_OPTIONAL=1); a broken manifest always is.
pub fn build(root: &Path, programs: &[(String, PathBuf)]) -> Result<Built, String> {
    let items = manifest_items(root)?;
    let out = xdir(root).join("pkg/bin");
    let sdir = stick_dir(root);
    for d in [&out, &sdir] {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    // INT-W20: parallel scenario chains (`fullrun`) build images at once. One build at a time compiles and fills
    // pkg/; the stick folder is never emptied and its files land by rename, so a chain still copying the files of
    // its own build (image.rs, after this lock) never finds one missing or half written (wave 16: "No such file").
    let lock_path = xdir(root).join("pkg/build.lock");
    let lock = lock_file(&lock_path)?;
    let mut b = Built::default();
    // The stick programs by their path below the stick's root, for the library set.
    let mut progs: Vec<(String, PathBuf)> = Vec::new();
    for it in items.iter().filter(|i| i.place != Place::Data && i.place != Place::Tree) {
        if programs.iter().any(|(n, _)| *n == it.name) {
            eprintln!("xtask: note: package {}: the image has a program of that name already; the manifest entry is left out", it.name);
            continue;
        }
        let file = match compile(root, it, &out) {
            Ok(f) => f,
            Err(e) => {
                missing(format!("package {} not in the image: {e}", it.name))?;
                continue;
            }
        };
        match it.place {
            Place::Initrd => b.initrd.push((it.name.clone(), file)),
            Place::Data | Place::Tree => {}
            Place::Stick => {
                let dst = sdir.join(&it.name);
                put_whole(&file, &dst)?;
                progs.push((format!("{STICK_BIN}/{}", it.name), dst));
            }
        }
    }
    match lib_set(root, programs.iter().chain(&b.initrd).chain(&progs)) {
        Ok(libs) => {
            for (so, f) in libs {
                match programs.iter().find(|(n, _)| *n == so) {
                    // AB-8's copy of the same library (abi_dyn): kept, so the abi-diff harness sees its own file.
                    Some((_, q)) if same_bytes(q, &f)? => {}
                    Some((_, q)) => warn(so.as_str(), &format!("{} differs from the set's {}; the image keeps the first", q.display(), f.display())),
                    None => b.initrd.push((so, f)),
                }
            }
        }
        Err(e) => missing(format!("no glibc library set in the image: {e}"))?,
    }
    b.stick = progs.into_iter().map(|(r, f)| StickFile::new(StickKind::Prog, r, f)).collect();
    trees(&items, programs.iter().chain(&b.initrd), &mut b.stick)?;
    // What an earlier manifest put there and this one does not (and leftovers of a build that was stopped). One that
    // stays is reported; `b.stick` names only this build's files, so it reaches no image.
    for e in entries_reported(&sdir) {
        if !b.stick.iter().any(|s| s.file == e.path()) {
            report(std::fs::remove_file(e.path()), || format!("cannot remove the old stick file {}", e.path().display()));
        }
    }
    drop(lock);
    Ok(b)
}

/// The manifest's entries; no manifest is no entries. One that cannot be read is an error: its programs and data
/// would be missing from the image without a word.
fn manifest_items(root: &Path) -> Result<Vec<Item>, String> {
    read_or_absent(&root.join(MANIFEST))?.map_or(Ok(Vec::new()), |t| parse_manifest(&t))
}

/// Whether two files have the same bytes, read side by side (a debug kernel is 535 MB); one that cannot be read is
/// an error (two failed reads are not "the same").
pub(super) fn same_bytes(a: &Path, b: &Path) -> Result<bool, String> {
    use std::io::Read;
    let open = |p: &Path| std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()));
    let (mut x, mut y) = (open(a)?, open(b)?);
    let full = |f: &mut std::fs::File, buf: &mut [u8], p: &Path| -> Result<usize, String> {
        let mut n = 0;
        while n < buf.len() {
            match f.read(&mut buf[n..]).map_err(|e| format!("{}: {e}", p.display()))? {
                0 => break,
                k => n += k,
            }
        }
        Ok(n)
    };
    let (mut bx, mut by) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let (n, m) = (full(&mut x, &mut bx, a)?, full(&mut y, &mut by, b)?);
        if bx[..n] != by[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

/// Copies `from` to `to` by a temporary file and a rename: a reader opening `to` sees the old file or the new
/// one, never a missing or partly written one.
fn put_whole(from: &Path, to: &Path) -> Result<(), String> {
    let tmp = to.with_file_name(format!(".{}.tmp{}", to.file_name().and_then(|n| n.to_str()).unwrap_or("x"), std::process::id()));
    std::fs::copy(from, &tmp).map_err(|e| format!("copy {} -> {}: {e}", from.display(), tmp.display()))?;
    std::fs::rename(&tmp, to).map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), to.display()))
}

/// YT-2: the manifest's trees with the libraries their programs need beyond `set` (the initramfs's programs and
/// libraries), appended to `out` as (kind, path below the stick's root, file).
fn trees<'a>(items: &[Item], set: impl Iterator<Item = &'a (String, PathBuf)>, out: &mut Vec<StickFile>) -> Result<(), String> {
    let have: BTreeSet<String> = set.filter(|(n, _)| lib_dest(n).is_some()).map(|(n, _)| n.clone()).collect();
    // The staged trees by their name under \BITSOS2\ (FAT: any case), so a tree's programs can reach another's lib/.
    let staged: BTreeMap<String, PathBuf> = items
        .iter()
        .filter(|i| i.place == Place::Tree)
        .filter_map(|i| match &i.source {
            Source::Host(p) => Some((i.name.to_lowercase(), p.clone())),
            _ => None,
        })
        .collect();
    for it in items.iter().filter(|i| i.place == Place::Tree) {
        let Source::Host(src) = &it.source else { continue };
        let files = match tree::files(src) {
            Ok(f) => f,
            Err(e) => {
                missing(format!("tree {} not on the stick: {e}", it.name))?;
                continue;
            }
        };
        // Without the initramfs set (V2_PKG_OPTIONAL=1 on a host without ldd) every library would land in the tree.
        let libs = if have.iter().any(|s| s.starts_with("ld-linux")) {
            tree::libs(src, &files, &have, &staged).or_else(|e| missing(format!("tree {}: {e}", it.name)).map(|_| Vec::new()))?
        } else {
            Vec::new()
        };
        let base = format!("{STICK_SYS}/{}", it.name);
        for (rel, f) in &files {
            out.push(StickFile::new(StickKind::File, format!("{base}/{rel}"), f.clone()));
        }
        for (so, f) in libs {
            let rel = format!("{}/{so}", tree::LIB_DIR);
            if files.iter().any(|(r, _)| r.eq_ignore_ascii_case(&rel)) {
                eprintln!("xtask: note: tree {}: {rel} is the tree's own; the host's {} is left out", it.name, f.display());
                continue;
            }
            out.push(StickFile::new(StickKind::Lib, format!("{base}/{rel}"), f));
        }
    }
    Ok(())
}

/// The set: libset.txt's `always` libraries and everything ldd names for a dynamic program (sorted by soname).
fn lib_set<'a>(root: &Path, progs: impl Iterator<Item = &'a (String, PathBuf)>) -> Result<Vec<(String, PathBuf)>, String> {
    if !have_tool("ldd") {
        return Err("no ldd on this host".into());
    }
    let listed = match std::fs::read_to_string(root.join(LIBSET)) {
        Ok(t) => parse_libset(&t)?,
        Err(e) => return Err(format!("{LIBSET}: {e}")),
    };
    let mut set: BTreeMap<String, PathBuf> = BTreeMap::new();
    for (n, f) in progs {
        // A program that cannot be read would bring none of its libraries: the image would lack them without a word.
        let elf = std::fs::read(f).map_err(|e| format!("library set: {}: {e}", f.display()))?;
        if lib_dest(n).is_some() || !is_dynamic(&elf) {
            continue;
        }
        // WY-14: a program linked against a stick tree's own loader (bitscomp: the Mesa tree's glibc) brings
        // its libraries with that tree; the host's ldd cannot run it.
        if interp(&elf).is_some_and(|i| i.starts_with("/boot/BITSOS2/")) {
            continue;
        }
        for (so, real) in ldd(f).map_err(|e| format!("{n}: {e}"))? {
            set.entry(so).or_insert(real);
        }
    }
    for (so, when) in listed {
        if when == When::Always && !set.contains_key(&so) {
            match find_lib(&so) {
                Some(f) => {
                    set.insert(so, f);
                }
                None => missing(format!("{LIBSET}: {so} is not on this host"))?,
            }
        }
    }
    if !set.keys().any(|k| k.starts_with("ld-linux")) {
        return Err("no ld-linux loader on this host".into());
    }
    Ok(set.into_iter().collect())
}

/// SHA-256 of the reproducible file list: the installer's streaming one (release assets are checked with it too).
pub use bitsos_install::sha::hex as sha256;

/// One line of the list: `<kind> <path on V2> <size> <sha256>` (+ ` <package> <version> <licences>` for a library).
/// A list line without an origin (a tree's own list, `image::tree_lists`).
pub fn list_line(kind: &str, path: &str, data: &[u8]) -> String {
    line(kind, path, data, None)
}

fn line(kind: &str, path: &str, data: &[u8], o: Option<&Origin>) -> String {
    line_of(kind, path, data.len(), &sha256(data), o)
}

/// `line` of a file whose size and hash are known already.
fn line_of(kind: &str, path: &str, size: usize, sha: &str, o: Option<&Origin>) -> String {
    let mut s = format!("{kind} {path} {size} {sha}");
    if let Some(o) = o {
        let lic = if o.licenses.is_empty() { "-".to_string() } else { o.licenses.join(" | ") };
        s.push_str(&format!(" {} {} {lic}", o.package, o.version));
    }
    s
}


/// glibc's locale sources on the host (package glibc: locales/, charmaps/).
const I18N: &str = "/usr/share/i18n";

/// The earlier locale file with the same bytes (`sha`) that `dest` becomes a link to; None for the first one and
/// for every file outside LOCALE_DIR.
fn link_to(seen: &mut BTreeMap<String, String>, dest: &str, sha: String) -> Option<String> {
    if !dest.starts_with(LOCALE_DIR) {
        return None;
    }
    if let Some(first) = seen.get(&sha) {
        return Some(first.clone());
    }
    seen.insert(sha, dest.to_string());
    None
}

/// Where glibc looks for locale directories (no LOCPATH): the only place data files are deduplicated.
const LOCALE_DIR: &str = "/usr/lib/locale/";

/// The files glibc's setlocale(LC_ALL, ...) opens in a locale directory; localedef must have written all of them.
const LOCALE_FILES: &[&str] = &[
    "LC_CTYPE", "LC_NUMERIC", "LC_TIME", "LC_COLLATE", "LC_MONETARY", "LC_MESSAGES/SYS_LC_MESSAGES", "LC_PAPER", "LC_NAME",
    "LC_ADDRESS", "LC_TELEPHONE", "LC_MEASUREMENT", "LC_IDENTIFICATION",
];

/// UL-6: `localedef -i input -f charmap --no-archive` into a fresh directory named like the entry's last path
/// part (glibc's normalized name, e.g. de_DE.utf8); the files must come from the glibc the image's library set
/// is copied from (the locale files carry glibc's format version), which the host's localedef guarantees. The
/// directory carries this process's id, so two xtask runs in one worktree never share or delete each other's.
fn localedef(root: &Path, input: &str, charmap: &str, name: &str) -> Result<PathBuf, String> {
    if !have_tool("localedef") {
        return Err("no localedef on this host".into());
    }
    let base = name.rsplit('/').next().unwrap_or(name);
    let dir = xdir(root).join(format!("pkg/locale/{}", std::process::id())).join(base);
    // What an earlier run with this process id left would go into the image as this locale's.
    clear_dir(&dir)?;
    std::fs::create_dir_all(dir.parent().unwrap_or(&dir)).map_err(|e| format!("{}: {e}", dir.display()))?;
    let o = Command::new("localedef")
        .args(["-i", input, "-f", charmap, "--no-archive"])
        .arg(&dir)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("localedef: {e}"))?;
    // localedef ends with 1 after warnings it still wrote the locale for; anything else, or a missing file, is an error.
    let lost: Vec<&str> = LOCALE_FILES.iter().copied().filter(|f| !dir.join(f).is_file()).collect();
    let made = lost.is_empty();
    if !made && matches!(o.status.code(), Some(0 | 1)) {
        report(std::fs::remove_dir_all(&dir), || format!("cannot remove the scratch {}", dir.display()));
        return Err(format!("localedef -i {input} -f {charmap} wrote no {}", lost.join(", ")));
    }
    match o.status.code() {
        Some(0) if made => Ok(dir),
        Some(1) if made => {
            note(format!("localedef {input}/{charmap} warned: {}", String::from_utf8_lossy(&o.stderr).trim()));
            Ok(dir)
        }
        _ => Err(format!("localedef -i {input} -f {charmap}: {} {}", o.status, String::from_utf8_lossy(&o.stderr).trim())),
    }
}

/// The files of a `data` entry: (V2 path, host file), a directory walked in sorted order (links followed).
fn data_files(src: &Path, dest: &str, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let meta = std::fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?;
    if meta.is_file() {
        out.push((dest.to_string(), src.to_path_buf()));
        return Ok(());
    }
    if !meta.is_dir() {
        return Err(format!("{}: neither a file nor a directory", src.display()));
    }
    let mut es = list_dir(src)?;
    es.sort_by_key(|e| e.file_name());
    for e in es {
        data_files(&e.path(), &format!("{dest}/{}", e.file_name().to_string_lossy()), out)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "package/package_tests.rs"]
mod tests;
