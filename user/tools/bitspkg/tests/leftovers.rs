//! `bitspkg clean` (CR-PK-7a-4, wave 53) and `bitspkg info`'s facts (CR-PK-7a-5) on a scratch store: only
//! programs from the repositories are cleaned, only what nothing needs goes, and what cannot be read stops
//! before the first removal (wave 51).
mod common;

use bitspkg::kind::Kind;
use bitspkg::store::Store;
use bitspkg::{about, leftovers};
use common::{Tmp, Unmount, tmp};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const KEY: &str = "882DCFE48E2051D48E2562ABF3B607488DB35A47";

/// Version `1.0+n` of the repository program foot (its package `foot 1.0-n` in `.pkgs`).
fn foot(r: &Path, n: u32, with: &str) {
    let text = format!(
        "format = 2\nname = \"foot\"\nversion = \"1.0+{n}\"\nen = \"A terminal\"\n{with}\n[[origin]]\nrepo = \"fixture\"\nname = \"foot\"\nversion = \"1.0-{n}\"\nfilename = \"foot-1.0-{n}-x86_64.pkg.tar.zst\"\nsha256 = \"{SHA}\"\npackager = \"Packer <p@test>\"\nkey = \"{KEY}\"\n\n[[uses]]\npkg = \"foot\"\nversion = \"1.0-{n}\"\n\n[[permission]]\nkind = \"path\"\npath = \"/data/home/1000/Downloads\"\nwrite = true\nwhy = \"Dateien speichern\"\n"
    );
    let v = r.join(format!("apps/foot/1.0+{n}"));
    fs::create_dir_all(&v).unwrap();
    fs::write(v.join("manifest.toml"), text).unwrap();
    pkgs_entry(r, "foot", &format!("1.0-{n}"));
}

fn pkgs_entry(r: &Path, pkg: &str, v: &str) {
    let meta = r.join(format!("apps/.pkgs/{pkg}/{v}/.meta"));
    fs::create_dir_all(&meta).unwrap();
    fs::write(meta.join("files"), "bitspkg-pkgs 1\n").unwrap();
}

fn link(r: &Path, prog: &str, which: &str, v: &str) {
    let p = r.join(format!("apps/{prog}/{which}"));
    let _ = fs::remove_file(&p);
    symlink(v, p).unwrap();
}

/// A format 1 package `tool` (bitspkg build) with an old version: never cleaned.
fn tool(r: &Path) {
    for v in ["1", "2", "3"] {
        let d = r.join(format!("apps/tool/{v}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("manifest.toml"), format!("format = 1\nname = \"tool\"\nversion = \"{v}\"\n")).unwrap();
    }
    link(r, "tool", "current", "3");
    link(r, "tool", "previous", "2");
}

fn put(p: &Path, b: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, b).unwrap();
}

/// foot 1.0+1 (kept, neither current nor previous), +2 previous, +3 current; a `.pkgs` entry nobody uses; foot's
/// data folder with three cache folders and Georg's file; downloads of foot and of another package in the cache.
fn store(name: &str) -> (Tmp, Store) {
    let r = tmp(name);
    for n in 1..=3 {
        foot(&r, n, if n == 3 { "with = [\"foot-terminfo\"]\n" } else { "" });
    }
    link(&r, "foot", "current", "1.0+3");
    link(&r, "foot", "previous", "1.0+2");
    pkgs_entry(&r, "stale", "1-1");
    tool(&r);
    fs::create_dir_all(r.join("apps/.store")).unwrap();
    let data = r.join("data/appdata/foot");
    put(&data.join("cache/a"), b"12345");
    put(&data.join(".cache/b"), b"123");
    put(&data.join("sub/GPUCache/c"), b"1");
    put(&data.join("mine.txt"), b"Georgs Datei");
    let cache = r.join("data/bitspkg/cache");
    put(&cache.join("foot-1.0-3-x86_64.pkg.tar.zst"), b"pkgpkgpkg");
    put(&cache.join("foot-1.0-3-x86_64.pkg.tar.zst.sig"), b"sig");
    put(&cache.join("other-1-1-x86_64.pkg.tar.zst"), b"other");
    put(&cache.join(".slot-1/x"), b"part");
    let st = Store::new(&r);
    // A store in use has its layout and lock file (a clean reads under the lock).
    drop(st.lock().unwrap());
    (r, st)
}

