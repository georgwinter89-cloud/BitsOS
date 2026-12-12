//! Where a host file comes from (pacman's package, version and licences) and the licence texts that go with it.
use crate::util::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::process::Command;

/// Package, version and licences of a host file, as pacman knows them ("-" where it does not).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Origin {
    pub(super) package: String,
    pub(super) version: String,
    pub(super) licenses: Vec<String>,
}

/// pacman's answer; None when it says no (its exit status: a file no package owns) or is not there (a host
/// without pacman). One that cannot start for another reason is reported and counts the same.
pub(super) fn pacman(args: &[&str]) -> Option<String> {
    let o = report_absent(Command::new("pacman").args(args).env("LC_ALL", "C").output(), || "cannot start pacman".into())?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// pacman's local database as `origin` asks it: the owner of every file (`pacman -Ql`), every package's version
/// (`pacman -Q`) and licences (`pacman -Qi`). Wave 59: one `pacman -Qo` and `-Qi` per file cost 0.1 s each, 670
/// queries and 55 of the 58 s an initramfs took; the table takes 0.4 s. It is read per initramfs build from the
/// package list the image cache's key names, so a kept initramfs and its key always tell the same versions.
pub(super) struct Db {
    /// File path -> index into `packages`.
    owners: HashMap<String, usize>,
    packages: Vec<Origin>,
}

impl Db {
    /// The table for `installed`, pacman's package list (`installed()`); None (no pacman) is an empty table, every
    /// origin unknown. A file list pacman does not give is warned: every origin would be unknown without a word,
    /// and the image cache keeps no build that warned.
    pub(super) fn read(installed: Option<&str>) -> Db {
        let Some(versions) = installed else { return Db::parse("", "", "") };
        let files = pacman(&["-Ql"]).unwrap_or_else(|| {
            warn("pacman -Ql", &"no answer: every file's origin is unknown");
            String::new()
        });
        // A package pacman lists: no answer now leaves the licences unknown (the licence check then says so).
        let info = pacman(&["-Qi"]).unwrap_or_else(|| {
            warn("pacman -Qi", &"no answer");
            String::new()
        });
        Db::parse(&files, versions, &info)
    }

    /// Package, version and licences of `file`; "-" where pacman names no owner.
    pub(super) fn origin(&self, file: &Path) -> Origin {
        let unknown = || Origin { package: "-".into(), version: "-".into(), licenses: Vec::new() };
        self.owner(file).cloned().unwrap_or_else(unknown)
    }

    fn parse(files: &str, versions: &str, info: &str) -> Db {
        let licences = licences_of(info);
        let mut index = HashMap::new();
        let mut packages = Vec::new();
        for (name, version) in versions.lines().filter_map(|l| l.split_once(' ')) {
            index.insert(name.to_string(), packages.len());
            let licenses = licences.get(name).cloned().unwrap_or_default();
            packages.push(Origin { package: name.into(), version: version.trim().into(), licenses });
        }
        // "glibc /usr/lib/libc.so.6"; folders end in '/'. pacman lists the packages in its order and `-Qo` names
        // them in the same one, so of two owners the later one wins, as it did when the last `-Qo` line was taken.
        let mut owners = HashMap::new();
        for (name, path) in files.lines().filter_map(|l| l.split_once(' ')).filter(|(_, p)| !p.ends_with('/')) {
            if let Some(&i) = index.get(name) {
                owners.insert(path.to_string(), i);
            }
        }
        Db { owners, packages }
    }

    /// The owner of `file` as `pacman -Qo` finds it: the folder resolved, the last part kept (a link is owned by
    /// the package that has the link).
    fn owner(&self, file: &Path) -> Option<&Origin> {
        let (dir, name) = (file.parent()?, file.file_name()?);
        let dir = report_absent(std::fs::canonicalize(dir), || format!("cannot resolve {}", dir.display()))?;
        self.owners.get(dir.join(name).to_str()?).map(|&i| &self.packages[i])
    }
}

/// Each package's licences from `pacman -Qi`'s blocks: "Licenses        : GPL-3.0-or-later WITH GCC-exception-3.1
/// GFDL-1.3-or-later" (two spaces between entries).
fn licences_of(info: &str) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    let mut name: Option<&str> = None;
    for l in info.lines() {
        let Some((k, v)) = l.split_once(':') else { continue };
        match k.trim() {
            "Name" => name = Some(v.trim()),
            "Licenses" => {
                let lic = v.split("  ").map(str::trim).filter(|s| !s.is_empty() && *s != "None").map(String::from).collect();
                if let Some(n) = name.take() {
                    out.insert(n.to_string(), lic);
                }
            }
            _ => {}
        }
    }
    out
}

