//! Repository data as repo-add lays it out, without compression or other crates: a ustar writer and the entries
//! of pacman's `.files`. Shared with bitspkgd's tests (included there by path).

pub fn header(name: &str, size: u64) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..107].copy_from_slice(b"0000644");
    h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    h[136..147].copy_from_slice(b"14000000000");
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[148..156].copy_from_slice(b"        ");
    let sum: u64 = h.iter().map(|&b| b as u64).sum();
    h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    h
}

/// A plain tar of (path, content) files (bitspkg reads uncompressed databases too).
pub fn tar(entries: &[(String, String)]) -> Vec<u8> {
    let mut t = Vec::new();
    for (p, c) in entries {
        t.extend_from_slice(&header(p, c.len() as u64));
        t.extend_from_slice(c.as_bytes());
        t.resize(t.len().div_ceil(512) * 512, 0);
    }
    t.resize(t.len() + 1024, 0);
    t
}

/// The entries of pacman's `.files` for packages (name, version, sha256, paths): a `desc` (as repo-add's,
/// shortened to what identifies the package) and a `files` with the `%FILES%` block, folders ending in `/`.
pub fn files_entries(pkgs: &[(&str, &str, &str, &[&str])]) -> Vec<(String, String)> {
    let mut e = Vec::new();
    for (n, v, sha, paths) in pkgs {
        e.push((format!("{n}-{v}/desc"), format!("%FILENAME%\n{n}-{v}-x86_64.pkg.tar.zst\n\n%NAME%\n{n}\n\n%VERSION%\n{v}\n\n%SHA256SUM%\n{sha}\n\n")));
        let mut f = String::from("%FILES%\n");
        let mut dirs: Vec<String> = Vec::new();
        for p in paths.iter() {
            let mut at = 0;
            while let Some(i) = p[at..].find('/') {
                let d = format!("{}/", &p[..at + i]);
                if !dirs.contains(&d) {
                    dirs.push(d);
                }
                at += i + 1;
            }
        }
        for l in dirs.iter().map(String::as_str).chain(paths.iter().copied()) {
            f.push_str(l);
            f.push('\n');
        }
        e.push((format!("{n}-{v}/files"), f));
    }
    e
}

