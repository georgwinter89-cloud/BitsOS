//! PACKAGES.md 6.5: the sources' file lists (pacman's `<repo>.files`) come with the database from the same
//! mirror, are checked as pacman checks them (their own `.files.sig` under the database's SigLevel), stay beside
//! the database with the per-package verdict in `<repo>.fidx`, and are read by the resolver before any download.
//! A stand-in for /bin/fetch serves mirror folders (common/mirror.rs). The progress sink is global: only events of
//! this binary's own source names are read from it.
mod common;

use bitspkg::kind::Kind;
use bitspkg::progress::{self, Item};
use bitspkg::repo::dbsig::DbVerifier;
use bitspkg::repo::download::Fetcher;
use bitspkg::repo::files::Listed;
use bitspkg::repo::refresh::{self, Outcome, Refresh};
use bitspkg::repo::resolve::policy::{Prefs, System};
use bitspkg::repo::resolve::{Closure, Universe};
use bitspkg::repo::search;
use bitspkg::repo::sources::{Config, Level, Sig, Source};
use common::mirror::{SHA, asked, db, fake_fetch, files_db, put};
use common::tmp;
use std::path::Path;

struct Double;
impl DbVerifier for Double {
    fn verify(&self, keyring: &str, _data: &Path, sig: &[u8]) -> Result<String, String> {
        if sig == b"GOOD" { Ok(format!("test key of {keyring}")) } else { Err("Signatur passt nicht (Testdoppel)".into()) }
    }
}

fn cfg(name: &str, servers: &[&str], sig: Sig) -> Config {
    let s = Source { name: name.into(), servers: servers.iter().map(|s| s.to_string()).collect(), sig_db: sig, sig_pkg: Sig::Required, keyring: "cachyos".into() };
    Config { level: Level::V3, sources: vec![s], origin: "test".into(), space_max_gb: None, updates: Default::default() }
}

fn outcome(root: &Path, f: &Fetcher, c: &Config) -> Outcome {
    let r = Refresh { root: root.to_path_buf(), fetcher: f, verifier: &Double, now: 1_760_100_000 };
    r.run(c).unwrap().remove(0).outcome
}

const ROWS: &[(&str, &str, i64, &str)] = &[("app", "1-1", 1_760_000_000, ""), ("units", "2-1", 1_760_000_000, ""), ("lib", "3-1", 1_760_000_000, "")];

/// A mirror folder with the database of ROWS and a `.files` where `units` is only system services.
fn mirror(dir: &Path, repo: &str) {
    put(&dir.join(format!("{repo}.db")), &db(ROWS));
    let units: &[&str] = &["usr/lib/systemd/system/u.service", "usr/share/licenses/units/LICENSE"];
    put(&dir.join(format!("{repo}.files")), &files_db(&[("app", "1-1", SHA, &["usr/bin/app"]), ("units", "2-1", SHA, units), ("lib", "3-1", SHA, &["usr/lib/liblib.so"]), ("stray", "9-1", SHA, &["usr/bin/stray"])]));
}

fn refused(o: &Outcome, want: &str, kind: Kind) {
    match o {
        Outcome::Refused(why) => assert!(why.text.contains(want) && why.kind == kind, "{want}: {why:?}"),
        o => panic!("{want}: taken: {o:?}"),
    }
}

