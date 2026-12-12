//! PACKAGES.md 6.7 step 1 through `bitspkg install`: the plan reads the sources' file lists before anything is
//! downloaded (a fetch that cannot even start shows nothing was fetched for the left-out package), and the check
//! of the real file list after the download stays the proof: a package whose list said "normal" but whose files
//! are only services refuses the program, naming the disagreement.
mod common;

use bitspkg::kind::Kind;
use bitspkg::repo::apply;
use bitspkg::repo::download::Fetcher;
use bitspkg::repo::refresh;
use bitspkg::repo::sources::{Config, Level, Sig, Source};
use bitspkg::store::Store;
use common::mirror::{SHA, files_db, put, tar_gz};
use common::tmp;
use std::path::Path;

/// `fixture` with foot (needs svc) and svc; svc's `.files` list is `svc_files`.
fn sync(root: &Path, svc_files: &[&str]) -> Config {
    let sync = refresh::sync_dir(root);
    let desc = |n: &str, dep: &str| {
        let deps = if dep.is_empty() { String::new() } else { format!("%DEPENDS%\n{dep}\n\n") };
        (format!("{n}-1.0-1/desc"), format!("%FILENAME%\n{n}-1.0-1-x86_64.pkg.tar.zst\n\n%NAME%\n{n}\n\n%VERSION%\n1.0-1\n\n%ARCH%\nx86_64\n\n%CSIZE%\n10\n\n%ISIZE%\n20\n\n%SHA256SUM%\n{SHA}\n\n{deps}"))
    };
    put(&sync.join("fixture.db"), &tar_gz(&[desc("foot", "svc"), desc("svc", "")]));
    put(&sync.join("fixture.files"), &files_db(&[("foot", "1.0-1", SHA, &["usr/bin/foot"]), ("svc", "1.0-1", SHA, svc_files)]));
    let src = Source { name: "fixture".into(), servers: vec!["http://fix/none/$repo".into()], sig_db: Sig::Optional, sig_pkg: Sig::Required, keyring: "archlinux".into() };
    Config { level: Level::V3, sources: vec![src], origin: "test".into(), space_max_gb: None, updates: Default::default() }
}

/// Never starts: any download fails at once.
fn no_fetch() -> Fetcher {
    Fetcher { exe: "/nonexistent/fetch".into(), drop_to: None, timeout: 1, max_time: 1 }
}

/// A `.pkgs` entry of `name` holding `files` (as an earlier install left it): no download needed for it.
fn entry(root: &Path, name: &str, files: &[&str]) {
    let meta = Store::new(root).pkgs_entry(name, "1.0-1").join(".meta");
    put(&meta.join("origin"), format!("sha256 {SHA}\n").as_bytes());
    let mut l = String::from("bitspkg-pkgs 1\n");
    for f in files {
        l.push_str(&format!("f\t{SHA}\t1\tx\t{f}\n"));
    }
    put(&meta.join("files"), l.as_bytes());
}

/// An install's plan names a package of only system services as left out, before the download, and fetches only the rest.
#[test]
fn the_plan_leaves_a_service_package_out_before_any_download() {
    let r = tmp("install-left-out");
    let cfg = sync(&r, &["usr/lib/systemd/system/svc.service"]);
    let rep = apply::install(&Store::new(&r), &cfg, "foot", &[], &no_fetch());
    let text = rep.lines.join("\n");
    let e = rep.refused.unwrap_or_else(|| panic!("nothing could be fetched: {text}"));
    assert_eq!(e.kind, Kind::Mirror, "{e}");
    assert!(e.text.starts_with("Download fehlgeschlagen: foot:"), "{e}");
    assert!(text.contains("1 Pakete, Download 10 B"), "{text}");
    assert!(text.contains("Hinweis: fixture/svc 1.0-1 bleibt draußen: besteht nur aus Systemdiensten, Hooks und Systemeinträgen; ein BitsOS-Programm startet keine Systemdienste (gebraucht von foot)"), "{text}");
    assert!(text.contains("Download: 1 Pakete"), "only foot is fetched: {text}");
    let at = |s: &str| text.find(s).unwrap();
    assert!(at("bleibt draußen") < at("Download: 1 Pakete"), "the plan says it before the download: {text}");
}

/// An install is refused when a package's real files disagree with the source's file list (a list that said a program).
#[test]
fn the_check_after_the_download_must_agree_with_the_file_list() {
    // svc's list says a program file; its real files (an entry an earlier install unpacked) are only a service.
    let r = tmp("install-disagree");
    let cfg = sync(&r, &["usr/bin/svc"]);
    entry(&r, "foot", &["usr/bin/foot"]);
    entry(&r, "svc", &["usr/lib/systemd/system/svc.service"]);
    let rep = apply::install(&Store::new(&r), &cfg, "foot", &[], &no_fetch());
    let e = rep.refused.unwrap_or_else(|| panic!("installed: {:?}", rep.lines));
    assert_eq!(e.kind, Kind::Policy, "{e}");
    assert_eq!(e.text, "svc: ein Systempaket (besteht nur aus Systemdiensten, Hooks und Systemeinträgen); die Dateiliste der Quelle fixture sagte anders: Paket und Dateiliste passen nicht zusammen");
    // Without the source's file lists the plan keeps svc too; the check says the list was not known.
    std::fs::remove_file(refresh::sync_dir(&r).join("fixture.files")).unwrap();
    std::fs::remove_file(refresh::sync_dir(&r).join("fixture.fidx")).unwrap();
    // The refused install's gc took the unused entries: an earlier install's again.
    entry(&r, "foot", &["usr/bin/foot"]);
    entry(&r, "svc", &["usr/lib/systemd/system/svc.service"]);
    let rep = apply::install(&Store::new(&r), &cfg, "foot", &[], &no_fetch());
    let e = rep.refused.unwrap_or_else(|| panic!("installed: {:?}", rep.lines));
    assert_eq!(e.text, "svc: ein Systempaket (besteht nur aus Systemdiensten, Hooks und Systemeinträgen); seine Dateiliste kannte der Plan nicht (bitspkg refresh holt die Dateilisten)");
    assert!(rep.lines.iter().any(|l| l.starts_with("Hinweis: Für 2 der 2 Pakete kennt der Plan keine Dateiliste (fixture: keine Dateilisten geladen")), "{:?}", rep.lines);
}
