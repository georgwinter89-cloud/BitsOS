//! UL-5: the initramfs side of the package: the merged-/usr links, the CA bundle, bitspkg's trust files, the data
//! entries, the licence texts and `/usr/share/bitsos/package.txt` (`initrd_extra`).
use super::*;

/// The initramfs side of the package for `programs` (the image's programs, libraries included): the merged-/usr
/// links, the CA bundle, the licence texts and `/usr/share/bitsos/package.txt`, which lists every file the package
/// puts into the image or onto the stick with size and SHA-256 (sorted: the same inputs give the same bytes).
/// Notes (an error with V2_PKG_STRICT_LOCK=1) when the library set differs from `libset.lock`. `stick` is the
/// image's own stick files (`Built::stick`), `installed` pacman's package list (`installed()`): the ones the key names.
pub fn initrd_extra(root: &Path, programs: &[(String, PathBuf)], stick: &[StickFile], installed: Option<&str>) -> Result<Vec<cpio::Entry>, String> {
    let items = manifest_items(root)?;
    let mut list = String::from(
        "# BitsOS V2 package list (UL-5, host/xtask/src/package.rs): <kind> <path> <size> <sha256> [<package> <version> <licences>]\n\
         # kinds: lib (glibc set), bin (initramfs /bin), stick (on the stick: \\BITSOS2\\bin and the trees), data, licence\n",
    );
    list.push_str(if optional() { "mode optional: built with V2_PKG_OPTIONAL=1; what is missing is not listed\n" } else { "mode required\n" });
    let mut x = Extra { root, db: Db::read(installed), v: Vec::new(), lines: Vec::new(), lic_files: BTreeMap::new(), lic_missing: BTreeSet::new() };
    if !x.programs(programs)? {
        list.push_str("libset none: this image was built without a glibc library set (see xtask's note)\n");
    }
    x.ca_bundle()?;
    // PK-B D1/D2: bitspkg's first keyrings (checked against their packages) and the host's mirror servers.
    for f in trust::files(root, programs, &x.db)? {
        licence_texts(root, &f.origin, &mut x.lic_files, &mut x.lic_missing)?;
        x.lines.push(line("data", &format!("/{}", f.dest), &f.data, Some(&f.origin)));
        x.v.push(cpio::file(&f.dest, 0o644, f.data));
    }
    // /etc/localtime as a link into the zoneinfo the manifest ships, as on CachyOS (YT-4a CR 1: Starboard reads
    // the zone name from the link target).
    if items.iter().any(|i| i.place == Place::Data && i.name == LOCALTIME_ZONE) {
        x.v.push(cpio::symlink("etc/localtime", LOCALTIME_ZONE));
    }
    x.data(&items)?;
    x.stick(stick)?;
    x.finish(list)
}

/// What `initrd_extra` gathers on its way: the entries in the order they go into the initramfs (a release's bytes
/// depend on it), the lines of package.txt and the licence texts the files need; pacman's table (`db`).
struct Extra<'a> {
    root: &'a Path,
    db: Db,
    v: Vec<cpio::Entry>,
    lines: Vec<String>,
    lic_files: BTreeMap<String, Vec<u8>>,
    lic_missing: BTreeSet<String>,
}

