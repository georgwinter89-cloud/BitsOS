//! What the package part of the initramfs (`initrd_extra`) is made of, for the image cache's key
//! (image_cache.rs): every file, folder, pacman answer and variable it reads. A file pacman installed and nobody
//! edits (a licence text, a locale source, a tool) is keyed by its folder's content where the part reads a folder,
//! and always by the package versions (`pacman -Q`), which also stand for pacman's own answers: owner, version
//! and licences of each file.
use super::*;
use crate::image::cache::Inputs;

/// `installed` is pacman's list of packages and versions (`installed()`).
pub fn key_inputs(root: &Path, programs: &[(String, PathBuf)], stick: &[StickFile], installed: Option<&str>, k: &mut Inputs) -> Result<(), String> {
    k.value("V2_PKG_OPTIONAL", optional());
    k.value("V2_PKG_STRICT_LOCK", strict_lock());
    match installed {
        Some(all) => all.lines().for_each(|l| k.value("package", l)),
        None => k.value("package", NO_PACKAGES),
    }
    k.file("manifest", &root.join(MANIFEST));
    k.file("lock", &root.join(LOCK));
    k.tree("licences", &root.join(LICENCES))?;
    k.tree("host licences", Path::new(HOST_LICENCES))?;
    // `programs()`: a library's origin is asked of the host file with its bytes.
    for (n, _) in programs.iter().filter(|(n, _)| lib_dest(n).is_some()) {
        match find_lib(n) {
            Some(f) => k.file(format!("host library {n}"), &f),
            None => k.value("no host library", n),
        }
    }
    k.file("ca bundle", Path::new(CA_HOST));
    trust::key_inputs(root, programs, k);
    let mut localedef = false;
    for it in manifest_items(root)?.iter().filter(|i| i.place == Place::Data) {
        let src = match &it.source {
            Source::Host(p) => p.clone(),
            Source::File(p) => root.join(p),
            Source::Localedef { input, charmap } => {
                // localedef's output is glibc's (a package version) of its sources.
                k.value("localedef", format!("{} {input} {charmap}", it.name));
                localedef = true;
                continue;
            }
            _ => continue,
        };
        let mut files = Vec::new();
        match data_files(&src, &it.name, &mut files) {
            Ok(()) => files.iter().for_each(|(dest, host)| k.file(dest.as_str(), host)),
            Err(e) => k.value("data not readable", format!("{} {e}", it.name)),
        }
    }
    if localedef {
        k.tree("locale sources", Path::new(I18N))?;
    }
    for s in stick {
        k.value("stick file", format!("{}\t{}\t{}", s.kind.word(), s.rel, s.file.display()));
        k.file("stick", &s.file);
    }
    Ok(())
}

/// Every installed package with its version (`pacman -Q`, 0.04 s); None without pacman. A pacman that gives no
/// list is warned: the image's files would all be of unknown origin.
pub fn installed() -> Option<String> {
    let q = pacman(&["-Q"]);
    if q.is_none() && have_tool("pacman") {
        warn("pacman -Q", &"no answer: no package versions, every file's origin unknown");
    }
    q
}

/// What the image's key and the compile stamps take for "pacman gave no list": one text, so the two agree.
const NO_PACKAGES: &str = "no answer from pacman -Q";

