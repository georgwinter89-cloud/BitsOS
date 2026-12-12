//! YT-2: a whole directory tree on the stick (`tree <dir> host:/abs/dir` in the manifest): every file below the
//! host directory goes to `\BITSOS2\<dir>\` with the same relative path (links followed, FAT has none; empty
//! directories are left out). The libraries the tree's programs need and the initramfs set lacks go to
//! `\BITSOS2\<dir>\lib\` (a program finds them through an RPATH `$ORIGIN/lib`, or its launcher
//! sets LD_LIBRARY_PATH); what the set has stays in the initramfs only, so glibc is never there twice. A library a
//! program dlopens is the stage's business: put into the tree's lib/, its own needs come too (BR-2); one elsewhere in
//! the tree is not looked at, unless (LO-1) it finds its
//! neighbours through a RUNPATH or RPATH with `$ORIGIN`: such a library is loaded where it lies (LibreOffice's
//! program/: soffice.bin dlopens its components there), so its needs come too; a need from the folder above it (a
//! plugin's host program) is the tree's own. The rule holds for every tree, and changes nothing for the others
//! (checked 30.10.): Brave's libraries outside lib/ (libvulkan, libvk_swiftshader) have no
//! RUNPATH, and the Mesa and Xwayland trees run on their own loader, which skips the host's ldd altogether.
//! Names must be safe on FAT and in the package list: no whitespace, none of `"*/:<>?\|`, no trailing dot,
//! at most 255 UTF-16 units (a FAT long name, linux-7.3.1/fs/fat/namei_vfat.c:523 FAT_LFN_LEN), and no two names in
//! one directory that differ only in case (a directory and a file included). A link is followed; a dangling one is
//! an error.

use super::{interp, is_dynamic, is_shared_lib, ldd_report, le64, no_host_lib};
use crate::util::{list_dir, report, warn};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Where a tree's libraries go, below the tree.
pub const LIB_DIR: &str = "lib";
/// Names under `\BITSOS2\` a tree may not take (case-insensitive): the program directory, the system
/// generations, the user's home (YT-2 change request), and the two protected files.
const RESERVED: &[&str] = &["BIN", "SYS", "HOME", "STICK.ID", "CONFIG.TXT"];
/// Deeper than this is a link loop or not a program tree.
const MAX_DEPTH: usize = 32;

/// One FAT long-name component that is also one word of the package list.
fn component_ok(c: &str) -> bool {
    !c.is_empty()
        && c != "."
        && c != ".."
        && c.encode_utf16().count() <= 255
        && !c.ends_with('.')
        && c.chars().all(|ch| !ch.is_whitespace() && !ch.is_control() && !"\"*/:<>?\\|".contains(ch))
}

/// A tree's directory name under `\BITSOS2\`: one plain component, not reserved, not hidden.
pub fn name_ok(name: &str) -> bool {
    component_ok(name) && !name.starts_with('.') && !RESERVED.iter().any(|r| r.eq_ignore_ascii_case(name))
}

/// The files of the tree at `src`: (path relative to it, host file), sorted by path.
pub fn files(src: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let meta = std::fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?;
    if !meta.is_dir() {
        return Err(format!("{}: not a directory", src.display()));
    }
    let mut out = Vec::new();
    walk(src, "", 0, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!("{}: deeper than {MAX_DEPTH} directories (a link loop?)", dir.display()));
    }
    let mut es = list_dir(dir)?;
    es.sort_by_key(|e| e.file_name());
    let mut folded: BTreeMap<String, String> = BTreeMap::new();
    for e in es {
        let name = e.file_name().to_string_lossy().into_owned();
        if !component_ok(&name) {
            return Err(format!("{}: the name '{name}' is not safe on FAT or in the package list", dir.display()));
        }
        if let Some(other) = folded.insert(name.to_lowercase(), name.clone()) {
            return Err(format!("{}: '{other}' and '{name}' are the same name on FAT (case-insensitive)", dir.display()));
        }
        let path = e.path();
        let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        let m = std::fs::metadata(&path).map_err(|e| match std::fs::symlink_metadata(&path) {
            Ok(l) if l.file_type().is_symlink() => format!("{}: a dangling link ({e})", path.display()),
            _ => format!("{}: {e}", path.display()),
        })?;
        if m.is_dir() {
            walk(&path, &r, depth + 1, out)?;
        } else if m.is_file() {
            out.push((r, path));
        } else {
            return Err(format!("{}: neither a file nor a directory", path.display()));
        }
    }
    Ok(())
}

