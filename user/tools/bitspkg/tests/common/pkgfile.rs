//! Package files as makepkg writes them (PK-F): `.PKGINFO`, `.MTREE` and the members in a zstd tar, built here
//! without the xtask writer so a test can also make the broken and hostile ones a stranger's file could be.
//! Shared with bitspkgd's tests (included there by path).
#![allow(dead_code, reason = "each test binary that includes this module uses a part of it")]

use sha2::{Digest, Sha256};

/// One member of the archive.
#[derive(Clone)]
pub enum M<'a> {
    Dir(&'a str),
    File(&'a str, &'a [u8], u32),
    Link(&'a str, &'a str),
}

fn header(name: &str, ty: u8, size: u64, mode: u32, link: &str) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..107].copy_from_slice(format!("{mode:07o}").as_bytes());
    h[108..115].copy_from_slice(b"0000000");
    h[116..123].copy_from_slice(b"0000000");
    h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    h[136..147].copy_from_slice(b"00000000000");
    h[156] = ty;
    h[157..157 + link.len()].copy_from_slice(link.as_bytes());
    h[257..263].copy_from_slice(b"ustar\0");
    h[148..156].copy_from_slice(b"        ");
    let sum: u64 = h.iter().map(|&b| b as u64).sum();
    h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    h
}

fn sha(d: &[u8]) -> String {
    Sha256::digest(d).iter().map(|b| format!("{b:02x}")).collect()
}

/// `.PKGINFO` of `name` `version` with `extra` lines (`depend = …`).
pub fn pkginfo(name: &str, version: &str, extra: &str) -> String {
    format!("pkgname = {name}\npkgbase = {name}\npkgver = {version}\npkgdesc = {name} for a test\nsize = 100\narch = x86_64\npackager = Test <t@example.org>\nbuilddate = 0\n{extra}")
}

/// The `.MTREE` text of `members` (plain, which bitspkg reads as it reads gzip'd).
pub fn mtree(members: &[M]) -> String {
    let mut t = String::from("#mtree\n/set type=file uid=0 gid=0 mode=644\n");
    for m in members {
        match m {
            M::Dir(p) => t.push_str(&format!("./{p} type=dir mode=755\n")),
            M::File(p, d, mode) => t.push_str(&format!("./{p} mode={mode:o} size={} sha256digest={}\n", d.len(), sha(d))),
            M::Link(p, to) => t.push_str(&format!("./{p} type=link link={to}\n")),
        }
    }
    t
}

/// The archive: `.PKGINFO` (when given), `.MTREE` (when given), then the members; zstd as makepkg's default.
pub fn archive(pkginfo: Option<&str>, mtree: Option<&str>, members: &[M]) -> Vec<u8> {
    let mut t = Vec::new();
    let mut put = |name: &str, ty: u8, data: &[u8], mode: u32, link: &str| {
        t.extend_from_slice(&header(name, ty, data.len() as u64, mode, link));
        t.extend_from_slice(data);
        t.resize(t.len().div_ceil(512) * 512, 0);
    };
    if let Some(i) = pkginfo {
        put(".PKGINFO", b'0', i.as_bytes(), 0o644, "");
    }
    if let Some(m) = mtree {
        put(".MTREE", b'0', m.as_bytes(), 0o644, "");
    }
    for m in members {
        match m {
            M::Dir(p) => put(p, b'5', b"", 0o755, ""),
            M::File(p, d, mode) => put(p, b'0', d, *mode, ""),
            M::Link(p, to) => put(p, b'2', b"", 0o777, to),
        }
    }
    t.resize(t.len() + 1024, 0);
    ruzstd::encoding::compress_to_vec(t.as_slice(), ruzstd::encoding::CompressionLevel::Fastest)
}

/// A program `name` `version`: a command that names its version and a `.desktop` starter with `desktop_extra`
/// lines (`X-BitsOS-Window=…`).
pub fn program(name: &str, version: &str, desktop_extra: &str, depend: &str) -> Vec<u8> {
    let bin = format!("#!/bin/sh\necho {name} {version}\n");
    let desk = format!("[Desktop Entry]\nType=Application\nName={name}\nComment=A test program\nExec={name}\n{desktop_extra}");
    let bin_path = format!("usr/bin/{name}");
    let desk_path = format!("usr/share/applications/{name}.desktop");
    let members = vec![
        M::Dir("usr"),
        M::Dir("usr/bin"),
        M::File(&bin_path, bin.as_bytes(), 0o755),
        M::Dir("usr/share"),
        M::Dir("usr/share/applications"),
        M::File(&desk_path, desk.as_bytes(), 0o644),
    ];
    let extra = if depend.is_empty() { String::new() } else { format!("depend = {depend}\n") };
    archive(Some(&pkginfo(name, version, &extra)), Some(&mtree(&members)), &members)
}
