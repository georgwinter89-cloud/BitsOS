//! The reads an install from the repositories decides by (cleanup-survey.md 32, 33, 34): only "not there" counts
//! as nothing; a store, version list or installed manifest that cannot be read stops the install. The faults are
//! files where folders belong and folders where files belong, so they hold for root too.

use super::*;
use std::path::PathBuf;

fn root(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bitspkg-apply-{what}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("apps")).unwrap();
    d
}

const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A format 2 version of `foot` made of the pacman packages `parts`, current.
fn installed(r: &Path, v: &str, parts: &[&str]) {
    let mut text = format!("format = 2\nname = \"foot\"\nversion = \"{v}\"\n");
    for p in parts {
        text.push_str(&format!(
            "\n[[origin]]\nrepo = \"fixture\"\nname = \"{p}\"\nversion = \"1.0-1\"\nfilename = \"{p}-1.0-1-x86_64.pkg.tar.zst\"\nsha256 = \"{SHA}\"\npackager = \"x\"\nkey = \"882DCFE48E2051D48E2562ABF3B607488DB35A47\"\n"
        ));
    }
    fs::create_dir_all(r.join("apps/foot").join(v)).unwrap();
    fs::write(r.join("apps/foot").join(v).join("manifest.toml"), text).unwrap();
    let _ = fs::remove_file(r.join("apps/foot/current"));
    std::os::unix::fs::symlink(v, r.join("apps/foot/current")).unwrap();
}

#[test]
fn the_store_is_counted_or_the_install_refused() {
    let r = root("store");
    let st = Store::new(&r);
    assert_eq!(store_bytes(&st), Ok(0), "no store yet (before the first install) is an empty one");
    fs::create_dir_all(st.content()).unwrap();
    fs::write(st.content().join("a"), b"12345").unwrap();
    fs::write(st.content().join("b.x"), b"123").unwrap();
    fs::create_dir(st.content().join("stray")).unwrap();
    assert_eq!(store_bytes(&st), Ok(8));
    fs::remove_dir_all(st.content()).unwrap();
    fs::write(st.content(), b"not a folder").unwrap();
    let e = store_bytes(&st).unwrap_err();
    assert!(e.contains("lässt sich nicht auflisten") && e.contains(".store"), "{e}");
    fs::remove_dir_all(&r).unwrap();
}

#[test]
fn a_version_list_that_cannot_be_read_stops_the_numbering() {
    let r = root("closure");
    let st = Store::new(&r);
    assert_eq!(same_closure(&st, "foot", "1.0", &[], &[]), Ok((None, 0)), "not installed: the first +1");
    installed(&r, "1.0+1", &[]);
    installed(&r, "1.0+2", &[]);
    assert_eq!(same_closure(&st, "foot", "1.0", &[], &[]), Ok((Some("1.0+2".into()), 2)));
    fs::remove_dir_all(r.join("apps/foot")).unwrap();
    fs::write(r.join("apps/foot"), b"not a folder").unwrap();
    let e = same_closure(&st, "foot", "1.0", &[], &[]).unwrap_err();
    assert!(e.text.contains("Liste der installierten Fassungen ist nicht lesbar") && e.kind == Kind::Unreadable, "{e:?}");
    fs::remove_dir_all(&r).unwrap();
}

/// CR-PK-7a-2: a version is reused only with the same Zusätze; another set is a new "+n" (its manifest records
/// them for the update).
#[test]
fn the_same_closure_needs_the_same_zusaetze() {
    let r = root("closure-with");
    let st = Store::new(&r);
    installed(&r, "1.0+1", &[]);
    let m = r.join("apps/foot/1.0+1/manifest.toml");
    let text = fs::read_to_string(&m).unwrap().replacen("version = \"1.0+1\"\n", "version = \"1.0+1\"\nwith = [\"foot-terminfo\"]\n", 1);
    fs::write(&m, text).unwrap();
    let with = ["foot-terminfo".to_string()];
    assert_eq!(same_closure(&st, "foot", "1.0", &[], &with), Ok((Some("1.0+1".into()), 1)));
    assert_eq!(same_closure(&st, "foot", "1.0", &[], &[]), Ok((None, 1)), "without the Zusatz: a new version");
    fs::remove_dir_all(&r).unwrap();
}

