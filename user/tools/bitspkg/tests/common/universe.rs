//! Small hand-made indexes for the resolver tests: packages with the fields a test names, and, where a test gives
//! them, the sources' file lists read by the real `.files` reader.

use super::mirror::{SHA, files_db};
use bitspkg::repo::files;
use bitspkg::repo::index::Index;
use bitspkg::repo::resolve::Plan;
use bitspkg::repo::syncdb::Pkg;

pub fn pkg(name: &str, ver: &str, f: &[(&str, &[&str])]) -> Pkg {
    let mut p = Pkg { name: name.into(), version: ver.into(), arch: "x86_64".into(), csize: 1000, isize: 3000, sha256: SHA.into(), ..Default::default() };
    for (k, v) in f {
        let v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
        match *k {
            "depends" => p.depends = v,
            "provides" => p.provides = v,
            "conflicts" => p.conflicts = v,
            "replaces" => p.replaces = v,
            "optdepends" => p.optdepends = v,
            "makedepends" => p.makedepends = v,
            "arch" => p.arch = v[0].clone(),
            "desc" => p.desc = v[0].clone(),
            "groups" => p.groups = v,
            _ => panic!("{k}"),
        }
    }
    p
}

/// Sources without file lists.
pub fn idx(repos: Vec<(&str, Vec<Pkg>)>) -> Vec<(String, Index)> {
    repos.into_iter().map(|(r, ps)| (r.to_string(), Index { db_sha256: String::new(), newest: 0, pkgs: ps.into_iter().map(|p| (p.name.clone(), p)).collect(), files: Err("keine Dateilisten".into()) })).collect()
}

/// Sources with file lists: each listed package's paths; a package not listed has none in its source's `.files`.
pub fn idx_files(repos: Vec<(&str, Vec<Pkg>, Vec<(&str, &[&str])>)>) -> Vec<(String, Index)> {
    repos
        .into_iter()
        .map(|(r, ps, lists)| {
            let pkgs: std::collections::BTreeMap<String, Pkg> = ps.into_iter().map(|p| (p.name.clone(), p)).collect();
            let rows: Vec<(&str, &str, &str, &[&str])> = lists.iter().map(|(n, paths)| (*n, pkgs[*n].version.as_str(), SHA, *paths)).collect();
            let data = files_db(&rows);
            let (lists, _) = files::read(std::io::Cursor::new(data), r, &pkgs, "", "").unwrap();
            (r.to_string(), Index { db_sha256: String::new(), newest: 0, pkgs, files: Ok(lists) })
        })
        .collect()
}

pub fn names(p: &Plan) -> Vec<String> {
    p.packages.iter().map(|x| x.name.clone()).collect()
}