/// The package's own licence files (`/usr/share/licenses/<package>/`) and the SPDX texts its licences name. A
/// pacman licence entry with no text at all (neither the package's files nor one SPDX text of its terms) goes to
/// `missing` (CachyOS ships no glibc licence directory; its LGPL/GPL texts come from the `licenses` package).
/// A text that is there but cannot be read is an error: the image would lack it, and the check would still count the
/// package as covered when another of its texts was read.
pub(super) fn licence_texts(root: &Path, o: &Origin, into: &mut BTreeMap<String, Vec<u8>>, missing: &mut BTreeSet<String>) -> Result<(), String> {
    licence_texts_from(o, &root.join(LICENCES), into, missing)
}

/// LO-1: the licence folders of named packages that install none (e2fsprogs, libassuan), kept in the repository; a
/// package's own host folder comes first, and there is no repository fallback for SPDX texts in general (a package
/// naming MIT without a folder of its own still fails).
pub const LICENCES: &str = "user/packaging/licences";

/// Where the host keeps licence texts (the package folders and `spdx/`).
pub(super) const HOST_LICENCES: &str = "/usr/share/licenses";

pub(super) fn licence_texts_from(o: &Origin, extra: &Path, into: &mut BTreeMap<String, Vec<u8>>, missing: &mut BTreeSet<String>) -> Result<(), String> {
    let host = Path::new(HOST_LICENCES);
    let mut own = false;
    let pkg_dir = [host, extra].into_iter().map(|b| b.join(&o.package)).find(|d| d.is_dir());
    if o.package != "-"
        && let Some(dir) = pkg_dir
    {
        for e in list_dir(&dir)? {
            match std::fs::read(e.path()) {
                Ok(data) => {
                    into.insert(format!("usr/share/licenses/{}/{}", o.package, e.file_name().to_string_lossy()), data);
                    own = true;
                }
                // A folder inside is no text, and a link that leads nowhere neither: neither was ever taken.
                Err(x) if matches!(x.kind(), std::io::ErrorKind::IsADirectory | std::io::ErrorKind::NotFound) => {}
                Err(x) => return Err(format!("licence text {}: {x}", e.path().display())),
            }
        }
    }
    for entry in &o.licenses {
        let mut found = false;
        for id in entry.split_whitespace().filter(|t| !matches!(*t, "WITH" | "OR" | "AND")) {
            let id = legacy_spdx(id.trim_matches(|c| c == '(' || c == ')'));
            // An id is a licence or an exception: one of the two names is not there.
            for rel in [format!("spdx/{id}.txt"), format!("spdx/exceptions/{id}.txt")] {
                let p = host.join(&rel);
                if let Some(data) = absent(std::fs::read(&p)).map_err(|e| format!("licence text {}: {e}", p.display()))? {
                    into.insert(format!("usr/share/licenses/{rel}"), data);
                    found = true;
                }
            }
        }
        if !found && !own {
            missing.insert(format!("{} ({entry})", o.package));
        }
    }
    Ok(())
}