/// `installed()`'s list, or `NO_PACKAGES` without one (the compile stamps' package input).
pub fn installed_or_none() -> String {
    installed().unwrap_or_else(|| NO_PACKAGES.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::cache;

    /// A temporary tree with the C library and bitspkg among its programs (so the library and keyring inputs are
    /// asked for).
    fn tree(name: &str) -> (PathBuf, Vec<(String, PathBuf)>) {
        let root = std::env::temp_dir().join(format!("xt-key-{name}-{}", std::process::id()));
        unstick(&root);
        std::fs::create_dir_all(root.join("user/packaging")).unwrap();
        let programs = ["libc.so.6", "bitspkg"].map(|n| {
            std::fs::write(root.join(n), n).unwrap();
            (n.to_string(), root.join(n))
        });
        (root, programs.to_vec())
    }

    /// The key's text as the cache keeps it beside a kept initramfs (`<key>.inputs`), and the key.
    fn key(root: &Path, programs: &[(String, PathBuf)]) -> (String, String) {
        let mut k = cache::Inputs::default();
        key_inputs(root, programs, &[], Some("glibc 2.44-1\n"), &mut k).unwrap();
        let key = k.key();
        cache::get_or_build(root, &key, || Ok(Vec::new())).unwrap();
        let text = std::fs::read_to_string(cache::dir(root).join(format!("{}.inputs", key.hex))).unwrap();
        (key.hex, text)
    }

    /// The repository's lock and licence folder are inputs: one byte of either is a new key.
    #[test]
    fn the_lock_and_the_licence_folder_are_inputs() {
        let (root, programs) = tree("repo");
        let mut seen = vec![key(&root, &programs).0];
        let mut changed = |what: &str| {
            let k = key(&root, &programs).0;
            assert!(!seen.contains(&k), "{what}: the same key");
            seen.push(k);
        };
        std::fs::write(root.join(LOCK), "lib /usr/lib/libc.so.6 4 x\n").unwrap();
        changed("a lock");
        std::fs::write(root.join(LOCK), "lib /usr/lib/libc.so.6 4 y\n").unwrap();
        changed("a byte of the lock");
        std::fs::create_dir_all(root.join(LICENCES).join("e2fsprogs")).unwrap();
        std::fs::write(root.join(LICENCES).join("e2fsprogs/COPYING"), "a").unwrap();
        changed("a licence folder's file");
        std::fs::write(root.join(LICENCES).join("e2fsprogs/COPYING"), "b").unwrap();
        changed("a byte of it");
        unstick(&root);
    }

    /// Every host file and variable the package part reads stands in the key with its content: the two
    /// variables, the host licence texts, the library's host file, the CA bundle, the keyrings with their packages,
    /// signatures and the keyring that judges, the mirror lists and the locale sources (`Inputs` makes a changed
    /// byte of a named file a new key; image_cache_tests.rs).
    #[test]
    fn the_host_files_and_variables_of_the_package_are_inputs() {
        need_tools("the_host_files_and_variables_of_the_package_are_inputs", &[("pacman", "pacman")]);
        let (root, programs) = tree("host");
        std::fs::write(root.join(MANIFEST), "data /usr/lib/locale/de_DE.utf8 localedef:de_DE/UTF-8\n").unwrap();
        let (_, text) = key(&root, &programs);
        let lines: Vec<&str> = text.lines().collect();
        let has = |what: &str, prefix: &str| assert!(lines.iter().any(|l| l.starts_with(prefix)), "{what}: no line {prefix:?} in\n{text}");
        // A file is "file <label> <path> <size> <hash>", or "unreadable <label> <path> <why>".
        let file = |what: &str, label_path: &str| {
            assert!(lines.iter().any(|l| l.starts_with(&format!("file {label_path}")) || l.starts_with(&format!("unreadable {label_path}"))), "{what}: no {label_path:?} in\n{text}");
        };
        has("V2_PKG_OPTIONAL", &format!("value V2_PKG_OPTIONAL {}", optional()));
        has("V2_PKG_STRICT_LOCK", &format!("value V2_PKG_STRICT_LOCK {}", strict_lock()));
        has("a package version", "value package glibc 2.44-1");
        let spdx = list_dir(&Path::new(HOST_LICENCES).join("spdx")).unwrap()[0].path();
        file("a host licence text", &format!("host licences {} ", spdx.display()));
        let libc = std::fs::canonicalize("/usr/lib/libc.so.6").unwrap();
        file("the library's host file", &format!("host library libc.so.6 {} ", libc.display()));
        file("the CA bundle", &format!("ca bundle {CA_HOST} "));
        has("a keyring's version", "value keyring archlinux-keyring ");
        file("a keyring file", "keyring /usr/share/pacman/keyrings/archlinux.gpg ");
        has("the keyring that judges, by its bytes", "file keyring judge archlinux.gpg ");
        file("a keyring package", "keyring package /var/cache/pacman/pkg/archlinux-keyring-");
        file("its signature", "keyring signature /var/cache/pacman/pkg/archlinux-keyring-");
        file("a mirror list", "mirror list /etc/pacman.d/mirrorlist ");
        has("the localedef entry", "value localedef /usr/lib/locale/de_DE.utf8 de_DE UTF-8");
        file("a locale source", &format!("locale sources {I18N}/locales/de_DE "));
        unstick(&root);
    }
}
