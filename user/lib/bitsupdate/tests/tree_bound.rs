//! UPD-4, audit B3: a tree piece unpacks to at most what its part's signed byte count allows
//! (`unpack::bound(bytes)`), on both roads that unpack one: `partsio::send` to the kernel's install node (here a
//! pseudo terminal in raw mode stands in for the node, answering as crates/kexec's update node does) and the desk's
//! `bitsupdate verify` (keygen, manifest, manifest2, sign, verify as the desk runs them). The piece holds 65 MiB of
//! zeros in a few KiB: with a byte count of 1 it is refused with "entpackt mehr als", with its true count it passes.

use bitsupdate::manifest::Entry;
use bitsupdate::node::Node;
use bitsupdate::parts::{Kind, Part};
use bitsupdate::{partsio, tar};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIG: u64 = 65 << 20;
const TIOCGPTN: u32 = 0x8004_5430;
const TIOCSPTLCK: u32 = 0x4004_5431;
const TCGETS: u32 = 0x5401;
const TCSETS: u32 = 0x5402;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bitsupdate-bound-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A piece as the desk packs it (tar, zstd) with one file `big` of 65 MiB of zeros.
fn bomb_piece(at: &Path) {
    let mut w = tar::Writer::new(Vec::new());
    w.file("big", 0o644, BIG, std::io::repeat(0).take(BIG)).unwrap();
    let packed = ruzstd::encoding::compress_to_vec(&w.finish().unwrap()[..], ruzstd::encoding::CompressionLevel::Fastest);
    assert!(packed.len() < 4 << 20, "{} bytes packed", packed.len());
    std::fs::write(at, packed).unwrap();
}

/// The install node's stand-in: a pseudo terminal in raw mode (no echo, no line editing, bytes as they are). The
/// slave's path goes to `Node::open` through BITSUPDATE_NODE; a thread answers on the master, one JSON line per
/// command: `part` (not on the medium), `file` (loading, then exactly its bytes, stored), `seal`. Returns the commands it saw once the node
/// side is closed.
fn fake_node() -> (PathBuf, std::fs::File, std::thread::JoinHandle<Vec<String>>) {
    let master = std::fs::OpenOptions::new().read(true).write(true).open("/dev/ptmx").expect("/dev/ptmx");
    let fd = master.as_raw_fd() as usize;
    usys::dev::ioctl_buf(fd, TIOCSPTLCK, &mut [0u8; 4]).expect("unlock");
    let mut n = [0u8; 4];
    usys::dev::ioctl_buf(fd, TIOCGPTN, &mut n).expect("pty number");
    let path = PathBuf::from(format!("/dev/pts/{}", u32::from_ne_bytes(n)));
    let slave = std::fs::OpenOptions::new().read(true).write(true).open(&path).expect("slave");
    let mut t = [0u8; 36];
    usys::dev::ioctl_buf(slave.as_raw_fd() as usize, TCGETS, &mut t).expect("TCGETS");
    // c_iflag, c_oflag, c_lflag cleared; c_cflag CS8; c_cc[VTIME] 0, c_cc[VMIN] 1 (asm-generic/termbits.h).
    t[0..4].fill(0);
    t[4..8].fill(0);
    t[12..16].fill(0);
    let cflag = u32::from_ne_bytes([t[8], t[9], t[10], t[11]]) | 0o60;
    t[8..12].copy_from_slice(&cflag.to_ne_bytes());
    t[17 + 5] = 0;
    t[17 + 6] = 1;
    usys::dev::ioctl_buf(slave.as_raw_fd() as usize, TCSETS, &mut t).expect("TCSETS");
    let mut answer = master.try_clone().unwrap();
    let h = std::thread::spawn(move || {
        let mut seen = Vec::new();
        let mut r = master;
        let mut buf = vec![0u8; 4096];
        // One command per write, without a newline, and the node answers before the next: one read is one command.
        // The read ends with EIO once the last node side is closed.
        while let Ok(n @ 1..) = r.read(&mut buf) {
            let l = String::from_utf8_lossy(&buf[..n]).trim_end().to_string();
            let reply = match l.split(' ').next() {
                Some("part") => "{\"ok\":true,\"present\":false}",
                Some("file") => {
                    answer.write_all(b"{\"ok\":true,\"loading\":true}\n").unwrap();
                    let size: u64 = l.split(' ').nth(1).unwrap().parse().unwrap();
                    if std::io::copy(&mut (&mut r).take(size), &mut std::io::sink()).ok() != Some(size) {
                        seen.push(l);
                        break;
                    }
                    "{\"stored\":true}"
                }
                Some("seal") => "{\"ok\":true}",
                _ => "{\"bad_request\":\"unknown\"}",
            };
            seen.push(l);
            answer.write_all(format!("{reply}\n").as_bytes()).unwrap();
        }
        seen
    });
    (path, slave, h)
}