impl Extra<'_> {
    /// The origin of a host file, with its licence texts taken in.
    fn licensed(&mut self, file: &Path) -> Result<Origin, String> {
        let o = self.db.origin(file);
        licence_texts(self.root, &o, &mut self.lic_files, &mut self.lic_missing)?;
        Ok(o)
    }

    /// The programs' and libraries' lines; false when there is no library set (no glibc in the image).
    fn programs(&mut self, programs: &[(String, PathBuf)]) -> Result<bool, String> {
        let mut libs = Vec::new();
        for (n, f) in programs {
            let data = std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
            let Some(dest) = lib_dest(n) else {
                self.lines.push(line("bin", &format!("/bin/{n}"), &data, None));
                continue;
            };
            // AB-8's copies (abi_dyn) are not pacman's files: ask about the host file with the same bytes.
            let same = |h: &PathBuf| report(std::fs::read(h), || format!("cannot compare {} with {}", h.display(), f.display())).is_some_and(|b| b == data);
            let host = find_lib(n).filter(same).unwrap_or_else(|| f.clone());
            let o = self.licensed(&host)?;
            libs.push(line("lib", &format!("/{dest}"), &data, Some(&o)));
        }
        libs.sort();
        let any = !libs.is_empty();
        if any {
            // Merged /usr as on CachyOS: /lib and /lib64 lead to usr/lib, /usr/lib64 to lib.
            self.v.push(cpio::symlink("lib", "usr/lib"));
            self.v.push(cpio::symlink("lib64", "usr/lib"));
            self.v.push(cpio::symlink("usr/lib64", "lib"));
            check_lock(self.root, &libs)?;
        }
        self.lines.extend(libs);
        Ok(any)
    }

    fn ca_bundle(&mut self) -> Result<(), String> {
        match std::fs::read(CA_HOST) {
            Ok(data) => {
                let o = self.licensed(Path::new(CA_HOST))?;
                self.lines.push(line("data", &format!("/{CA_DEST}"), &data, Some(&o)));
                self.v.push(cpio::file(CA_DEST, 0o644, data));
            }
            // UL-4a: HTTPS programs then need --ca FILE; not part of the dynamic set, so never an error.
            Err(e) => note(format!("no CA bundle in the image ({CA_HOST}: {e}); HTTPS programs need --ca FILE")),
        }
        Ok(())
    }

    /// The manifest's data entries.
    fn data(&mut self, items: &[Item]) -> Result<(), String> {
        // UL-6: a locale file with the same bytes as an earlier one becomes a link to it (en_US's LC_COLLATE is
        // de_DE's, its LC_CTYPE is C.utf8's: 2.9 MB less in every image; glibc opens them through the link); the list
        // still names it with its own path. Only under LOCALE_DIR: elsewhere a program may lstat or O_NOFOLLOW its data
        // files, and the initramfs has no hard links that would keep them regular files.
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        let mut staged: Vec<PathBuf> = Vec::new();
        for it in items.iter().filter(|i| i.place == Place::Data) {
            let (src, owner) = match &it.source {
                Source::Host(p) => (p.clone(), None),
                Source::File(p) => (self.root.join(p), None),
                Source::Localedef { input, charmap } => match localedef(self.root, input, charmap, &it.name) {
                    Ok(d) => {
                        staged.push(d.clone());
                        (d, Some(PathBuf::from(format!("{I18N}/locales/{input}"))))
                    }
                    Err(e) => {
                        missing(format!("data {}: {e}", it.name))?;
                        continue;
                    }
                },
                _ => continue,
            };
            let mut files = Vec::new();
            if let Err(e) = data_files(&src, &it.name, &mut files) {
                missing(format!("data {}: {e}", it.name))?;
                continue;
            }
            for (dest, host) in files {
                let data = std::fs::read(&host).map_err(|e| format!("{}: {e}", host.display()))?;
                let o = self.licensed(owner.as_deref().unwrap_or(&host))?;
                let l = line("data", &dest, &data, Some(&o));
                let sha = l.split_whitespace().nth(3).expect("line() writes kind, path, size and sha").to_string();
                self.lines.push(l);
                match link_to(&mut seen, &dest, sha) {
                    Some(first) => self.v.push(cpio::symlink(dest.trim_start_matches('/'), &first)),
                    None => self.v.push(cpio::file(dest.trim_start_matches('/'), 0o644, data)),
                }
            }
        }
        clear_staged(staged);
        Ok(())
    }

    /// The image's stick programs and trees; a tree's libraries with their origin. A file that cannot be read is an
    /// error: package.txt would leave it out. The files are hashed on a few threads: the trees are 3.5 GB, 9 s on one.
    fn stick(&mut self, stick: &[StickFile]) -> Result<(), String> {
        let sums = par_map(stick, |s| std::fs::read(&s.file).map(|d| (d.len(), sha256(&d))));
        for (s, sum) in stick.iter().zip(sums) {
            let (size, sha) = sum.map_err(|e| format!("stick file {} ({}): {e}", s.rel, s.file.display()))?;
            let o = (s.kind == StickKind::Lib).then(|| self.licensed(&s.file)).transpose()?;
            self.lines.push(line_of("stick", &format!("/boot/{}", s.rel), size, &sha, o.as_ref()));
        }
        Ok(())
    }

    /// The licence texts, then package.txt (`list`'s head and every line, sorted by path) as the last entry.
    fn finish(mut self, mut list: String) -> Result<Vec<cpio::Entry>, String> {
        if !self.lic_missing.is_empty() {
            missing(format!("no licence text on this host for: {}", self.lic_missing.iter().cloned().collect::<Vec<_>>().join(", ")))?;
        }
        for (p, data) in std::mem::take(&mut self.lic_files) {
            self.lines.push(line("licence", &format!("/{p}"), &data, None));
            self.v.push(cpio::file(&p, 0o644, data));
        }
        self.lines.sort_by(|a, b| a.split_whitespace().nth(1).cmp(&b.split_whitespace().nth(1)));
        for l in &self.lines {
            list.push_str(l);
            list.push('\n');
        }
        self.v.push(cpio::file(LIST, 0o644, list.into_bytes()));
        Ok(self.v)
    }
}

