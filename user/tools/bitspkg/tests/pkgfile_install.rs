//! PK-F: a program installed from a package file Georg opens. The file goes through the same install as a package
//! of the sources (its `.pkgs` entry, the root tree, the manifest, the kept old version, removal); it may not hide a
//! package the loaded lists know, only a newer file updates it, and the mirrors' check leaves it alone.
mod common;

use bitspkg::kind::Kind;
use bitspkg::repo::apply::{self, Target};
use bitspkg::repo::download::Fetcher;
use bitspkg::repo::localpkg::{self, FILE_REPO};
use bitspkg::repo::refresh;
use bitspkg::repo::sources::{Config, Level, Sig, Source};
use bitspkg::repo::update;
use bitspkg::store::Store;
use common::mirror::{SHA, files_db, put, tar_gz};
use common::pkgfile::{self, M};
use common::{run, tmp};
use std::path::{Path, PathBuf};

/// One source `fixture`, nothing fetched yet (no list loaded).
fn config() -> Config {
    let src = Source { name: "fixture".into(), servers: vec!["http://fix/none/$repo".into()], sig_db: Sig::Optional, sig_pkg: Sig::Required, keyring: "archlinux".into() };
    Config { level: Level::V3, sources: vec![src], origin: "test".into(), space_max_gb: None, updates: Default::default() }
}

/// The same source as a file for the command line.
fn sources_file(root: &Path) -> PathBuf {
    let p = root.join("sources.toml");
    put(&p, b"cpu_level = \"v3\"\n\n[[source]]\nname = \"fixture\"\nservers = [\"http://fix/none/$repo\"]\nsig_db = \"optional\"\n");
    p
}

/// `fixture`'s list loaded, knowing the packages `pkgs` (name, version), each a command in usr/bin.
fn load_list(root: &Path, pkgs: &[(&str, &str)]) {
    let sync = refresh::sync_dir(root);
    let desc: Vec<(String, String)> = pkgs
        .iter()
        .map(|(n, v)| (format!("{n}-{v}/desc"), format!("%FILENAME%\n{n}-{v}-x86_64.pkg.tar.zst\n\n%NAME%\n{n}\n\n%VERSION%\n{v}\n\n%ARCH%\nx86_64\n\n%CSIZE%\n10\n\n%ISIZE%\n20\n\n%SHA256SUM%\n{SHA}\n\n")))
        .collect();
    put(&sync.join("fixture.db"), &tar_gz(&desc));
    let libs: Vec<[String; 1]> = pkgs.iter().map(|(n, _)| [format!("usr/lib/{n}/lib{n}.so")]).collect();
    let refs: Vec<[&str; 1]> = libs.iter().map(|[l]| [l.as_str()]).collect();
    let rows: Vec<(&str, &str, &str, &[&str])> = pkgs.iter().zip(&refs).map(|((n, v), l)| (*n, *v, SHA, l.as_slice())).collect();
    put(&sync.join("fixture.files"), &files_db(&rows));
}

/// Never starts: any download fails at once.
fn no_fetch() -> Fetcher {
    Fetcher { exe: "/nonexistent/fetch".into(), drop_to: None, timeout: 1, max_time: 1 }
}

/// `bytes` as `<dir>/<name>-<version>-x86_64.pkg.tar.zst`.
fn file(dir: &Path, name: &str, version: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join("in").join(format!("{name}-{version}-x86_64.pkg.tar.zst"));
    put(&p, bytes);
    p
}

/// The install of the file at `p` through the library, as bitspkgd does it.
fn install(st: &Store, cfg: &Config, p: &Path) -> apply::Report {
    let facts = localpkg::inspect(p, p.file_name().unwrap().to_str().unwrap(), 1 << 30).unwrap_or_else(|e| panic!("{e}"));
    apply::install_target(st, cfg, Target::File(p, &facts), &[], &no_fetch())
}

fn refusal(p: &Path) -> String {
    match localpkg::inspect(p, p.file_name().unwrap().to_str().unwrap(), 1 << 30) {
        Ok(f) => panic!("{} read as a package: {f:?}", p.display()),
        Err(e) => e.text,
    }
}