/// A refresh takes a source's file lists with its database and checks their signature as pacman does, mirror by mirror.
#[test]
fn file_lists_come_with_the_database_and_are_checked_as_pacman_does() {
    let d = tmp("repo-files");
    let (m, root) = (d.join("mirrors"), d.join("root"));
    std::fs::create_dir_all(&root).unwrap();
    let f = fake_fetch(&d, &m);
    let sync = refresh::sync_dir(&root);

    // Required signature: a mirror without `.files.sig`, one with a bad one, one without `.files` at all; the
    // fourth is good. Each failing mirror is passed for the next, with its reason.
    for (n, files_sig) in [("a", None), ("b", Some(&b"BAD"[..])), ("c", None), ("d", Some(&b"GOOD"[..]))] {
        let dir = m.join(n).join("cx");
        mirror(&dir, "cx");
        put(&dir.join("cx.db.sig"), b"GOOD");
        if let Some(s) = files_sig {
            put(&dir.join("cx.files.sig"), s);
        }
    }
    std::fs::remove_file(m.join("c/cx/cx.files")).unwrap();
    put(&m.join("c/cx/cx.files.sig"), b"GOOD");
    for (servers, want, kind) in [
        (&["http://fix/a/$repo"][..], "Signatur der Dateilisten fehlt", Kind::Signature),
        (&["http://fix/b/$repo"][..], "Signatur der Dateilisten abgelehnt", Kind::Signature),
        (&["http://fix/c/$repo"][..], "Dateilisten fehlen (HTTP 404 Not Found)", Kind::Mirror),
    ] {
        refused(&outcome(&root, &f, &cfg("cx", servers, Sig::Required)), want, kind);
        assert!(!sync.join("cx.db").exists(), "{want}: a database without good file lists is not taken");
    }
    let all = cfg("cx", &["http://fix/a/$repo", "http://fix/b/$repo", "http://fix/c/$repo", "http://fix/d/$repo"], Sig::Required);
    assert!(matches!(outcome(&root, &f, &all), Outcome::Updated { pkgs: 3, ref mirror, .. } if mirror.contains("/d/")));
    for n in ["cx.db", "cx.files", "cx.files.sig", "cx.fidx"] {
        assert!(sync.join(n).is_file(), "{n}");
    }
    let report = std::fs::read_to_string(sync.join("last-refresh.txt")).unwrap();
    assert!(report.contains("http://fix/d/cx: Dateilisten für 3 von 3 Paketen ("), "{report}");
    assert!(report.contains("http://fix/d/cx: Signatur der Dateilisten gut (test key of cachyos)"), "{report}");
    assert!(report.contains("1 Pakete der Dateilisten passen zu keinem Paket der Datenbank"), "{report}");
    assert_eq!(refresh::read_fresh(&sync, "cx").files_sha256, bitspkg::fsx::hash_file(&sync.join("cx.files")).unwrap().0);

    // The resolver reads them from there: units is only services, app and lib are normal.
    let c = cfg("cx", &["http://fix/d/$repo"], Sig::Required);
    let (idx, missing) = search::indexes(&root, &c);
    assert!(missing.is_empty(), "{missing:?}");
    let u = Universe::new(&idx, Level::V3);
    let listed = |n: &str| u.entries[u.entry("cx", n).unwrap()].files;
    assert_eq!((listed("app"), listed("units"), listed("lib")), (Listed::Normal, Listed::System(System::Services), Listed::Normal));
    assert_eq!(Closure::resolve("units", &u, &Prefs::builtin(), &[]).refused[0].1.text, "Das ist ein Systempaket, kein Programm (besteht nur aus Systemdiensten, Hooks und Systemeinträgen)");

    // The same database again: its lists are in place, so `.files` is not fetched a second time.
    let before = asked(&d).iter().filter(|u| u.ends_with("/d/cx/cx.files")).count();
    assert!(matches!(outcome(&root, &f, &c), Outcome::Unchanged { .. }));
    assert_eq!(asked(&d).iter().filter(|u| u.ends_with("/d/cx/cx.files")).count(), before, "unchanged database, lists not fetched again");
    // A cut between the renames (a `.fidx` for another database): the load rebuilds it from the `.files`, and the
    // next refresh fetches the lists again (the freshness no longer vouches for them).
    let fp = sync.join("cx.fidx");
    let t = std::fs::read_to_string(&fp).unwrap();
    std::fs::write(&fp, t.replacen("db_sha256 ", "db_sha256 0", 1)).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    progress::set(Some(tx));
    let (idx, _) = search::indexes(&root, &c);
    progress::set(None);
    // The rebuild says again what the refresh said about the list (the stray entry), with its event.
    let rebuilt: Vec<Vec<(String, String)>> = rx.try_iter().filter_map(|i| match i {
        Item::Event(n, kv) if n == "pkg.fidx.rebuilt" && kv.iter().any(|(k, v)| k == "repo" && v == "cx") => Some(kv),
        _ => None,
    }).collect();
    assert_eq!(rebuilt.len(), 1, "{rebuilt:?}");
    assert!(rebuilt[0].iter().any(|(k, v)| k == "notes" && v.contains("1 Pakete der Dateilisten passen zu keinem Paket der Datenbank")), "{rebuilt:?}");
    assert_eq!(idx[0].1.files.as_ref().map(|l| l.count()), Ok(3));
    assert!(!std::fs::read_to_string(&fp).unwrap().contains("db_sha256 0"), "the .fidx was written again");
    let mut fr = std::fs::read_to_string(refresh::fresh_path(&sync, "cx")).unwrap();
    fr = fr.replace(&format!("files_sha256 = \"{}\"", refresh::read_fresh(&sync, "cx").files_sha256), "files_sha256 = \"\"");
    std::fs::write(refresh::fresh_path(&sync, "cx"), fr).unwrap();
    assert!(matches!(outcome(&root, &f, &c), Outcome::Unchanged { .. }));
    assert_eq!(asked(&d).iter().filter(|u| u.ends_with("/d/cx/cx.files")).count(), before + 1, "lists not vouched for: fetched again");
    assert!(!refresh::read_fresh(&sync, "cx").files_sha256.is_empty());

    // Without file lists on disk (a sync folder from before this version), every package is unknown and the plan
    // says why; nothing is left out.
    for n in ["cx.files", "cx.fidx"] {
        std::fs::remove_file(sync.join(n)).unwrap();
    }
    let (idx, _) = search::indexes(&root, &c);
    assert_eq!(idx[0].1.files.as_ref().err().map(String::as_str), Some("cx: keine Dateilisten geladen (bitspkg refresh holt sie)"));
    assert_eq!(Universe::new(&idx, Level::V3).entries.iter().map(|e| e.files).collect::<Vec<_>>(), [Listed::Unknown; 3]);

    // An optional signature (Arch): file lists without a `.sig` are taken; a `.files` that is no tar refuses
    // the mirror (the next one is tried), never the lists alone.
    let e = m.join("e/ar");
    mirror(&e, "ar");
    let g = m.join("g/ar");
    put(&g.join("ar.db"), &db(ROWS));
    put(&g.join("ar.files"), b"\x1f\x8bnot really gzip");
    let ar = cfg("ar", &["http://fix/g/$repo", "http://fix/e/$repo"], Sig::Optional);
    assert!(matches!(outcome(&root, &f, &ar), Outcome::Updated { ref mirror, .. } if mirror.contains("/e/")));
    let report = std::fs::read_to_string(sync.join("last-refresh.txt")).unwrap();
    assert!(report.contains("http://fix/g/ar: Dateilisten ar:"), "{report}");
    assert!(sync.join("ar.files").is_file() && !sync.join("ar.files.sig").exists());

    // B2: only below data/bitspkg/sync, no download folder or part file left.
    refresh::reset(&root, "cx").unwrap();
    for n in ["cx.db", "cx.files", "cx.files.sig", "cx.fidx", "cx.fresh"] {
        assert!(!sync.join(n).exists(), "reset left {n}");
    }
    let left: Vec<String> = std::fs::read_dir(&sync).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(left.iter().all(|n| !n.ends_with(".part") && !n.starts_with("download-")), "{left:?}");
}

