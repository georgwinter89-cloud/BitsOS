//! `cargo xtask pkgfile` (PK-F, Georg 08.12.2026): a program as a file Georg opens and BitsOS installs. The file is
//! a pacman package (`.pkg.tar.zst`), the one format bitspkg unpacks (plan/PACKAGES.md 6.7), so it goes through the
//! same steps as a package from the mirrors: `.PKGINFO` with the fields bitspkg reads, `.MTREE` with every file's
//! size and sha256 (bitspkg checks the archive against it), and the tree under `usr/`. Reproducible: entries sorted,
//! owner 0 and time 0 for every entry (the installer's tar writer), builddate 0, zstd at a fixed level; the same
//! inputs give the same bytes. Besides programs, desktop entry and icon a package may carry data files the program
//! reads (`--file SRC=DEST`), each under its own folder `usr/share/<name>/`.

use crate::util::Args;
use bitsos_install::sha::hex as sha256_hex;
use bitsos_install::tar::Writer;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One file of the package's tree: its bytes and whether it is a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub data: Vec<u8>,
    pub exec: bool,
}

/// What the file is made of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    /// pacman's `pkgver-pkgrel`.
    pub version: String,
    pub desc: String,
    /// Paths under the package root (`usr/bin/x`), sorted by the map.
    pub files: BTreeMap<String, Member>,
}

const ARCH: &str = "x86_64";
/// The data files of one package together at most: the package is made in memory, and bitspkg holds a member
/// whole while it checks it.
pub const DATA_LIMIT: u64 = 1 << 30;
/// Folders a data file's DEST may go down, its own name counted.
pub const DATA_DEPTH: usize = 8;

/// A package name BitsOS keeps as the program's name: `a-z0-9_-`, a letter first, at most 64 bytes (bitspkg's
/// `check_name`, so the program is called what the file is called).
fn check_name(n: &str) -> Result<(), String> {
    let ok = n.len() <= 64 && n.starts_with(|c: char| c.is_ascii_lowercase()) && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if ok { Ok(()) } else { Err(format!("--name {n:?}: a-z, 0-9, _ and - only, a letter first, at most 64 bytes")) }
}

/// pacman's version: `pkgver-pkgrel`; a version without a release gets `-1` (makepkg's first `pkgrel`).
fn full_version(v: &str) -> Result<String, String> {
    let (ver, rel) = v.rsplit_once('-').unwrap_or((v, "1"));
    let ver_ok = !ver.is_empty() && ver.chars().all(|c| c.is_ascii_alphanumeric() || "._+~".contains(c)) && ver.starts_with(|c: char| c.is_ascii_alphanumeric());
    let rel_ok = !rel.is_empty() && rel.chars().all(|c| c.is_ascii_digit() || c == '.') && rel.starts_with(|c: char| c.is_ascii_digit());
    if !ver_ok || !rel_ok || v.len() > 64 {
        return Err(format!("--version {v:?}: letters, digits and . _ + ~, optionally -<release> (e.g. 1.0 or 1.0-2), at most 64 bytes"));
    }
    Ok(format!("{ver}-{rel}"))
}

/// A file name that is one plain path component in the tree (and needs no escaping in `.MTREE`).
fn leaf(p: &Path) -> Result<String, String> {
    let n = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| format!("{}: no file name", p.display()))?;
    if n.starts_with('.') || !n.chars().all(|c| c.is_ascii_alphanumeric() || "._+-@".contains(c)) {
        return Err(format!("{}: the name may hold only letters, digits and . _ + - @ (and not start with .)", p.display()));
    }
    Ok(n.to_string())
}