/// Where a stick tree lies on V2.
const STICK_TREES: &str = "/boot/BITSOS2/";

/// The libraries `ldd` names for the tree's dynamic programs, and (BR-2) for the shared libraries the stage put into
/// the tree's lib/ because a program dlopens them (Brave's GTK 3: its own needs come along, found next to it first),
/// that are neither in `have` (the initramfs set's sonames) nor files of the tree itself nor carried by another
/// staged tree the loader searches (`reached_trees`; `staged`: the manifest's trees by lowercase name): (soname, host
/// file), sorted by soname.
pub fn libs(src: &Path, files: &[(String, PathBuf)], have: &BTreeSet<String>, staged: &BTreeMap<String, PathBuf>) -> Result<Vec<(String, PathBuf)>, String> {
    let inside = std::fs::canonicalize(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let own_lib = inside.join(LIB_DIR);
    let mut want: BTreeMap<String, PathBuf> = BTreeMap::new();
    let heads: Vec<(&String, &PathBuf, Vec<u8>)> = files.iter().map(|(r, f)| read_head(f).map(|h| (r, f, h))).collect::<Result<_, _>>()?;
    let others = reached_trees(&inside, heads.iter().map(|(_, f, h)| (f.as_path(), h.as_slice())), staged);
    let carried = |so: &str| others.iter().any(|d| d.join(so).is_file());
    // INT-W27b (WY-3 CR2): programs run by another stick tree's loader (the Xwayland tree on the Mesa tree's glibc)
    // find their libraries in the trees, as the tree's build script checks; the host's ldd cannot run them, and its
    // libraries must not shadow the trees' in lib/. A tree with only such programs brings its lib/ itself, too.
    let on_stick = |h: &[u8]| interp(h).is_some_and(|i| i.starts_with("/boot/BITSOS2/"));
    let programs: Vec<bool> = heads.iter().filter(|(_, _, h)| is_dynamic(h)).map(|(_, _, h)| on_stick(h)).collect();
    let own_loader = !programs.is_empty() && programs.iter().all(|&s| s);
    for (rel, f, head) in heads {
        let found = if is_dynamic(&head) {
            if on_stick(&head) {
                continue;
            }
            ldd_report(f, &[])
        } else if own_loader {
            continue;
        } else if is_shared_lib(&head) && (rel.starts_with(&format!("{LIB_DIR}/")) || origin_path(f, &head)) {
            // The library's own folder through its RUNPATH; the folder above it too: a library in a subfolder is a
            // plugin of the program in that folder, whose libraries are loaded before it (Firebird's program/intl/
            // libfbintl.so links program/libfbclient.so.2). Found there, a need is the tree's own and stays out.
            // WN-1: its own folder below lib/ too: Wine's lib/wine/x86_64-unix/*.so link ntdll.so by name, which Wine
            // has loaded from that folder before it loads them (the loader takes a loaded soname).
            let above = f.parent().and_then(Path::parent).filter(|p| p.starts_with(src) && *p != src);
            let own = f.parent().filter(|p| rel.starts_with(&format!("{LIB_DIR}/")) && *p != own_lib);
            ldd_report(f, &[own_lib.as_path()].into_iter().chain(own).chain(above).collect::<Vec<_>>())
        } else {
            continue;
        };
        let (found, not_found) = found.map_err(|e| format!("{rel}: {e}"))?;
        // A need another tree carries is loaded from that tree on V2 (and may be a version the host has not).
        if let Some(name) = not_found.iter().find(|n| !carried(n)) {
            return Err(format!("{rel}: {}", no_host_lib(name)));
        }
        for (so, real) in found {
            if !have.contains(&so) && !real.starts_with(&inside) && !carried(&so) {
                want.entry(so).or_insert(real);
            }
        }
    }
    Ok(want.into_iter().collect())
}

/// The host directories of other staged trees that V2's loader searches for this tree's libraries: every
/// `/boot/BITSOS2/<tree>/<dir>` an ELF file of the tree names in its DT_RPATH or DT_RUNPATH, and the folder of a
/// PT_INTERP there (that loader's own lib/), mapped to `<staged tree>/<dir>`. A DT_RPATH of a program applies to every
/// library it loads, so the set is the whole tree's (Xwayland: bin/Xwayland's RPATH and the tree's `run` both name
/// xwayland/lib then mesa/lib; the clients run through `run` on the Mesa loader with the same --library-path).
/// Names of trees the manifest does not stage reach nothing.
fn reached_trees<'a>(inside: &Path, heads: impl Iterator<Item = (&'a Path, &'a [u8])>, staged: &BTreeMap<String, PathBuf>) -> Vec<PathBuf> {
    let mut dirs: BTreeSet<PathBuf> = BTreeSet::new();
    for (f, head) in heads {
        let mut paths: Vec<String> = search_paths(f, head).map(|p| p.split(':').map(String::from).collect()).unwrap_or_default();
        if let Some(i) = interp(head) {
            paths.extend(Path::new(&i).parent().map(|p| p.to_string_lossy().into_owned()));
        }
        for p in paths {
            let Some(rest) = p.strip_prefix(STICK_TREES) else { continue };
            let (name, sub) = rest.split_once('/').unwrap_or((rest, ""));
            let Some(src) = staged.get(&name.to_lowercase()) else { continue };
            let Some(src) = report(std::fs::canonicalize(src), || format!("cannot resolve the staged tree {}", src.display())) else { continue };
            if src != inside {
                dirs.insert(src.join(sub.trim_end_matches('/')));
            }
        }
    }
    dirs.into_iter().collect()
}