/// BR-2: pacman's licence names from before Arch's SPDX switch (libidn2 still says `GPL2  LGPL3`) as the SPDX file
/// with that licence's text (`-only` and `-or-later` share one text); any other name stays as it is.
pub(super) fn legacy_spdx(id: &str) -> &str {
    match id {
        "GPL2" => "GPL-2.0-only",
        "GPL3" => "GPL-3.0-only",
        "LGPL2" => "LGPL-2.0-only",
        "LGPL2.1" => "LGPL-2.1-only",
        "LGPL3" => "LGPL-3.0-only",
        "AGPL3" => "AGPL-3.0-only",
        "MPL2" => "MPL-2.0",
        "Apache" => "Apache-2.0",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wave 59: the table answers as `pacman -Qo`/`-Qi` did, a folder's link resolved; a file nobody owns is unknown.
    #[test]
    fn the_table_answers_like_pacman_qo() {
        let d = std::env::temp_dir().join(format!("xt-origin-{}", std::process::id()));
        crate::util::unstick(&d);
        std::fs::create_dir_all(d.join("real")).unwrap();
        std::os::unix::fs::symlink(d.join("real"), d.join("link")).unwrap();
        let real = d.join("real").to_string_lossy().into_owned();
        let files = format!("aa {real}/\naa {real}/f\nbb {real}/f\nbb {real}/g\n");
        let info = "Name            : aa\nVersion         : 1-1\nLicenses        : MIT  GPL-2.0-only\n\nName            : bb\nLicenses        : None\n";
        let db = Db::parse(&files, "aa 1-1\nbb 2:3-4\n", info);
        let o = db.owner(&d.join("link/f")).unwrap();
        assert_eq!(o, &Origin { package: "bb".into(), version: "2:3-4".into(), licenses: Vec::new() }, "the later owner, through the folder link");
        assert_eq!(db.owner(&d.join("real/g")).map(|o| o.package.as_str()), Some("bb"));
        assert!(db.owner(&d.join("real/h")).is_none());
        assert!(db.owner(&d.join("real")).is_none(), "a folder is no file");
        let aa = Db::parse(&format!("aa {real}/f\n"), "aa 1-1\n", info);
        assert_eq!(aa.owner(&d.join("real/f")).unwrap().licenses, ["MIT", "GPL-2.0-only"]);
        crate::util::unstick(&d);
    }

    /// The table tells the versions of the package list it was read with, the one the image cache's key names,
    /// not a newer answer of pacman's.
    #[test]
    fn the_table_tells_the_versions_the_key_names() {
        crate::util::need_tools("the_table_tells_the_versions_the_key_names", &[("pacman", "pacman")]);
        let now = Db::read(crate::image::package::installed().as_deref()).origin(Path::new("/lib64/ld-linux-x86-64.so.2"));
        let list = format!("{} 0.0-test\n", now.package);
        let o = Db::read(Some(&list)).origin(Path::new("/lib64/ld-linux-x86-64.so.2"));
        assert_eq!((o.package.as_str(), o.version.as_str()), (now.package.as_str(), "0.0-test"));
        assert_eq!(Db::read(None).origin(Path::new("/lib64/ld-linux-x86-64.so.2")).package, "-", "no pacman: unknown");
    }

    /// The host's own answer for its C library equals what `pacman -Qo` and `-Qi` say about it.
    #[test]
    fn the_table_agrees_with_pacman_on_this_host() {
        crate::util::need_tools("the_table_agrees_with_pacman_on_this_host", &[("pacman", "pacman")]);
        let o = Db::read(crate::image::package::installed().as_deref()).origin(Path::new("/lib64/ld-linux-x86-64.so.2"));
        let qo = pacman(&["-Qo", "/lib64/ld-linux-x86-64.so.2"]).expect("pacman owns the loader");
        assert!(qo.trim().ends_with(&format!("is owned by {} {}", o.package, o.version)), "{qo} vs {o:?}");
        let qi = pacman(&["-Qi", &o.package]).unwrap();
        let lic = licences_of(&qi).remove(&o.package).unwrap();
        assert_eq!(o.licenses, lic);
        assert!(!o.licenses.is_empty());
    }
}