/// This run's localedef output is in the image now; another xtask run builds its own (`localedef`).
fn clear_staged(staged: Vec<PathBuf>) {
    for d in staged {
        report(std::fs::remove_dir_all(&d), || format!("cannot remove the scratch {}", d.display()));
        // The run's folder goes with its last locale.
        if let Some(p) = d.parent()
            && let Err(e) = std::fs::remove_dir(p)
            && e.kind() != std::io::ErrorKind::DirectoryNotEmpty
        {
            warn(&format!("cannot remove the scratch {}", p.display()), &e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made honest: a stick file that is gone or cannot be read is an error: package.txt would leave the file out.
    /// An image without stick files lists none.
    #[test]
    fn an_unreadable_stick_file_is_an_error() {
        let root = std::env::temp_dir().join(format!("xt-initrd-stick-{}", std::process::id()));
        crate::util::unstick(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut x = Extra { root: &root, db: Db::read(None), v: Vec::new(), lines: Vec::new(), lic_files: BTreeMap::new(), lic_missing: BTreeSet::new() };
        x.stick(&[]).unwrap();
        assert!(x.lines.is_empty());
        let a = [StickFile::new(StickKind::Prog, "BITSOS2/bin/a", root.join("a"))];
        assert!(x.stick(&a).unwrap_err().contains("BITSOS2/bin/a"), "a file that is gone");
        std::fs::write(root.join("a"), "x").unwrap();
        x.stick(&a).unwrap();
        assert_eq!(x.lines.len(), 1);
        crate::util::unreadable(&root.join("a"));
        assert!(x.stick(&a).unwrap_err().contains("BITSOS2/bin/a"), "a file that cannot be read");
        crate::util::unstick(&root);
    }

    /// Made honest: a program whose libraries cannot be looked up is an error, not a program without libraries; a
    /// licence text that cannot be read is an error, not a text left out. A folder inside a licence folder is no
    /// text and a missing exception text is no error, as always.
    #[test]
    fn unreadable_programs_and_licence_texts_are_errors() {
        crate::util::need_tools("unreadable_programs_and_licence_texts_are_errors", &[("ldd", "glibc")]);
        let d = std::env::temp_dir().join(format!("xt-pkg-lic-{}", std::process::id()));
        crate::util::unstick(&d);
        std::fs::create_dir_all(d.join("user/packaging")).unwrap();
        std::fs::write(d.join(LIBSET), "").unwrap();
        std::fs::write(d.join("prog"), "x").unwrap();
        crate::util::unreadable(&d.join("prog"));
        let progs = [("prog".to_string(), d.join("prog"))];
        assert!(lib_set(&d, progs.iter()).unwrap_err().contains("library set"));
        let extra = d.join("licences");
        std::fs::create_dir_all(extra.join("zzpkg/sub")).unwrap();
        std::fs::write(extra.join("zzpkg/COPYING"), "text").unwrap();
        let o = Origin { package: "zzpkg".into(), version: "1".into(), licenses: vec!["zzNoSuchId".into()] };
        let (mut into, mut missing) = (BTreeMap::new(), BTreeSet::new());
        licence_texts_from(&o, &extra, &mut into, &mut missing).unwrap();
        assert_eq!(into.keys().collect::<Vec<_>>(), ["usr/share/licenses/zzpkg/COPYING"]);
        assert!(missing.is_empty(), "its own text covers it");
        crate::util::unreadable(&extra.join("zzpkg/COPYING"));
        assert!(licence_texts_from(&o, &extra, &mut into, &mut missing).unwrap_err().contains("COPYING"));
        crate::util::unstick(&d);
    }
}