/// LO-1: whether the 64-bit ELF `f` (its first bytes in `head`) has a RUNPATH or RPATH naming `$ORIGIN`.
fn origin_path(f: &Path, head: &[u8]) -> bool {
    search_paths(f, head).is_some_and(|p| {
        p.split(':').any(|d| d.starts_with("$ORIGIN") || d.starts_with("${ORIGIN}"))
    })
}

/// The DT_RUNPATH (else DT_RPATH) string of a little-endian 64-bit ELF: the dynamic section from PT_DYNAMIC, the
/// string table's address from DT_STRTAB mapped to a file offset through the PT_LOAD headers. Reads only those parts.
/// None: no such string, or not an ELF this reads; a file that cannot be read is reported and counts the same.
fn search_paths(f: &Path, head: &[u8]) -> Option<String> {
    use std::os::unix::fs::FileExt;
    if head.len() < 64 || !head.starts_with(b"\x7fELF") || head[4] != 2 || head[5] != 1 {
        return None;
    }
    let file = report(std::fs::File::open(f), || format!("cannot open {}", f.display()))?;
    let u64_in = le64;
    let u32_in = |b: &[u8], o: usize| b.get(o..)?.first_chunk().map(|c| u32::from_le_bytes(*c));
    let u16_at = |o: usize| u16::from_le_bytes([head[o], head[o + 1]]) as usize;
    let phoff = u64_in(head, 0x20)? as usize;
    let (ent, num) = (u16_at(0x36), u16_at(0x38));
    // (type, offset, vaddr, filesz) of each program header.
    let phs: Vec<(u32, u64, u64, u64)> = (0..num)
        .filter_map(|i| {
            let o = phoff.checked_add(i.checked_mul(ent)?)?;
            Some((u32_in(head, o)?, u64_in(head, o + 8)?, u64_in(head, o + 16)?, u64_in(head, o + 32)?))
        })
        .collect();
    let &(_, dyn_off, _, dyn_len) = phs.iter().find(|p| p.0 == 2)?;
    // A dynamic section is a few hundred bytes; a bigger one is not an ELF this reads.
    if dyn_len > 64 << 10 {
        return None;
    }
    let mut dynamic = vec![0u8; dyn_len as usize];
    elf_read(f, file.read_exact_at(&mut dynamic, dyn_off))?;
    let (mut strtab, mut runpath, mut rpath) = (None, None, None);
    for e in dynamic.chunks_exact(16) {
        let (tag, val) = (u64_in(e, 0)?, u64_in(e, 8)?);
        match tag {
            0 => break,
            5 => strtab = Some(val),
            15 => rpath = Some(val),
            29 => runpath = Some(val),
            _ => {}
        }
    }
    let at = strtab?;
    let &(_, off, vaddr, _) = phs.iter().find(|p| p.0 == 1 && p.2 <= at && at < p.2.saturating_add(p.3))?;
    let start = (at - vaddr + off).checked_add(runpath.or(rpath)?)?;
    let mut s = vec![0u8; 4096];
    let n = elf_read(f, file.read_at(&mut s, start))?;
    let s = &s[..n];
    let end = s.iter().position(|&b| b == 0)?;
    Some(String::from_utf8_lossy(&s[..end]).into_owned())
}