/// 33: a numbered version whose manifest cannot be read (a folder, garbage) stops the numbering too: it could
/// be the closure to reuse. A version folder without one (a cut) still counts its number and is never reused.
#[test]
fn a_manifest_that_cannot_be_read_stops_the_numbering() {
    let r = root("closure-manifest");
    let st = Store::new(&r);
    installed(&r, "1.0+1", &[]);
    installed(&r, "1.0+2", &[]);
    let m = r.join("apps/foot/1.0+1/manifest.toml");
    fs::remove_file(&m).unwrap();
    assert_eq!(same_closure(&st, "foot", "1.0", &[], &[]), Ok((Some("1.0+2".into()), 2)));
    fs::create_dir(&m).unwrap();
    let e = same_closure(&st, "foot", "1.0", &[], &[]).unwrap_err();
    assert!(e.text.contains("Liste der installierten Fassungen ist nicht lesbar") && e.text.contains("not a regular file"), "{e}");
    fs::remove_dir(&m).unwrap();
    fs::write(&m, b"format = [").unwrap();
    assert!(same_closure(&st, "foot", "1.0", &[], &[]).unwrap_err().text.contains("1.0+1/manifest.toml"));
    fs::remove_dir_all(&r).unwrap();
}

#[test]
fn the_installed_parts_are_read_or_the_install_stops() {
    let r = root("parts");
    let st = Store::new(&r);
    assert_eq!(installed_parts(&st, "foot"), Ok(Vec::new()), "not installed: a first install");
    installed(&r, "1.0+1", &["foot", "fcft"]);
    assert_eq!(installed_parts(&st, "foot"), Ok(vec!["foot".to_string(), "fcft".to_string()]));
    // `current` names a version whose manifest is not there: nothing installed to keep.
    fs::remove_file(r.join("apps/foot/1.0+1/manifest.toml")).unwrap();
    assert_eq!(installed_parts(&st, "foot"), Ok(Vec::new()));
    // A manifest that is no file, or no manifest.
    fs::create_dir(r.join("apps/foot/1.0+1/manifest.toml")).unwrap();
    let e = installed_parts(&st, "foot").unwrap_err();
    assert!(e.text.contains("Liste der installierten Teile ist nicht lesbar") && e.text.contains("not a regular file"), "{e}");
    fs::remove_dir(r.join("apps/foot/1.0+1/manifest.toml")).unwrap();
    fs::write(r.join("apps/foot/1.0+1/manifest.toml"), b"format = [").unwrap();
    assert!(installed_parts(&st, "foot").unwrap_err().text.contains("nicht lesbar"));
    // A `current` that names no legal version (tampered) or is no link: invalid, so no first install.
    fs::write(r.join("apps/foot/1.0+1/manifest.toml"), b"format = 2\nname = \"foot\"\nversion = \"1.0+1\"\n").unwrap();
    fs::remove_file(r.join("apps/foot/current")).unwrap();
    std::os::unix::fs::symlink("../x", r.join("apps/foot/current")).unwrap();
    let e = installed_parts(&st, "foot").unwrap_err();
    assert!(e.text.contains("nicht lesbar") && e.text.contains("names no installed version (../x)"), "{e}");
    fs::remove_file(r.join("apps/foot/current")).unwrap();
    fs::write(r.join("apps/foot/current"), b"1.0+1").unwrap();
    assert!(installed_parts(&st, "foot").unwrap_err().text.contains("apps/foot/current"));
    fs::remove_file(r.join("apps/foot/current")).unwrap();
    assert_eq!(installed_parts(&st, "foot"), Ok(Vec::new()), "no `current` at all: a first install");
    // A `current` link that cannot be read (its folder is a file).
    fs::remove_dir_all(r.join("apps/foot")).unwrap();
    fs::write(r.join("apps/foot"), b"not a folder").unwrap();
    let e = installed_parts(&st, "foot").unwrap_err();
    assert!(e.text.contains("nicht lesbar") && e.text.contains("apps/foot/current"), "{e}");
    fs::remove_dir_all(&r).unwrap();
}

/// A source `fixture` whose index holds one package, `foot 1.0-1`, needing nothing.
fn fixture(r: &Path) -> Config {
    let sync = refresh::sync_dir(r);
    fs::create_dir_all(&sync).unwrap();
    let db = sync.join("fixture.db");
    fs::write(&db, b"a database").unwrap();
    let pkg = Pkg { name: "foot".into(), version: "1.0-1".into(), base: "foot".into(), filename: "foot-1.0-1-x86_64.pkg.tar.zst".into(), csize: 10, isize: 20, sha256: SHA.into(), arch: "x86_64".into(), ..Pkg::default() };
    let db_of = crate::repo::syncdb::Db { pkgs: [("foot".to_string(), pkg)].into(), warnings: Vec::new() };
    crate::repo::index::write(&sync.join("fixture.idx"), &db_of, &fsx::hash_file(&db).unwrap().0).unwrap();
    let src = sources::Source { name: "fixture".into(), servers: Vec::new(), sig_db: sources::Sig::Required, sig_pkg: sources::Sig::Required, keyring: "archlinux".into() };
    Config { level: sources::Level::Generic, sources: vec![src], origin: "test".into(), space_max_gb: None, updates: Default::default() }
}

/// Never started: every refusal here comes before the first download.
fn no_fetch() -> Fetcher {
    Fetcher { exe: "/nonexistent/fetch".into(), drop_to: None, timeout: 1, max_time: 1 }
}