/// A `.files` entry with the database's name and version but another `%SHA256SUM%` (another build of the same
/// version) never speaks for the database's package: its list is unknown, and the report counts it.
#[test]
fn a_list_of_another_build_under_the_same_version_is_not_taken() {
    let d = tmp("repo-files-sha");
    let (m, root) = (d.join("mirrors"), d.join("root"));
    std::fs::create_dir_all(&root).unwrap();
    let f = fake_fetch(&d, &m);
    let dir = m.join("h/sx");
    put(&dir.join("sx.db"), &db(ROWS));
    let other = "abababababababababababababababababababababababababababababababab";
    let units: &[&str] = &["usr/lib/systemd/system/u.service"];
    put(&dir.join("sx.files"), &files_db(&[("app", "1-1", SHA, &["usr/bin/app"]), ("units", "2-1", other, units), ("lib", "3-1", SHA, &["usr/lib/liblib.so"])]));
    let c = cfg("sx", &["http://fix/h/$repo"], Sig::Optional);
    assert!(matches!(outcome(&root, &f, &c), Outcome::Updated { pkgs: 3, .. }));
    let sync = refresh::sync_dir(&root);
    let report = std::fs::read_to_string(sync.join("last-refresh.txt")).unwrap();
    assert!(report.contains("http://fix/h/sx: Dateilisten für 2 von 3 Paketen ("), "{report}");
    assert!(report.contains("1 Pakete der Dateilisten passen zu keinem Paket der Datenbank"), "{report}");
    assert!(!std::fs::read_to_string(sync.join("sx.fidx")).unwrap().contains("\nunits\t"), "units has no verdict in the .fidx");
    let (idx, _) = search::indexes(&root, &c);
    let u = Universe::new(&idx, Level::V3);
    let listed = |n: &str| u.entries[u.entry("sx", n).unwrap()].files;
    assert_eq!((listed("app"), listed("units"), listed("lib")), (Listed::Normal, Listed::Unknown, Listed::Normal));
}

/// A package with an empty file list gets its own verdict, and an index of an older bitspkg is rebuilt.
#[test]
fn an_empty_list_is_its_own_verdict_and_an_older_index_is_rebuilt() {
    let pkgs: std::collections::BTreeMap<String, bitspkg::repo::syncdb::Pkg> = ["meta", "app"].iter().map(|n| (n.to_string(), bitspkg::repo::syncdb::Pkg { name: n.to_string(), version: "1-1".into(), sha256: SHA.into(), ..Default::default() })).collect();
    let data = files_db(&[("meta", "1-1", SHA, &["usr/", "usr/share/"]), ("app", "1-1", SHA, &["usr/bin/app"])]);
    let (l, _) = bitspkg::repo::files::read(std::io::Cursor::new(data), "fx", &pkgs, "d", "f").unwrap();
    assert_eq!((l.of(&pkgs["meta"]), l.of(&pkgs["app"])), (Listed::Empty, Listed::Normal));
    let text = bitspkg::repo::files::render(&l);
    assert!(text.starts_with("bitspkg-fidx 2\n") && text.contains("\nmeta\t1-1\tempty\n"), "{text}");
    assert_eq!(bitspkg::repo::files::parse(&text), Ok(l));
    // An index of the bitspkg before the verdict called empty packages normal: it is no index now, so the load
    // rebuilds it from the `.files`.
    assert!(bitspkg::repo::files::parse(&text.replacen("fidx 2", "fidx 1", 1)).is_err());
}