/// A PNG's width and height from its IHDR (the hicolor folder is named by them).
fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 24 || &b[..8] != b"\x89PNG\r\n\x1a\n" || &b[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(b[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(b[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// The `[Desktop Entry]`'s `Comment` (else `Name`): the package's description.
fn desktop_desc(text: &str) -> Option<String> {
    let mut main = false;
    let (mut comment, mut name) = (None, None);
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            main = l == "[Desktop Entry]";
            continue;
        }
        match l.split_once('=') {
            Some(("Comment", v)) if main && comment.is_none() => comment = Some(v.trim().to_string()),
            Some(("Name", v)) if main && name.is_none() => name = Some(v.trim().to_string()),
            _ => {}
        }
    }
    comment.or(name).filter(|d| !d.is_empty())
}

/// A data file's place under `usr/share/<name>/`: a relative path of plain names (as [`leaf`] allows), none of
/// them `.` or `..`, at most [`DATA_DEPTH`] deep.
fn data_dest(dest: &str) -> Result<String, String> {
    let parts: Vec<&str> = dest.split('/').collect();
    let plain = |n: &str| !n.is_empty() && !n.starts_with('.') && n.len() <= 255 && n.chars().all(|c| c.is_ascii_alphanumeric() || "._+-@".contains(c));
    if parts.len() > DATA_DEPTH || !parts.iter().all(|n| plain(n)) {
        return Err(format!(
            "--file DEST {dest:?}: a path under usr/share/<name>/, at most {DATA_DEPTH} names deep, each of letters, digits and . _ + - @ (not starting with ., no /.. and no leading /)"
        ));
    }
    Ok(dest.to_string())
}

fn read(p: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
}

impl Package {
    /// The package of programs `bins` (to usr/bin), one `.desktop` file (to usr/share/applications), its icon
    /// (a PNG, to usr/share/icons/hicolor/<w>x<h>/apps/) and data files (`(SRC, DEST)`, to usr/share/<name>/DEST).
    pub fn of(name: &str, version: &str, bins: &[PathBuf], desktop: Option<&Path>, icon: Option<&Path>, data: &[(PathBuf, String)]) -> Result<Package, String> {
        check_name(name)?;
        let version = full_version(version)?;
        if bins.is_empty() {
            return Err("at least one --bin is needed (the program)".into());
        }
        let mut files = BTreeMap::new();
        let mut put = |path: String, data: Vec<u8>, exec: bool| match files.insert(path.clone(), Member { data, exec }) {
            Some(_) => Err(format!("{path} twice")),
            None => Ok(()),
        };
        for b in bins {
            put(format!("usr/bin/{}", leaf(b)?), read(b)?, true)?;
        }
        let mut desc = name.to_string();
        if let Some(d) = desktop {
            let n = leaf(d)?;
            if !n.ends_with(".desktop") {
                return Err(format!("{}: a desktop entry ends in .desktop", d.display()));
            }
            let data = read(d)?;
            let text = std::str::from_utf8(&data).map_err(|_| format!("{}: not UTF-8", d.display()))?;
            if let Some(c) = desktop_desc(text) {
                desc = c;
            }
            put(format!("usr/share/applications/{n}"), data, false)?;
        }
        if let Some(i) = icon {
            let n = leaf(i)?;
            let data = read(i)?;
            let (w, h) = png_size(&data).filter(|_| n.ends_with(".png")).ok_or_else(|| format!("{}: the icon must be a PNG named *.png", i.display()))?;
            put(format!("usr/share/icons/hicolor/{w}x{h}/apps/{n}"), data, false)?;
        }
        let mut total = 0u64;
        for (src, dest) in data {
            let dest = data_dest(dest)?;
            // Counted by size before reading: a file past the limit is never read into memory.
            total += std::fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?.len();
            if total > DATA_LIMIT {
                return Err(format!("--file: the data files together pass {} MiB", DATA_LIMIT >> 20));
            }
            put(format!("usr/share/{name}/{dest}"), read(src)?, false)?;
        }
        Ok(Package { name: name.to_string(), version, desc: desc.replace('\n', " "), files })
    }

    pub fn file_name(&self) -> String {
        format!("{}-{}-{ARCH}.pkg.tar.zst", self.name, self.version)
    }

    /// `.PKGINFO` as makepkg's write_pkginfo writes it, with the fields bitspkg reads (name, version, description,
    /// size, arch, packager; no dependencies).
    fn pkginfo(&self) -> String {
        let size: u64 = self.files.values().map(|m| m.data.len() as u64).sum();
        format!(
            "# Generated by cargo xtask pkgfile\npkgname = {n}\npkgbase = {n}\npkgver = {v}\npkgdesc = {d}\nbuilddate = 0\npackager = BitsOS pkgfile\nsize = {size}\narch = {ARCH}\n",
            n = self.name,
            v = self.version,
            d = self.desc
        )
    }

    /// The folders above every file, each once, sorted.
    fn dirs(&self) -> Vec<String> {
        let mut d: Vec<String> = self.files.keys().flat_map(|p| p.match_indices('/').map(move |(i, _)| p[..i].to_string())).collect();
        d.sort();
        d.dedup();
        d
    }

    /// `.MTREE` (bsdtar's mtree format as makepkg writes it): every member with its size and sha256.
    fn mtree(&self, pkginfo: &str) -> String {
        let mut o = String::from("#mtree\n/set type=file uid=0 gid=0 mode=644\n");
        o.push_str(&format!("./.PKGINFO time=0.0 size={} sha256digest={}\n", pkginfo.len(), sha256_hex(pkginfo.as_bytes())));
        let mut lines: Vec<(String, String)> = self.dirs().into_iter().map(|d| (d.clone(), format!("./{d} time=0.0 mode=755 type=dir\n"))).collect();
        for (p, m) in &self.files {
            let mode = if m.exec { " mode=755" } else { "" };
            lines.push((p.clone(), format!("./{p} time=0.0{mode} size={} sha256digest={}\n", m.data.len(), sha256_hex(&m.data))));
        }
        lines.sort();
        lines.into_iter().for_each(|(_, l)| o.push_str(&l));
        o
    }

    /// The whole file: `.MTREE` (zstd, as bitspkg reads it; pacman's is gzip, libarchive reads either), `.PKGINFO`,
    /// then the folders and files sorted, all in one zstd frame.
    pub fn bytes(&self) -> Result<Vec<u8>, String> {
        let info = self.pkginfo();
        let mtree = ruzstd::encoding::compress_to_vec(self.mtree(&info).as_bytes(), ruzstd::encoding::CompressionLevel::Fastest);
        let mut w = Writer::new(Vec::new());
        let io = |e: std::io::Error| format!("tar: {e}");
        w.file(".MTREE", 0o644, mtree.len() as u64, &mtree[..]).map_err(io)?;
        w.file(".PKGINFO", 0o644, info.len() as u64, info.as_bytes()).map_err(io)?;
        let mut all: Vec<(String, Option<&Member>)> = self.dirs().into_iter().map(|d| (d, None)).collect();
        all.extend(self.files.iter().map(|(p, m)| (p.clone(), Some(m))));
        all.sort_by(|a, b| a.0.cmp(&b.0));
        for (p, m) in all {
            match m {
                None => w.dir(&p).map_err(io)?,
                Some(m) => w.file(&p, if m.exec { 0o755 } else { 0o644 }, m.data.len() as u64, &m.data[..]).map_err(io)?,
            }
        }
        let tar = w.finish().map_err(io)?;
        Ok(ruzstd::encoding::compress_to_vec(&tar[..], ruzstd::encoding::CompressionLevel::Fastest))
    }
}

pub fn cmd_pkgfile(_root: &Path, mut a: Args) -> Result<(), String> {
    let name = a.value("--name")?.ok_or("--name is needed")?;
    let version = a.value("--version")?.ok_or("--version is needed")?;
    let bins: Vec<PathBuf> = a.values("--bin")?.into_iter().map(PathBuf::from).collect();
    let desktops = a.values("--desktop")?;
    let icons = a.values("--icon")?;
    let data = a
        .values("--file")?
        .into_iter()
        .map(|f| f.split_once('=').map(|(s, d)| (PathBuf::from(s), d.to_string())).ok_or_else(|| format!("--file {f:?}: SRC=DEST")))
        .collect::<Result<Vec<_>, _>>()?;
    let out = PathBuf::from(a.value("--out")?.ok_or("--out DIR is needed")?);
    if desktops.len() > 1 || icons.len() > 1 {
        return Err("--desktop and --icon are given at most once".into());
    }
    if !a.positionals()?.is_empty() || !a.extra.is_empty() {
        return Err("pkgfile takes only --name, --version, --bin, --desktop, --icon, --file and --out".into());
    }
    let pkg = Package::of(&name, &version, &bins, desktops.first().map(Path::new), icons.first().map(Path::new), &data)?;
    let bytes = pkg.bytes()?;
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let dst = out.join(pkg.file_name());
    let tmp = out.join(format!(".{}.tmp", pkg.file_name()));
    std::fs::write(&tmp, &bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    println!("pkgfile: {} ({} bytes, sha256 {}, {} files)", dst.display(), bytes.len(), sha256_hex(&bytes), pkg.files.len());
    Ok(())
}

#[cfg(test)]
#[path = "pkgfile_tests.rs"]
mod tests;