/// The whole way on the command line: the file installed (said to be no Arch package), listed with its version,
/// its command run through the program's `current` tree (what bitsrun starts), the file left where it was, removed.
#[test]
fn a_file_is_installed_listed_run_and_removed() {
    let r = tmp("pkgfile-cli");
    let s = sources_file(&r);
    let f = file(&r, "pfdemo", "1.0-1", &pkgfile::program("pfdemo", "1.0-1", "X-BitsOS-Window=pfdemo\n", ""));
    let (code, out, err) = run(&r, &["--settings", "none", "install", f.to_str().unwrap(), "--sources", s.to_str().unwrap()], None);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("nicht aus den Arch-Quellen, keine Signatur prüft sie"), "{out}");
    assert!(out.contains("keine Paketquelle geladen"), "no list loaded is said: {out}");
    assert!(out.contains("Installiert: pfdemo 1.0-1+1"), "{out}");
    assert!(f.is_file(), "Georg's file stays where it was");
    let copies = std::fs::read_dir(localpkg::copies_dir(&r)).expect("the file was read into a copy").count();
    assert_eq!(copies, 0, "the copy that was installed is gone");
    let (_, list, _) = run(&r, &["--settings", "none", "list"], None);
    assert!(list.lines().any(|l| l.starts_with("pfdemo current 1.0-1+1 ")), "{list}");
    let st = Store::new(&r);
    let m = st.manifest("pfdemo", "1.0-1+1").unwrap();
    assert!(localpkg::from_file(&m), "{m:?}");
    assert_eq!(m.top_origin().map(|o| (o.repo.as_str(), o.version.as_str())), Some((FILE_REPO, "1.0-1")));
    let desktop = r.join("apps/pfdemo/current").join(&m.launch.first().expect("its starter").desktop);
    assert!(std::fs::read_to_string(&desktop).unwrap().contains("X-BitsOS-Window=pfdemo"), "bitsrun reads the key there");
    let cmd = r.join("apps/pfdemo/current/root/usr/bin/pfdemo");
    let o = std::process::Command::new("sh").arg(&cmd).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "pfdemo 1.0-1\n");
    let (code, out, err) = run(&r, &["--settings", "none", "remove", "pfdemo"], None);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!r.join("apps/pfdemo").exists(), "{out}");
}

/// A file named like a package the loaded lists know is refused before anything is unpacked, also when it would
/// only become the same program folder; a package of the sources never takes the place of a file's program.
#[test]
fn a_name_the_lists_know_is_refused() {
    let r = tmp("pkgfile-shadow");
    let st = Store::new(&r);
    let cfg = config();
    load_list(&r, &[("pfdemo", "0.9-1")]);
    let f = file(&r, "pfdemo", "1.0-1", &pkgfile::program("pfdemo", "1.0-1", "", ""));
    let rep = install(&st, &cfg, &f);
    let e = rep.refused.expect("a shadowing file is refused");
    assert_eq!(e.kind, Kind::Conflict, "{e}");
    assert!(e.text.contains("heißt wie fixture/pfdemo der Paketquellen"), "{e}");
    assert!(!r.join("apps/pfdemo").exists() && !r.join("apps/.pkgs/pfdemo").exists());
    // Another name, the same program folder: `libsigc++` of the list becomes `libsigcplusplus`.
    let r = tmp("pkgfile-shadow-folder");
    let st = Store::new(&r);
    load_list(&r, &[("libsigc++", "3.6-1")]);
    let f = file(&r, "libsigcplusplus", "1.0-1", &pkgfile::program("libsigcplusplus", "1.0-1", "", ""));
    let e = install(&st, &cfg, &f).refused.expect("a file taking a listed package's folder is refused");
    assert_eq!(e.kind, Kind::Conflict, "{e}");
    assert!(e.text.contains("heißt wie fixture/libsigc++ der Paketquellen"), "{e}");
    assert!(!r.join("apps/libsigcplusplus").exists());
}

/// The file is read once into a copy of its own, and that copy is what is checked and installed: two copies of one
/// file never share a name, a read that is refused leaves none, a file larger than the volume's room is refused
/// before a byte is written, a file that changed size while it was read is refused, and a read nobody waits for
/// any more stops.
#[test]
fn a_file_is_read_once_into_its_own_copy() {
    let r = tmp("pkgfile-copy");
    let bytes = pkgfile::program("pfdemo", "1.0-1", "", "");
    let len = bytes.len() as u64;
    let name = "pfdemo-1.0-1-x86_64.pkg.tar.zst";
    let dir = localpkg::copies_dir(&r);
    let open = |b: &[u8]| Box::new(std::io::Cursor::new(b.to_vec())) as Box<dyn std::io::Read>;
    let yes = || Box::new(|_| true) as Box<dyn FnMut(u64) -> bool>;
    let count = || std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
    let (a, fa) = localpkg::take_copy(open(&bytes), len, name, &dir, 1 << 30, yes()).unwrap_or_else(|e| panic!("{e}"));
    let (b, _) = localpkg::take_copy(open(&bytes), len, name, &dir, 1 << 30, yes()).unwrap_or_else(|e| panic!("{e}"));
    assert_ne!(a, b);
    assert_eq!(std::fs::read(&a).unwrap(), bytes);
    assert_eq!((fa.sha256.as_str(), fa.bytes), (bitspkg::fsx::hash_file(&a).unwrap().0.as_str(), len));
    let e = localpkg::take_copy(open(b"\x28\xb5\x2f\xfdnot zstd"), 12, name, &dir, 1 << 30, yes()).unwrap_err();
    assert!(e.text.contains("keine lesbare Paketdatei"), "{e}");
    let e = localpkg::take_copy(open(&bytes), u64::MAX / 2, name, &dir, 1 << 30, yes()).unwrap_err();
    assert!(e.kind == Kind::Space && e.text.contains("zu groß für den freien Platz"), "{e}");
    assert_eq!(count(), 2, "the refused reads left no copy");
    for said in [len + 10, len - 1] {
        let e = localpkg::take(open(&bytes), said, name, None, 1 << 30, yes()).unwrap_err();
        assert!(e.text.contains("die Datei änderte sich beim Lesen"), "{said}: {e}");
    }
    let e = localpkg::take(open(&bytes), len, name, None, 1 << 30, Box::new(|_| false)).unwrap_err();
    assert!(e.text.contains("niemand wartet mehr"), "{e}");
}