/// A read an ELF's headers ask for: past the file's end is an ELF this does not read (None); any other error is
/// reported and counts the same.
fn elf_read<T>(f: &Path, r: std::io::Result<T>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => None,
        Err(e) => {
            warn(&format!("cannot read {}", f.display()), &e);
            None
        }
    }
}

/// The first 64 KiB of a file: enough for the ELF and program headers `is_dynamic` reads (never the whole of a
/// 124 MB library). A tree file that cannot be read is an error: its libraries would be missing from the stick.
fn read_head(f: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut b = Vec::new();
    std::fs::File::open(f).and_then(|file| file.take(64 << 10).read_to_end(&mut b)).map_err(|e| format!("{}: {e}", f.display()))?;
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::ldd;

    #[test]
    fn names() {
        for ok in ["brave", "libreoffice", "my-app_2", "a.b"] {
            assert!(name_ok(ok), "{ok}");
        }
        for bad in ["", ".", "..", ".hidden", "bin", "Bin", "SYS", "home", "stick.id", "Config.Txt", "a b", "a/b", "a:b", "x.", "a\\b", "a*"] {
            assert!(!name_ok(bad), "{bad}");
        }
    }

    fn scratch(what: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("xt-tree-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Made honest: a tree folder or file that cannot be read is an error, not files or libraries left out.
    #[test]
    fn an_unreadable_tree_part_is_an_error() {
        let d = scratch("shut");
        crate::util::unreadable_dir(&d.join("lib"));
        assert!(files(&d).unwrap_err().contains("lib"), "its files would be missing from the stick");
        std::fs::set_permissions(d.join("lib"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::write(d.join("lib/a.so"), "x").unwrap();
        assert_eq!(read_head(&d.join("lib/a.so")), Ok(b"x".to_vec()));
        crate::util::unreadable(&d.join("lib/a.so"));
        assert!(read_head(&d.join("lib/a.so")).unwrap_err().contains("a.so"));
        crate::util::unstick(&d);
    }

    #[test]
    fn walks_sorted_and_refuses_fat_clashes() {
        let d = scratch("walk");
        std::fs::create_dir_all(d.join("app/content/fonts")).unwrap();
        std::fs::create_dir_all(d.join("empty")).unwrap();
        std::fs::write(d.join("loader"), b"x").unwrap();
        std::fs::write(d.join("app/content/fonts/B.ttf"), b"b").unwrap();
        std::fs::write(d.join("app/content/fonts/a.ttf"), b"a").unwrap();
        let f: Vec<String> = files(&d).unwrap().into_iter().map(|(r, _)| r).collect();
        assert_eq!(f, ["app/content/fonts/B.ttf", "app/content/fonts/a.ttf", "loader"]);
        std::fs::write(d.join("app/content/fonts/b.ttf"), b"c").unwrap();
        let e = files(&d).unwrap_err();
        assert!(e.contains("same name on FAT"), "{e}");
        std::fs::remove_file(d.join("app/content/fonts/b.ttf")).unwrap();
        std::fs::write(d.join("app/with space"), b"s").unwrap();
        assert!(files(&d).unwrap_err().contains("not safe"));
        std::fs::remove_file(d.join("app/with space")).unwrap();
        assert!(files(&d.join("loader")).is_err(), "a file is not a tree");
        // A directory and a file that differ only in case are one name on FAT too.
        std::fs::create_dir_all(d.join("app/Foo")).unwrap();
        std::fs::write(d.join("app/Foo/x"), b"x").unwrap();
        std::fs::write(d.join("app/foo"), b"f").unwrap();
        assert!(files(&d).unwrap_err().contains("same name on FAT"));
        std::fs::remove_file(d.join("app/foo")).unwrap();
        std::fs::remove_dir_all(d.join("app/Foo")).unwrap();
        // 255 UTF-16 units fit a FAT long name, 256 do not; a character outside the BMP counts twice.
        let long = "a".repeat(255);
        std::fs::write(d.join(&long), b"l").unwrap();
        assert!(files(&d).unwrap().iter().any(|(r, _)| r == &long));
        std::fs::remove_file(d.join(&long)).unwrap();
        // Longer names cannot come from a Linux host (NAME_MAX is 255 bytes), so the rule is checked directly.
        assert!(!component_ok(&"a".repeat(256)));
        assert!(!component_ok(&format!("{}\u{1F600}", "a".repeat(254))));
        assert!(component_ok(&format!("{}\u{1F600}", "a".repeat(253))));
        // A link is followed: the file it names is copied under the link's name; a dangling one fails.
        std::os::unix::fs::symlink(d.join("loader"), d.join("app/link")).unwrap();
        let f = files(&d).unwrap();
        let (_, host) = f.iter().find(|(r, _)| r == "app/link").expect("the link is listed");
        assert_eq!(std::fs::read(host).unwrap(), b"x");
        std::fs::remove_file(d.join("app/link")).unwrap();
        std::os::unix::fs::symlink(d.join("nowhere"), d.join("app/dangling")).unwrap();
        assert!(files(&d).unwrap_err().contains("dangling"));
        std::fs::remove_file(d.join("app/dangling")).unwrap();
        // A link loop ends at the depth limit.
        std::os::unix::fs::symlink(&d, d.join("app/loop")).unwrap();
        assert!(files(&d).unwrap_err().contains("deeper than"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A host program in a tree: the libraries the set has stay out, the others are named with their host file.
    #[test]
    fn libs_only_what_the_set_lacks() {
        let ls = std::fs::canonicalize("/usr/bin/ls").unwrap();
        assert!(super::super::have_tool("ldd"), "ldd is on every build host (glibc)");
        let d = scratch("libs");
        std::fs::copy(&ls, d.join("ls")).unwrap();
        let fs = files(&d).unwrap();
        let all: BTreeSet<String> = ldd(&ls).unwrap().into_iter().map(|(s, _)| s).collect();
        assert!(all.contains("libc.so.6"));
        let mut have = all.clone();
        let extra = all.iter().find(|s| !s.starts_with("ld-linux") && *s != "libc.so.6").cloned();
        if let Some(x) = &extra {
            have.remove(x);
        }
        let got: Vec<String> = libs(&d, &fs, &have, &BTreeMap::new()).unwrap().into_iter().map(|(s, _)| s).collect();
        assert_eq!(got, extra.into_iter().collect::<Vec<_>>());
        assert!(libs(&d, &fs, &all, &BTreeMap::new()).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// INT-W27b (WY-3 CR2): a program whose loader is another stick tree's (and the libraries next to it) brings
    /// nothing from the host, even with an empty set.
    #[test]
    fn libs_of_a_tree_on_a_stick_loader() {
        let (ls, cxx) = (std::fs::canonicalize("/usr/bin/ls").unwrap(), std::fs::canonicalize("/usr/lib/libstdc++.so.6").unwrap());
        assert!(super::super::have_tool("ldd"), "ldd is on every build host (glibc)");
        let d = scratch("stickld");
        std::fs::create_dir_all(d.join("lib")).unwrap();
        let mut elf = std::fs::read(&ls).unwrap();
        let old = interp(&elf).unwrap();
        let new = "/boot/BITSOS2/m/ld.so";
        assert!(new.len() <= old.len());
        let at = elf.windows(old.len()).position(|w| w == old.as_bytes()).unwrap();
        elf[at..at + old.len()].fill(0);
        elf[at..at + new.len()].copy_from_slice(new.as_bytes());
        assert_eq!(interp(&elf).as_deref(), Some(new));
        std::fs::write(d.join("prog"), &elf).unwrap();
        std::fs::copy(&cxx, d.join("lib/libstdc++.so.6")).unwrap();
        let fs = files(&d).unwrap();
        assert!(libs(&d, &fs, &BTreeSet::new(), &BTreeMap::new()).unwrap().is_empty());
        // A host program beside it brings its own needs (and the lib/ libraries theirs) again.
        std::fs::copy(&ls, d.join("ls")).unwrap();
        let fs = files(&d).unwrap();
        assert!(libs(&d, &fs, &BTreeSet::new(), &BTreeMap::new()).unwrap().iter().any(|(s, _)| s == "libc.so.6"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// LO-1: a library outside lib/ that finds its neighbours through RUNPATH $ORIGIN brings its needs (LibreOffice's
    /// program/), one without such a path does not; a need that is a file of the tree may be missing from its path.
    #[test]
    fn libs_of_a_library_with_origin_runpath() {
        assert!(super::super::have_tool("gcc") && super::super::have_tool("ldd"), "gcc and ldd are on every build host");
        let d = scratch("origin");
        let src = d.join("src");
        std::fs::create_dir_all(src.join("prog/intl")).unwrap();
        std::fs::write(src.join("m.c"), "#include <math.h>\ndouble f(double x) { return cos(x); }\n").unwrap();
        std::fs::write(src.join("n.c"), "double f(double);\ndouble g(double x) { return f(x); }\n").unwrap();
        let cc = |args: &[&str]| {
            let o = std::process::Command::new("gcc").args(args).current_dir(&src).output().unwrap();
            assert!(o.status.success(), "gcc {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        let t = d.join("tree");
        std::fs::create_dir_all(t.join("prog/intl")).unwrap();
        let near = t.join("prog/libm-user.so");
        cc(&["-shared", "-fPIC", "-o", near.to_str().unwrap(), "m.c", "-lm", "-Wl,-rpath,$ORIGIN"]);
        let have: BTreeSet<String> = ["libc.so.6", "ld-linux-x86-64.so.2"].into_iter().map(String::from).collect();
        let head = read_head(&near).unwrap();
        let rp = search_paths(&near, &head);
        assert!(rp.as_deref().is_some_and(|p| p.contains("$ORIGIN")), "{rp:?}");
        assert!(origin_path(&near, &head));
        let got: Vec<String> = libs(&t, &files(&t).unwrap(), &have, &BTreeMap::new()).unwrap().into_iter().map(|(s, _)| s).collect();
        assert_eq!(got, ["libm.so.6"]);
        // In a subfolder, its $ORIGIN does not reach libm-user.so in the folder above: as Firebird's intl/ library
        // there, that is the tree's own (its host program loaded it first).
        let deep = t.join("prog/intl/libn.so");
        cc(&["-shared", "-fPIC", "-o", deep.to_str().unwrap(), "n.c", "-L", t.join("prog").to_str().unwrap(), "-lm-user", "-Wl,-rpath,$ORIGIN"]);
        let got: Vec<String> = libs(&t, &files(&t).unwrap(), &have, &BTreeMap::new()).unwrap().into_iter().map(|(s, _)| s).collect();
        assert_eq!(got, ["libm.so.6"]);
        // The same name in an unrelated folder of the tree is no excuse: neither its folder, its RUNPATH nor the
        // folder above reaches it, so the library cannot be loaded and the tree is refused.
        std::fs::create_dir_all(t.join("other")).unwrap();
        std::fs::rename(&near, t.join("other/libm-user.so")).unwrap();
        let e = libs(&t, &files(&t).unwrap(), &have, &BTreeMap::new()).unwrap_err();
        assert!(e.contains("libm-user.so"), "{e}");
        std::fs::rename(t.join("other/libm-user.so"), &near).unwrap();
        // Without an $ORIGIN path a library outside lib/ is not looked at.
        std::fs::remove_file(&deep).unwrap();
        cc(&["-shared", "-fPIC", "-o", near.to_str().unwrap(), "m.c", "-lm"]);
        assert!(!origin_path(&near, &read_head(&near).unwrap()));
        assert!(libs(&t, &files(&t).unwrap(), &have, &BTreeMap::new()).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// WN-1: a library in a folder below lib/ finds a neighbour of that folder (Wine's x86_64-unix/win32u.so and
    /// ntdll.so), which is the tree's own; the same need from a library outside lib/ (and without $ORIGIN) is not
    /// looked at, and a neighbour that is gone is an error.
    #[test]
    fn libs_of_a_library_below_lib_find_their_folder() {
        assert!(super::super::have_tool("gcc") && super::super::have_tool("ldd"), "gcc and ldd are on every build host");
        let d = scratch("below-lib");
        let (b, t) = (d.join("build"), d.join("tree"));
        let unix = t.join("lib/wine/x86_64-unix");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::create_dir_all(&unix).unwrap();
        std::fs::write(b.join("nt.c"), "int nt(void) { return 1; }\n").unwrap();
        std::fs::write(b.join("w.c"), "#include <math.h>\nint nt(void);\ndouble w(double x) { return cos(x) + nt(); }\n").unwrap();
        let cc = |args: &[&str]| {
            let o = std::process::Command::new("gcc").args(args).current_dir(&b).output().unwrap();
            assert!(o.status.success(), "gcc {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        let nt = unix.join("libnt.so");
        cc(&["-shared", "-fPIC", "-o", nt.to_str().unwrap(), "nt.c", "-Wl,-soname,libnt.so"]);
        cc(&["-shared", "-fPIC", "-o", unix.join("w.so").to_str().unwrap(), "w.c", "-L", unix.to_str().unwrap(), "-lnt", "-lm"]);
        let have: BTreeSet<String> = ["libc.so.6", "ld-linux-x86-64.so.2"].into_iter().map(String::from).collect();
        let got: Vec<String> = libs(&t, &files(&t).unwrap(), &have, &BTreeMap::new()).unwrap().into_iter().map(|(s, _)| s).collect();
        assert_eq!(got, ["libm.so.6"]);
        std::fs::rename(&nt, b.join("libnt.so")).unwrap();
        let e = libs(&t, &files(&t).unwrap(), &have, &BTreeMap::new()).unwrap_err();
        assert!(e.contains("needs libnt.so, which this host does not have"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A need of a tree's library that another staged tree carries, in a folder the library's RUNPATH names on the
    /// stick (Xwayland's libGLX_mesa.so.0 and the Mesa tree's libgallium), is that tree's: no error although the host
    /// lacks it, and nothing copied, even for a need the host has. One that no reached tree carries stays an error.
    #[test]
    fn libs_carried_by_another_tree() {
        assert!(super::super::have_tool("gcc") && super::super::have_tool("ldd"), "gcc and ldd are on every build host");
        let d = scratch("carried");
        let (b, t, m) = (d.join("build"), d.join("x"), d.join("m"));
        for dir in [&b, &t.join("lib"), &m.join("lib")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(b.join("need.c"), "int need(void) { return 1; }\n").unwrap();
        std::fs::write(b.join("user.c"), "#include <math.h>\nint need(void);\ndouble user(double x) { return cos(x) + need(); }\n").unwrap();
        let cc = |args: &[&str]| {
            let o = std::process::Command::new("gcc").args(args).current_dir(&b).output().unwrap();
            assert!(o.status.success(), "gcc {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        cc(&["-shared", "-fPIC", "-o", "libneed.so", "need.c", "-Wl,-soname,libneed.so"]);
        let user = t.join("lib/libuser.so");
        cc(&["-shared", "-fPIC", "-o", user.to_str().unwrap(), "user.c", "-L.", "-lneed", "-lm", "-Wl,-rpath,/boot/BITSOS2/m/lib"]);
        let have: BTreeSet<String> = ["libc.so.6", "ld-linux-x86-64.so.2"].into_iter().map(String::from).collect();
        let staged = |name: &str| BTreeMap::from([(name.to_string(), m.clone())]);
        let fs = files(&t).unwrap();
        // Nobody carries libneed.so: the host has none, so the tree is refused.
        let e = libs(&t, &fs, &have, &BTreeMap::new()).unwrap_err();
        assert!(e.contains("needs libneed.so, which this host does not have"), "{e}");
        // A staged tree the RUNPATH does not name does not count, nor one whose lib/ lacks the file.
        assert!(libs(&t, &fs, &have, &staged("other")).unwrap_err().contains("libneed.so"));
        assert!(libs(&t, &fs, &have, &staged("m")).unwrap_err().contains("libneed.so"));
        // The m tree carries it: found there on V2; libm.so.6 still comes from the host.
        std::fs::copy(b.join("libneed.so"), m.join("lib/libneed.so")).unwrap();
        let got: Vec<String> = libs(&t, &fs, &have, &staged("m")).unwrap().into_iter().map(|(s, _)| s).collect();
        assert_eq!(got, ["libm.so.6"]);
        // Once the m tree carries libm.so.6 too, the host's copy would only shadow it.
        std::fs::write(m.join("lib/libm.so.6"), b"m tree").unwrap();
        assert!(libs(&t, &fs, &have, &staged("m")).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// BR-2: a shared library the stage put into lib/ (a dlopened one) brings its needs; one of them that the tree's
    /// lib/ has already is taken from there; a library outside lib/ is the tree's own business.
    #[test]
    fn libs_of_a_dlopened_library() {
        let (cxx, gcc) = (std::fs::canonicalize("/usr/lib/libstdc++.so.6").unwrap(), std::fs::canonicalize("/usr/lib/libgcc_s.so.1").unwrap());
        assert!(super::super::have_tool("ldd"), "ldd is on every build host (glibc)");
        assert!(super::super::is_shared_lib(&read_head(&cxx).unwrap()));
        let ls = std::fs::canonicalize("/usr/bin/ls").expect("the build host is a glibc Linux with coreutils (this test cannot run without it)");
        assert!(!super::super::is_shared_lib(&read_head(&ls).unwrap()), "a PIE program is not a library");
        let d = scratch("dlopened");
        std::fs::create_dir_all(d.join("lib")).unwrap();
        std::fs::create_dir_all(d.join("other")).unwrap();
        std::fs::copy(&cxx, d.join("other/libstdc++.so.6")).unwrap();
        let have: BTreeSet<String> = ["libc.so.6", "ld-linux-x86-64.so.2"].into_iter().map(String::from).collect();
        assert!(libs(&d, &files(&d).unwrap(), &have, &BTreeMap::new()).unwrap().is_empty(), "outside lib/");
        std::fs::copy(&cxx, d.join("lib/libstdc++.so.6")).unwrap();
        let got: Vec<String> = libs(&d, &files(&d).unwrap(), &have, &BTreeMap::new()).unwrap().into_iter().map(|(s, _)| s).collect();
        assert!(got.contains(&"libm.so.6".to_string()) && got.contains(&"libgcc_s.so.1".to_string()), "{got:?}");
        std::fs::copy(&gcc, d.join("lib/libgcc_s.so.1")).unwrap();
        let got: Vec<String> = libs(&d, &files(&d).unwrap(), &have, &BTreeMap::new()).unwrap().into_iter().map(|(s, _)| s).collect();
        assert!(got.contains(&"libm.so.6".to_string()) && !got.contains(&"libgcc_s.so.1".to_string()), "{got:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