fn below(p: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(p).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

#[test]
fn a_survey_names_what_nothing_needs_and_leaves_other_packages() {
    let (r, st) = store("clean-survey");
    let all = leftovers::survey(&st, None).unwrap();
    assert_eq!(all.versions.iter().map(|v| format!("{} {}", v.prog, v.version)).collect::<Vec<_>>(), ["foot 1.0+1"], "only foot's kept version; tool is format 1");
    assert!(all.caches.is_empty(), "without a name no cache folder is touched");
    assert_eq!(all.downloads.iter().map(|d| d.0.as_str()).collect::<Vec<_>>(), [".slot-1", "foot-1.0-3-x86_64.pkg.tar.zst", "foot-1.0-3-x86_64.pkg.tar.zst.sig", "other-1-1-x86_64.pkg.tar.zst"]);
    assert!(all.skipped.iter().any(|l| l.starts_with("tool: kein Programm aus den Quellen")), "{:?}", all.skipped);
    let one = leftovers::survey(&st, Some("foot")).unwrap();
    assert_eq!(one.caches.len(), 1);
    assert_eq!(one.caches[0].dirs, [".cache", "cache", "sub/GPUCache"]);
    assert_eq!(one.downloads.iter().map(|d| d.0.as_str()).collect::<Vec<_>>(), ["foot-1.0-3-x86_64.pkg.tar.zst", "foot-1.0-3-x86_64.pkg.tar.zst.sig"], "only foot's own downloads");
    assert!(one.lines().iter().any(|l| l.contains("werden geleert")), "{:?}", one.lines());
    let e = leftovers::survey(&st, Some("tool")).err().unwrap();
    assert_eq!(e.kind, Kind::Policy, "{e:?}");
    assert_eq!(leftovers::survey(&st, Some("nope")).err().unwrap().kind, Kind::NotFound);
    assert!(r.join("apps/foot/1.0+1").is_dir() && r.join("data/bitspkg/cache/other-1-1-x86_64.pkg.tar.zst").is_file(), "a survey removes nothing");
}

/// Runs this binary's test `name` again in its own user, mount and pid namespaces with its own /proc (unshare(1),
/// no privileges): there every process is the test's own, so `clean NAME`'s in-use check (inuse.rs) reads them
/// all, and a tmpfs can be mounted. True inside (the caller does the work); outside the run inside must pass.
fn inside(name: &str) -> bool {
    if std::env::var_os("BITSPKG_TEST_NS").is_some() {
        return true;
    }
    let o = Command::new("unshare")
        .args(["--user", "--map-root-user", "--mount", "--pid", "--fork", "--mount-proc"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env("BITSPKG_TEST_NS", "1")
        .output()
        .expect("unshare(1) of util-linux runs");
    let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success() && out.contains("1 passed"), "{name} in its own namespaces (unprivileged user namespaces needed): {out}");
    false
}

#[test]
fn clean_takes_what_nothing_needs_and_a_second_run_frees_nothing() {
    if !inside("clean_takes_what_nothing_needs_and_a_second_run_frees_nothing") {
        return;
    }
    let (r, st) = store("clean-run");
    let c = leftovers::clean(&st, Some("foot")).unwrap();
    assert_eq!(below(&r.join("apps/foot")), ["1.0+2", "1.0+3", "current", "previous"], "{:?}", c.lines);
    let data = r.join("data/appdata/foot");
    for d in ["cache", ".cache", "sub/GPUCache"] {
        assert!(data.join(d).is_dir() && below(&data.join(d)).is_empty(), "{d} emptied, the folder kept");
    }
    assert!(data.join("mine.txt").is_file(), "Georg's file stays");
    assert_eq!(below(&r.join("data/bitspkg/cache")), [".slot-1", "other-1-1-x86_64.pkg.tar.zst"], "foot's downloads went");
    assert_eq!(below(&r.join("apps/.pkgs/foot")), ["1.0-2", "1.0-3"], "the kept version's entry went with it");
    assert!(!r.join("apps/.pkgs/stale").exists(), "an entry no version uses goes");
    assert_eq!(below(&r.join("apps/tool")), ["1", "2", "3", "current", "previous"], "format 1 untouched");
    assert!(c.freed >= 9 + 3 + 5 + 3 + 1, "downloads and caches count: {c:?}");
    assert!(c.lines.iter().any(|l| l.starts_with("Alte Fassung entfernt: foot 1.0+1")), "{:?}", c.lines);
    let again = leftovers::clean(&st, Some("foot")).unwrap();
    assert_eq!(again.freed, 0, "{again:?}");
    let all = leftovers::clean(&st, None).unwrap();
    assert!(!r.join("data/bitspkg/cache").exists(), "every leftover went, and the empty folder: {all:?}");
    assert_eq!(below(&r.join("apps/tool")), ["1", "2", "3", "current", "previous"]);
}

/// Wave 51: a link or a manifest that cannot be read stops the clean before the first removal.
#[test]
fn what_cannot_be_read_stops_before_anything_goes() {
    let (r, st) = store("clean-unreadable");
    let snap = || bitspkg::snapshot::take(&r).unwrap();
    let before = snap();
    fs::remove_file(r.join("apps/foot/previous")).unwrap();
    fs::write(r.join("apps/foot/previous"), b"1.0+2").unwrap();
    let after_fault = snap();
    for name in [None, Some("foot")] {
        let e = leftovers::clean(&st, name).err().unwrap();
        assert_eq!(e.kind, Kind::Unreadable, "{e:?}");
        assert!(e.text.contains("apps/foot/previous") && e.text.ends_with("nichts gelöscht"), "{e}");
        assert_eq!(snap(), after_fault, "{name:?}: nothing removed");
    }
    link(&r, "foot", "previous", "1.0+2");
    fs::write(r.join("apps/foot/1.0+1/manifest.toml"), b"format = [").unwrap();
    let e = leftovers::clean(&st, Some("foot")).err().unwrap();
    assert!(e.kind == Kind::Unreadable && e.text.contains("1.0+1/manifest.toml"), "{e:?}");
    assert_ne!(before, snap(), "only the faults changed the store");
    assert!(r.join("apps/foot/1.0+1").is_dir() && r.join("data/bitspkg/cache/foot-1.0-3-x86_64.pkg.tar.zst").is_file());
}

/// The command line: `clean --dry-run` lists and removes nothing, `clean` takes it, `info NAME` tells the facts.
#[test]
fn the_command_line_cleans_and_tells() {
    let (r, _st) = store("clean-cli");
    let snap = || bitspkg::snapshot::take(&r).unwrap();
    let before = snap();
    let (code, out, err) = common::run(&r, &["clean", "foot", "--dry-run"], None);
    assert!(code == 0 && out.contains("foot 1.0+1: alte Fassung") && out.contains("Zwischenspeicher .cache, cache, sub/GPUCache") && out.contains("nichts gelöscht: --dry-run"), "{out}{err}");
    assert_eq!(snap(), before, "--dry-run removes nothing");
    let (code, out, err) = common::run(&r, &["info", "foot"], None);
    assert!(code == 0 && out.contains("Herkunft: fixture/foot 1.0-3, gepackt von Packer <p@test>") && out.contains("Zusätze: foot-terminfo"), "{out}{err}");
    let (code, out, err) = common::run(&r, &["clean"], None);
    assert!(code == 0 && out.contains("Alte Fassung entfernt: foot 1.0+1") && out.contains("Frei: "), "{out}{err}");
    assert_eq!(below(&r.join("apps/foot")), ["1.0+2", "1.0+3", "current", "previous"]);
    assert!(below(&r.join("data/appdata/foot/cache")) == ["a"], "without a name the caches stay");
}

/// A running program keeps its caches: a process with its working folder in the data folder stops `clean NAME`
/// before anything goes; once it ended the clean runs.
#[test]
fn a_running_program_keeps_its_caches() {
    if !inside("a_running_program_keeps_its_caches") {
        return;
    }
    let (r, st) = store("clean-running");
    let snap = || bitspkg::snapshot::take(&r).unwrap();
    let before = snap();
    let mut p = Command::new("sleep").arg("60").current_dir(r.join("data/appdata/foot/sub")).spawn().unwrap();
    let e = leftovers::clean(&st, Some("foot")).err().unwrap();
    assert_eq!(e.kind, Kind::Policy, "{e:?}");
    assert!(e.text.starts_with("foot läuft gerade (Prozess ") && e.text.contains("data/appdata/foot/sub") && e.text.contains("nichts gelöscht"), "{e}");
    assert_eq!(snap(), before, "nothing removed while it runs");
    assert!(leftovers::clean(&st, None).is_ok(), "without a name no cache is touched, so a running program is no reason");
    p.kill().unwrap();
    p.wait().unwrap();
    leftovers::clean(&st, Some("foot")).unwrap();
    assert!(below(&r.join("data/appdata/foot/cache")).is_empty());
}

/// The in-use check reads after the caches were set aside, so a program that opened a cache file after the survey
/// is seen under the file's new name in the trash, and every entry goes back where it was.
#[test]
fn a_cache_file_held_open_is_seen_after_the_move_and_goes_back() {
    if !inside("a_cache_file_held_open_is_seen_after_the_move_and_goes_back") {
        return;
    }
    let (r, st) = store("clean-held");
    let snap = || bitspkg::snapshot::take(&r).unwrap();
    let before = snap();
    let held = fs::File::open(r.join("data/appdata/foot/cache/a")).unwrap();
    let mut p = Command::new("sleep").arg("60").current_dir("/").stdin(held).spawn().unwrap();
    let e = leftovers::clean(&st, Some("foot")).err().unwrap();
    assert_eq!(e.kind, Kind::Policy, "{e:?}");
    assert!(e.text.starts_with("foot läuft gerade (Prozess ") && e.text.contains("/.trash/") && e.text.ends_with("erst das Programm beenden"), "{e}");
    assert_eq!(snap(), before, "every entry back, the trash gone");
    p.kill().unwrap();
    p.wait().unwrap();
    leftovers::clean(&st, Some("foot")).unwrap();
    assert!(below(&r.join("data/appdata/foot/cache")).is_empty());
}

/// A step after the in-use check that fails (here the downloads: the cache's `.inuse` is a folder, so it cannot be
/// opened) puts the set-aside cache entries back too, and the trash goes again.
#[test]
fn a_failed_step_after_the_move_puts_the_caches_back() {
    if !inside("a_failed_step_after_the_move_puts_the_caches_back") {
        return;
    }
    let (r, st) = store("clean-failed-step");
    fs::create_dir(r.join("data/bitspkg/cache/.inuse")).unwrap();
    let snap = || bitspkg::snapshot::take(&r).unwrap();
    let before = snap();
    let e = leftovers::clean(&st, Some("foot")).err().unwrap();
    assert_eq!(e.kind, Kind::Unreadable, "{e:?}");
    assert!(e.text.contains("cache/.inuse") && !e.text.contains("nicht zurückgelegt"), "{e}");
    assert_eq!(snap(), before, "every cache entry back, the trash gone");
    assert_eq!(fs::read(r.join("data/appdata/foot/cache/a")).unwrap(), b"12345");
    fs::remove_dir(r.join("data/bitspkg/cache/.inuse")).unwrap();
    leftovers::clean(&st, Some("foot")).unwrap();
    assert!(below(&r.join("data/appdata/foot/cache")).is_empty());
}

/// A file system mounted below a cache folder: the survey stops before anything goes, and fsx::remove_tree
/// never enters it (rename(2) would have moved the folder above it along).
#[test]
fn a_mount_below_a_cache_folder_stops_the_clean() {
    if !inside("a_mount_below_a_cache_folder_stops_the_clean") {
        return;
    }
    let (r, st) = store("clean-mount");
    let m = r.join("data/appdata/foot/cache/deep/mnt");
    fs::create_dir_all(&m).unwrap();
    let st_mount = Command::new("mount").args(["-t", "tmpfs", "none"]).arg(&m).status().unwrap();
    assert!(st_mount.success(), "tmpfs in the test's mount namespace");
    // Unmounted before the test's folder goes (`Tmp`), also when an assert below fails.
    let _mounted = Unmount(m.clone());
    put(&m.join("theirs"), b"another file system");
    let snap = || bitspkg::snapshot::take(&r).unwrap();
    let before = snap();
    let e = leftovers::clean(&st, Some("foot")).err().unwrap();
    assert_eq!(e.kind, Kind::Policy, "{e:?}");
    assert!(e.text.contains("cache/deep/mnt") && e.text.contains("anderes Dateisystem") && e.text.ends_with("nichts gelöscht"), "{e}");
    assert_eq!(snap(), before, "nothing removed");
    let e = bitspkg::fsx::remove_tree(&r.join("data/appdata/foot/cache")).unwrap_err();
    assert!(e.contains("deep/mnt") && e.contains("another file system"), "{e}");
    assert_eq!(fs::read(m.join("theirs")).unwrap(), b"another file system", "the mounted file stays");
}

/// `gc` keeps every version when `current` or `previous` cannot be read (it could name the one it would take).
#[test]
fn gc_keeps_versions_behind_an_unreadable_link() {
    let (r, st) = store("clean-gc");
    fs::remove_file(r.join("apps/foot/current")).unwrap();
    fs::write(r.join("apps/foot/current"), b"1.0+3").unwrap();
    assert!(bitspkg::remove::gc(&st).err().unwrap().contains("apps/foot/current"));
    assert_eq!(below(&r.join("apps/foot")), ["1.0+1", "1.0+2", "1.0+3", "current", "previous"]);
}

#[test]
fn info_tells_origin_signer_dates_and_permissions() {
    let (r, st) = store("about");
    let a = about::about(&st, "foot").unwrap();
    assert_eq!((a.current.as_deref(), a.previous.as_deref()), (Some("1.0+3"), Some("1.0+2")));
    let o = a.origin.as_ref().unwrap();
    assert_eq!((o.repo.as_str(), o.name.as_str(), o.version.as_str(), o.key.as_str()), ("fixture", "foot", "1.0-3", KEY));
    assert_eq!(a.signer, None, "no keyring in the scratch root");
    assert!(a.notes.iter().any(|n| n.contains("Schlüsselbund nicht lesbar")), "{:?}", a.notes);
    assert_eq!(a.permissions, ["Ordner /data/home/1000/Downloads lesen und schreiben – Dateien speichern"]);
    assert_eq!(a.dates.iter().map(|d| d.0.as_str()).collect::<Vec<_>>(), ["1.0+1", "1.0+2", "1.0+3"]);
    assert!(a.dates.iter().all(|d| d.1 > 1_700_000_000), "{:?}", a.dates);
    let lines = a.lines();
    for want in ["Herkunft: fixture/foot 1.0-3, gepackt von Packer <p@test>", "Zusätze: foot-terminfo", "Beschreibung: A terminal", about::NEEDED_BY] {
        assert!(lines.iter().any(|l| l == want), "{want}: {lines:?}");
    }
    assert!(lines.iter().any(|l| l.starts_with("Größe: Paket ") && l.contains("Daten ")), "{lines:?}");
    assert_eq!(about::about(&st, "nope").err().unwrap().kind, Kind::NotFound);
    assert_eq!(about::about(&st, "../x").err().unwrap().kind, Kind::NotFound);
    // A key the keyring no longer has is said, never guessed.
    let kr = r.join("etc/bitspkg/keyrings");
    fs::create_dir_all(&kr).unwrap();
    fs::write(kr.join("test.gpg"), b"").unwrap();
    let a = about::about(&st, "foot").unwrap();
    assert!(a.signer.is_none() && a.notes.iter().any(|n| n == &format!("Schlüssel {KEY} nicht mehr im Schlüsselbund")), "{:?}", a.notes);
    // A current link that cannot be read stops the facts (no guess which version is meant).
    fs::remove_file(r.join("apps/foot/current")).unwrap();
    fs::write(r.join("apps/foot/current"), b"x").unwrap();
    assert_eq!(about::about(&st, "foot").err().unwrap().kind, Kind::Unreadable);
}