/// send() refuses a tree piece that unpacks past the part's signed byte count ("entpackt mehr als 64 MiB") and passes it with the true count.
#[test]
fn send_bounds_a_piece_by_its_parts_bytes() {
    let d = scratch("send");
    let piece = d.join("piece");
    bomb_piece(&piece);
    let (hash, files, dirs, bytes) = partsio::scan(std::slice::from_ref(&piece), u64::MAX).unwrap();
    assert_eq!((files, bytes), (1, BIG));
    let (path, slave, h) = fake_node();
    // SAFETY: the only test of this binary that reads the variable (through Node::open) is this one, and std's
    // own environment lock orders it against the other test's process starts.
    unsafe { std::env::set_var("BITSUPDATE_NODE", &path) };
    let part = |bytes: u64| Part { name: "fake".into(), hash: hash.clone(), files, dirs, bytes, kind: Kind::Tree, assets: Vec::<Entry>::new() };
    let mut node = Node::open().unwrap();
    partsio::send(&mut node, &part(BIG), std::slice::from_ref(&piece), &mut |_| {}).unwrap();
    drop(node);
    let mut node = Node::open().unwrap();
    let e = partsio::send(&mut node, &part(1), std::slice::from_ref(&piece), &mut |_| {}).unwrap_err();
    assert!(format!("{e:?}").contains("fake entpackt mehr als 64 MiB"), "{e:?}");
    drop(node);
    drop(slave);
    let seen = h.join().unwrap();
    assert_eq!(seen.iter().filter(|l| *l == "seal").count(), 1, "only the send within its bound sealed: {seen:?}");
    assert_eq!(seen.last().map(String::as_str), Some(format!("file {BIG} big").as_str()), "the bounded send stopped inside the file: {seen:?}");
    std::fs::remove_dir_all(&d).unwrap();
}

fn cli(args: &[&Path]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_bitsupdate")).args(args).output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// The desk's verify refuses a tree whose piece unpacks past its signed byte count and passes it with the true count.
#[test]
fn the_desks_verify_bounds_a_piece_by_its_trees_bytes() {
    let d = scratch("verify");
    let (keys, rel) = (d.join("keys"), d.join("rel"));
    std::fs::create_dir_all(&rel).unwrap();
    std::fs::write(rel.join("KERNEL"), b"kernel").unwrap();
    std::fs::write(rel.join("INITRD"), b"initrd").unwrap();
    std::fs::write(rel.join("bin.probe"), b"probe").unwrap();
    bomb_piece(&rel.join("tree.fake.1.tar.zst"));
    let p = |s: &str| PathBuf::from(s);
    let run = |args: &[&Path]| {
        let (ok, t) = cli(args);
        assert!(ok, "{args:?}: {t}");
    };
    run(&[&p("keygen"), &keys]);
    let key = keys.join("release.key");
    run(&[&p("manifest"), &p("166"), &rel, &p("2026-12-01")]);
    run(&[&p("manifest2"), &p("166"), &rel, &p("2026-12-01")]);
    run(&[&p("sign"), &key, &rel.join("MANIFEST")]);
    run(&[&p("sign"), &key, &rel.join("MANIFEST2")]);
    let (ok, t) = cli(&[&p("verify"), &keys.join("release.pub"), &rel]);
    assert!(ok && t.contains("verified: MANIFEST2 with 1 files in bin and 1 trees"), "{t}");
    // The same piece under a signed byte count of 1.
    let m2 = std::fs::read_to_string(rel.join("MANIFEST2")).unwrap();
    let small: String = m2
        .lines()
        .map(|l| {
            let w: Vec<&str> = l.split(' ').collect();
            if w[0] == "tree" { format!("tree {} {} {} {} 1 {}\n", w[1], w[2], w[3], w[4], w[6]) } else { format!("{l}\n") }
        })
        .collect();
    assert_ne!(small, m2);
    std::fs::write(rel.join("MANIFEST2"), small).unwrap();
    run(&[&p("sign"), &key, &rel.join("MANIFEST2")]);
    let (ok, t) = cli(&[&p("verify"), &keys.join("release.pub"), &rel]);
    assert!(!ok && t.contains("entpackt mehr als 64 MiB"), "{t}");
    std::fs::remove_dir_all(&d).unwrap();
}