/// A higher version updates (the old one stays previous); the same or a lower version says so and changes nothing.
#[test]
fn only_a_higher_version_updates() {
    let r = tmp("pkgfile-update");
    let st = Store::new(&r);
    let cfg = config();
    let one = file(&r, "pfdemo", "1.0-1", &pkgfile::program("pfdemo", "1.0-1", "", ""));
    assert!(install(&st, &cfg, &one).refused.is_none());
    let two = file(&r, "pfdemo", "1.1-1", &pkgfile::program("pfdemo", "1.1-1", "", ""));
    let rep = install(&st, &cfg, &two);
    assert!(rep.refused.is_none(), "{}", rep.text());
    assert_eq!(st.current("pfdemo").as_deref(), Some("1.1-1+1"));
    assert_eq!(st.previous("pfdemo").as_deref(), Some("1.0-1+1"), "the old version stays");
    let o = std::process::Command::new("sh").arg(r.join("apps/pfdemo/current/root/usr/bin/pfdemo")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "pfdemo 1.1-1\n");
    for (v, how) in [("1.1-1", "dieselbe Fassung"), ("1.0-1", "älter")] {
        let e = install(&st, &cfg, &one.with_file_name(format!("pfdemo-{v}-x86_64.pkg.tar.zst"))).refused.expect("not newer: refused");
        assert_eq!(e.kind, Kind::Policy, "{e}");
        assert!(e.text.contains(&format!("schon in Fassung 1.1-1 installiert; {v} ist {how}")), "{e}");
    }
    assert_eq!(st.current("pfdemo").as_deref(), Some("1.1-1+1"));
}

/// What the file needs comes from the loaded lists: the plan names the source's package and fetches only it.
#[test]
fn dependencies_resolve_from_the_lists() {
    let r = tmp("pkgfile-deps");
    let st = Store::new(&r);
    let cfg = config();
    load_list(&r, &[("libpfdep", "2.0-1")]);
    let f = file(&r, "pfdemo", "1.0-1", &pkgfile::program("pfdemo", "1.0-1", "", "libpfdep"));
    let rep = install(&st, &cfg, &f);
    let text = rep.lines.join("\n");
    let e = rep.refused.unwrap_or_else(|| panic!("nothing can be fetched: {text}"));
    assert_eq!(e.kind, Kind::Mirror, "{e}");
    assert!(e.text.starts_with("Download fehlgeschlagen: libpfdep:"), "{e}");
    assert!(text.contains("Download: 1 Pakete"), "only the dependency is fetched, never the file: {text}");
}