/// The store's own parts an install changes (the lock's layout aside): `.pkgs` and the program's folder.
fn store_of(r: &Path) -> Vec<(String, String)> {
    crate::snapshot::take(&r.join("apps")).unwrap().into_iter().filter(|(k, _)| k.starts_with(".pkgs") || k.starts_with("foot")).collect()
}

/// `apply::install` refused with `want` in its reason and the kind `kind`, the store as before.
fn refused(r: &Path, cfg: &Config, want: &str, kind: Kind) {
    let before = store_of(r);
    let rep = install(&Store::new(r), cfg, "foot", &[], &no_fetch());
    let e = rep.refused.unwrap_or_else(|| panic!("installed although {want}: {:?}", rep.lines));
    assert!(e.text.contains(want), "{e}");
    assert_eq!(e.kind, kind, "{e}");
    assert_eq!(store_of(r), before, "the refused install changed the store ({e})");
}

/// 32 through the install: a store that cannot be counted refuses before anything is fetched.
#[test]
fn a_repo_install_refuses_a_store_it_cannot_count() {
    let r = root("run-store");
    let cfg = fixture(&r);
    fs::write(Store::new(&r).content(), b"not a folder").unwrap();
    refused(&r, &cfg, "der Programmspeicher lässt sich nicht auflisten", Kind::Unreadable);
    fs::remove_dir_all(&r).unwrap();
}

/// 34 through the install: the installed parts that cannot be read stop the plan.
#[test]
fn a_repo_install_stops_on_installed_parts_it_cannot_read() {
    let r = root("run-parts");
    let cfg = fixture(&r);
    installed(&r, "1.0+1", &["foot"]);
    let m = r.join("apps/foot/1.0+1/manifest.toml");
    fs::remove_file(&m).unwrap();
    fs::create_dir(&m).unwrap();
    refused(&r, &cfg, "die Liste der installierten Teile ist nicht lesbar", Kind::Unreadable);
    fs::remove_dir(&m).unwrap();
    fs::write(&m, b"format = [").unwrap();
    refused(&r, &cfg, "die Liste der installierten Teile ist nicht lesbar", Kind::Unreadable);
    fs::remove_dir_all(&r).unwrap();
}

/// 31 and 33 at the `.pkgs` step: under the lock, an id that cannot be read stops the install before its first
/// change (the entries, the version folder); the package is in `.pkgs` already, so nothing is fetched.
#[test]
fn a_repo_install_stops_before_the_unpack_on_an_unreadable_id() {
    let r = root("run-id");
    let cfg = fixture(&r);
    let st = Store::new(&r);
    let meta = st.pkgs_entry("foot", "1.0-1").join(pkgs::META_DIR);
    fs::create_dir_all(&meta).unwrap();
    fs::write(meta.join("origin"), format!("sha256 {SHA}\n")).unwrap();
    fs::write(meta.join("files"), "bitspkg-pkgs 1\n").unwrap();
    fs::create_dir_all(st.pkg("foot")).unwrap();
    fs::write(st.pkg("foot").join("id"), b"x1\n").unwrap();
    refused(&r, &cfg, "the program id is no number", Kind::Other);
    assert_eq!(st.versions("foot"), Ok(Vec::new()), "no version folder made");
    fs::remove_dir_all(&r).unwrap();
}

/// The folder of another program (a mapped name meeting another's) is refused; whose folder it is is read,
/// never guessed: a manifest that cannot be read stops, only one not there lets the install go on.
#[test]
fn whose_folder_it_is_is_read_or_the_install_stops() {
    let r = root("owner");
    let st = Store::new(&r);
    let top = Planned { repo: "fixture".into(), name: "foot".into(), version: "1.0-1".into(), csize: 0, isize: 0, why: "Programm".into(), rust: false, listed: false };
    let plan = Plan { target: "foot".into(), packages: vec![top], ..Plan::default() };
    let owner = |st: &Store| program_for(st, &plan, None, &mut Report::default()).map(|(_, p)| p);
    assert_eq!(owner(&st), Ok("foot".to_string()), "not installed");
    installed(&r, "1.0+1", &["foot", "fcft"]);
    assert_eq!(owner(&st), Ok("foot".to_string()));
    installed(&r, "1.0+2", &["foot-other"]);
    let e = owner(&st).unwrap_err();
    assert!(e.text.contains("gehört schon zu einem anderen Programm (foot-other)") && e.kind == Kind::Conflict, "{e:?}");
    let m = r.join("apps/foot/1.0+2/manifest.toml");
    fs::write(&m, b"format = [").unwrap();
    assert!(owner(&st).unwrap_err().text.contains("die Liste der installierten Teile ist nicht lesbar"));
    fs::remove_file(&m).unwrap();
    assert_eq!(owner(&st), Ok("foot".to_string()), "a manifest not there: nothing to keep");
    fs::remove_dir_all(&r).unwrap();
}
