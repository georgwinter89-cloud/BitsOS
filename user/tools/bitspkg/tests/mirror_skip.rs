//! PACKAGES.md 6.7 step 3: a server that answered 403, or 404 for a file the database lists, for two packages
//! of one source is not asked again for that source in the same run (one install), with one event and one report
//! line; another source keeps it. Alone in its binary: it reads the events through the progress sink, which is
//! global.
mod common;

use bitspkg::progress::{self, Item};
use bitspkg::repo::fetchpkg::{self, Job, Skips};
use bitspkg::repo::syncdb::Pkg;
use common::mirror::{asked, fake_fetch, put};
use common::tmp;
use std::path::Path;

fn pkg(name: &str, good: &Path) -> Pkg {
    let filename = format!("{name}-1-1-x86_64.pkg.tar.zst");
    let body = format!("the package {name}\n");
    put(&good.join(&filename), body.as_bytes());
    let sha256 = bitspkg::fsx::hash_file(&good.join(&filename)).unwrap().0;
    Pkg { name: name.into(), version: "1-1".into(), filename, csize: body.len() as u64, sha256, ..Pkg::default() }
}

/// A server that refuses two packages of a source (403 or 404) is skipped for that source for the rest of the install, with one report line.
#[test]
fn a_server_refusing_two_packages_of_a_source_is_skipped_for_it() {
    let d = tmp("mirror-skip");
    let m = d.join("mirrors");
    let f = fake_fetch(&d, &m);
    let cache = d.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let good = m.join("good/all");
    // The same server for two sources (a URL without $repo), so the skip is seen to be per source.
    let (bad, ok, miss) = ("http://fix/bad/all", "http://fix/good/all", "http://fix/miss/all");
    let pkgs: Vec<Pkg> = ["p1", "p2", "p3", "q1", "r1", "r2", "r3"].iter().map(|n| pkg(n, &good)).collect();
    for p in &pkgs {
        put(&m.join("bad/all").join(format!("{}.403", p.filename)), b"");
    }
    let job = |i: usize, repo: &str, servers: &[&str]| Job { repo: repo.into(), pkg: pkgs[i].clone(), servers: servers.iter().map(|s| s.to_string()).collect() };
    let (tx, rx) = std::sync::mpsc::channel();
    progress::set(Some(tx));
    let skips = Skips::default();

    // Round one: p1 and p2 of `one` both meet the 403 and come from the good server; the bad one is skipped then.
    let got = fetchpkg::fetch_all(&f, &cache, &[job(0, "one", &[bad, ok]), job(1, "one", &[bad, ok])], &skips);
    assert!(got.iter().all(|g| g.as_ref().is_ok_and(|h| h.from == ok && h.fallbacks.len() == 1)), "{got:?}");
    let lines = skips.new_lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with(&format!("Übersprungen: {bad} für one: verweigerte p")) && lines[0].contains("(HTTP 403)") && lines[0].ends_with("(für den Rest dieser Installation nicht mehr gefragt)"), "{lines:?}");
    // Round two of the same run (an install's second download round): p3 of `one` never asks the bad server;
    // q1 of the source `two` still does. sha256 checks are as before: the files are the good ones.
    let got = fetchpkg::fetch_all(&f, &cache, &[job(2, "one", &[bad, ok]), job(3, "two", &[bad, ok])], &skips);
    assert!(got[0].as_ref().is_ok_and(|h| h.fallbacks.is_empty()), "{:?}", got[0]);
    assert!(got[1].as_ref().is_ok_and(|h| h.fallbacks.len() == 1), "{:?}", got[1]);
    let urls = asked(&d);
    assert!(!urls.iter().any(|u| u == &format!("{bad}/{}", pkgs[2].filename)), "p3 asked the skipped server: {urls:?}");
    assert!(urls.iter().any(|u| u == &format!("{bad}/{}", pkgs[3].filename)), "q1 of another source must ask it");
    assert!(skips.new_lines().is_empty(), "one report line per skip");
    // A 404 for a listed file counts the same; once every server of a source is skipped, the reason says so.
    let r: Vec<Job> = (4..7).map(|i| job(i, "three", &[miss])).collect();
    let got = fetchpkg::fetch_all(&f, &cache, &r[..2], &skips);
    assert!(got.iter().all(|g| g.as_ref().is_err_and(|e| e.contains("HTTP 404"))), "{got:?}");
    assert_eq!(skips.new_lines().len(), 1);
    let got = fetchpkg::fetch_all(&f, &cache, &r[2..], &skips);
    assert_eq!(got[0].as_ref().unwrap_err(), &format!("{}: jeder Server der Quelle three ist in diesem Lauf übersprungen (403 oder 404 für mehrere Pakete)", pkgs[6].filename));
    assert!(!asked(&d).iter().any(|u| u.ends_with(&pkgs[6].filename)), "r3 asked nobody");
    // A new run starts without skips: the bad server is asked again.
    let fresh = Skips::default();
    std::fs::create_dir_all(d.join("cache2")).unwrap();
    let got = fetchpkg::fetch_all(&f, &d.join("cache2"), &[job(2, "one", &[bad, ok])], &fresh);
    assert!(got[0].as_ref().is_ok_and(|h| h.fallbacks.len() == 1), "{:?}", got[0]);
    progress::set(None);

    let skipped: Vec<Vec<(String, String)>> = rx.try_iter().filter_map(|i| match i {
        Item::Event(n, kv) if n == "pkg.mirror.skipped" => Some(kv),
        _ => None,
    }).collect();
    assert_eq!(skipped.len(), 2, "one event per skipped server and source: {skipped:?}");
    let get = |kv: &[(String, String)], k: &str| kv.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone()).unwrap_or_default();
    assert_eq!((get(&skipped[0], "repo"), get(&skipped[0], "mirror"), get(&skipped[0], "status")), ("one".into(), bad.to_string(), "403".into()));
    assert_eq!((get(&skipped[1], "repo"), get(&skipped[1], "mirror"), get(&skipped[1], "status")), ("three".into(), miss.to_string(), "404".into()));
}