/// A file installed while no list was loaded is checked at the next load: a clash is said (the refresh and the
/// update say it), and the mirrors' check never updates a program from a file, not even to a newer package.
#[test]
fn the_mirrors_leave_a_file_program_alone_and_a_clash_is_said() {
    let r = tmp("pkgfile-mirrors");
    let st = Store::new(&r);
    let cfg = config();
    let f = file(&r, "pfdemo", "1.0-1", &pkgfile::program("pfdemo", "1.0-1", "", ""));
    assert!(install(&st, &cfg, &f).refused.is_none());
    load_list(&r, &[("other", "1.0-1")]);
    let idx = bitspkg::repo::search::indexes(&r, &cfg).0;
    assert!(localpkg::clash_lines(&st, &idx).is_empty());
    let cx = update::Ctx { st: &st, cfg: &cfg, fetcher: &no_fetch(), now: 1 };
    let rep = update::run(&cx, &[], None, true);
    assert!(rep.text().contains(&format!("pfdemo: {}", localpkg::NOT_BY_MIRRORS)), "{}", rep.text());
    assert_eq!(rep.found, 0, "{}", rep.text());

    load_list(&r, &[("pfdemo", "2.0-1")]);
    let idx = bitspkg::repo::search::indexes(&r, &cfg).0;
    assert_eq!(localpkg::clash_lines(&st, &idx), [format!("Achtung: {}", localpkg::clash_line("pfdemo", "fixture", "pfdemo"))]);
    let rep = update::run(&cx, &[], None, true);
    assert!(rep.text().contains("Achtung: pfdemo (aus einer Datei) heißt wie fixture/pfdemo"), "{}", rep.text());
    assert_eq!(rep.found, 0, "the newer package of the sources is no update of the file's program: {}", rep.text());
    let e = apply::install(&st, &cfg, "pfdemo", &[], &no_fetch()).refused.expect("the sources' package does not take its place");
    assert_eq!(e.kind, Kind::Conflict, "{e}");
    assert!(e.text.contains("ist aus einer Datei installiert"), "{e}");
    assert_eq!(st.current("pfdemo").as_deref(), Some("1.0-1+1"));
}

/// A file that is no package says so plainly: bytes that do not unpack, an archive cut short, one without
/// `.PKGINFO`, one without `.MTREE`.
#[test]
fn a_broken_archive_or_one_without_pkginfo_is_refused() {
    let r = tmp("pkgfile-broken");
    let good = pkgfile::program("pfdemo", "1.0-1", "", "");
    let mut garbage = b"\x28\xb5\x2f\xfd".to_vec();
    garbage.extend_from_slice(&[0xff; 200]);
    let e = refusal(&file(&r, "garbage", "1-1", &garbage));
    assert!(e.contains("keine lesbare Paketdatei"), "{e}");
    let e = refusal(&file(&r, "cut", "1-1", &good[..good.len() / 2]));
    assert!(e.contains("keine lesbare Paketdatei"), "{e}");
    let members = [M::Dir("usr"), M::Dir("usr/bin"), M::File("usr/bin/pfdemo", b"#!/bin/sh\n", 0o755)];
    let mt = pkgfile::mtree(&members);
    let e = refusal(&file(&r, "noinfo", "1-1", &pkgfile::archive(None, Some(&mt), &members)));
    assert!(e.contains("kein .PKGINFO im Archiv: das ist kein Programmpaket"), "{e}");
    let info = pkgfile::pkginfo("pfdemo", "1.0-1", "");
    let e = refusal(&file(&r, "nomtree", "1-1", &pkgfile::archive(Some(&info), None, &members)));
    assert!(e.contains("kein .MTREE im Archiv"), "{e}");
    let e = refusal(&file(&r, "notext", "1-1", b"just some text, no archive at all\n"));
    assert!(e.contains("keine lesbare Paketdatei") || e.contains("kein .PKGINFO"), "{e}");
}

/// A path that leaves the package's tree is refused, naming it: `..`, an absolute name, a symlink whose target
/// climbs out or is absolute, and a chain of two links that each look inside (`usr/l -> ..`, then
/// `usr/bin/x -> ../l/../..`, two levels above the package through the first).
#[test]
fn a_path_that_leaves_the_tree_is_refused() {
    let r = tmp("pkgfile-escape");
    let info = pkgfile::pkginfo("pfdemo", "1.0-1", "");
    let bin = M::File("usr/bin/pfdemo", b"#!/bin/sh\n", 0o755);
    let cases: [(&str, Vec<M>, &str); 5] = [
        ("dotdot", vec![M::File("usr/../../etc/x", b"x", 0o644)], ".."),
        ("absolute", vec![M::File("/etc/x", b"x", 0o644)], "absolut"),
        ("linkup", vec![M::Link("usr/bin/up", "../../../etc/shadow")], "außerhalb des Pakets"),
        ("linkabs", vec![M::Link("usr/bin/abs", "/etc/shadow")], "absolutes Ziel"),
        ("linkchain", vec![M::Link("usr/l", ".."), M::Link("usr/bin/x", "../l/../..")], "usr/bin/x: der Verweis ../l/../.. geht nach einem Namen"),
    ];
    for (name, bad, why) in cases {
        let mut members = vec![M::Dir("usr"), M::Dir("usr/bin"), bin.clone()];
        members.extend(bad);
        let bytes = pkgfile::archive(Some(&info), Some(&pkgfile::mtree(&members)), &members);
        let e = refusal(&file(&r, name, "1-1", &bytes));
        assert!(e.contains(why), "{name}: {e}");
    }
}
