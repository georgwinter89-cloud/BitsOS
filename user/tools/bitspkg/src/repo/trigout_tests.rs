//! Root's reads of a hook's outputs below the folder it holds, on the host's file system as the normal user (the
//! hook's uid and root are one uid here; what is tested is that no path and no link decides what is read).
use super::*;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bitspkg-trigout-{name}-{}", std::process::id()));
    if d.exists() {
        std::fs::remove_dir_all(&d).unwrap();
    }
    std::fs::create_dir_all(d.join("out/sub")).unwrap();
    std::fs::create_dir_all(d.join("outside")).unwrap();
    std::fs::write(d.join("outside/x"), b"not the hook's").unwrap();
    std::fs::write(d.join("out/a"), b"aaa").unwrap();
    std::fs::write(d.join("out/sub/b"), b"bb").unwrap();
    d
}

fn read(o: &Output) -> Result<String, String> {
    let mut c = o.reader()?;
    let mut v = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = c.read(&mut buf)?;
        if n == 0 {
            return Ok(String::from_utf8(v).unwrap());
        }
        v.extend_from_slice(&buf[..n]);
    }
}

/// What `bytes` must find below `d`, from std's own look at every entry (never through a link): a regular file
/// its length or its blocks, whichever is more, everything else its blocks.
fn weight_below(d: &Path) -> u64 {
    let mut sum = 0;
    for e in std::fs::read_dir(d).unwrap() {
        let m = std::fs::symlink_metadata(e.unwrap().path()).unwrap();
        let blocks = m.blocks() * 512;
        sum += if m.is_file() { blocks.max(m.len()) } else { blocks };
    }
    for e in std::fs::read_dir(d).unwrap() {
        let p = e.unwrap().path();
        if std::fs::symlink_metadata(&p).unwrap().is_dir() {
            sum += weight_below(&p);
        }
    }
    sum
}

/// A link in a middle folder or as the output itself, a second name, a FIFO, a `..` and a file above the bound
/// are refused; only the regular files below are listed and weighed.
#[test]
fn outputs_are_opened_below_the_held_folder_without_links() {
    let d = scratch("links");
    let out = d.join("out");
    symlink(d.join("outside"), out.join("mid")).unwrap();
    symlink(d.join("outside/x"), out.join("sub/l")).unwrap();
    std::fs::hard_link(d.join("outside/x"), out.join("hard")).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(out.join("p")).status().unwrap().success());
    std::fs::File::create(out.join("huge")).unwrap().set_len(OUTPUT_MAX + 1).unwrap();
    let h = Held::open(&out).unwrap();
    assert_eq!(read(&h.made("a").unwrap()).unwrap(), "aaa");
    assert_eq!(read(&h.made("sub/b").unwrap()).unwrap(), "bb");
    for bad in ["mid/x", "sub/l", "hard", "p", "huge", "sub/../../outside/x"] {
        assert!(h.made(bad).is_err(), "{bad}");
    }
    assert!(h.made("gone").unwrap_err().contains("nicht erzeugt"));
    assert!(h.files_below("mid", &[]).is_err(), "a listing never goes through a link either");
    let names: Vec<String> = h.files_below("sub", &[]).unwrap().into_iter().map(|(r, o)| format!("{r}={}", o.rel())).collect();
    assert_eq!(names, ["b=sub/b"]);
    let w = h.bytes().unwrap();
    assert!(w >= 3 + 2 + 14 + OUTPUT_MAX + 1, "a, sub/b, hard and huge weigh at least their length: {w}");
    assert_eq!(w, weight_below(&out), "every entry weighs its blocks, a regular file at least its length");
    assert!(Held::open(&out.join("mid")).is_err(), "the held folder is never taken through a link");
    std::fs::remove_dir_all(&d).unwrap();
}

/// Once held, the folder is what root reads, whatever later happens to its path: renamed away and a link to
/// another folder put in its place, root still reads the hook's own output.
#[test]
fn the_held_folder_outlives_its_path() {
    let d = scratch("swap");
    let out = d.join("out");
    let h = Held::open(&out).unwrap();
    std::fs::rename(&out, d.join("moved")).unwrap();
    std::fs::create_dir(d.join("outside/sub")).unwrap();
    std::fs::write(d.join("outside/a"), b"planted").unwrap();
    symlink(d.join("outside"), &out).unwrap();
    assert_eq!(read(&h.made("a").unwrap()).unwrap(), "aaa");
    assert_eq!(h.files_below("sub", &[]).unwrap().len(), 1);
    let handed = std::fs::File::from(h.handed().unwrap());
    assert_eq!(handed.metadata().unwrap().ino(), std::fs::metadata(d.join("moved")).unwrap().ino(), "bitsrun gets the same folder");
    std::fs::remove_dir_all(&d).unwrap();
}

/// An output that grows or shrinks after root checked it (a process of the tool's uid may still hold it open for
/// writing) is refused while root reads it: what is stored is exactly what was checked.
#[test]
fn an_output_that_changes_after_its_check_is_refused() {
    let d = scratch("grow");
    let out = d.join("out");
    let h = Held::open(&out).unwrap();
    let o = h.made("a").unwrap();
    let mut c = o.reader().unwrap();
    std::fs::OpenOptions::new().append(true).open(out.join("a")).unwrap().write_all(b"more").unwrap();
    let mut buf = [0u8; 64];
    let mut e = Ok(1);
    while e.as_ref().is_ok_and(|n| *n > 0) {
        e = c.read(&mut buf);
    }
    assert!(e.as_ref().is_err_and(|t| t.contains("änderte sich beim Lesen")), "grown: {e:?}");
    let mut c = h.made("sub/b").unwrap().reader().unwrap();
    std::fs::OpenOptions::new().write(true).open(out.join("sub/b")).unwrap().set_len(1).unwrap();
    let mut e = Ok(1);
    while e.as_ref().is_ok_and(|n| *n > 0) {
        e = c.read(&mut buf);
    }
    assert!(e.as_ref().is_err_and(|t| t.contains("änderte sich beim Lesen")), "shrunk: {e:?}");
    assert_eq!(read(&h.made("a").unwrap()).unwrap(), "aaamore", "a fresh open checks the new length");
    std::fs::remove_dir_all(&d).unwrap();
}

const NOFILE_CHILD: &str = "BITSPKG_TRIGOUT_NOFILE";

/// The cap's measure holds only the folders on its way open, not every folder still to visit: with 64
/// descriptors (a child process, so no other test runs short), 200 folders of a 1 MiB file each weigh at least
/// 200 MiB; a folder root cannot list is an error, never "nothing there".
#[test]
fn the_cap_counts_a_wide_folder_with_few_descriptors() {
    if let Some(dir) = std::env::var_os(NOFILE_CHILD) {
        let (_, hard) = usys::prlimit64(0, 7, None).unwrap();
        usys::prlimit64(0, 7, Some((64, hard))).unwrap();
        println!("weight={:?}", Held::open(Path::new(&dir)).unwrap().bytes());
        return;
    }
    let d = scratch("wide");
    let wide = d.join("wide");
    for i in 0..200 {
        std::fs::create_dir_all(wide.join(format!("f{i}"))).unwrap();
        std::fs::File::create(wide.join(format!("f{i}/x"))).unwrap().set_len(1 << 20).unwrap();
    }
    let o = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["repo::trigout::tests::the_cap_counts_a_wide_folder_with_few_descriptors", "--exact", "--nocapture", "--test-threads=1"])
        .env(NOFILE_CHILD, &wide)
        .output()
        .unwrap();
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    let w: u64 = t.split("weight=Ok(").nth(1).and_then(|r| r.split(')').next()).and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("{t}"));
    assert!(w >= 200 << 20, "{w}");
    let locked = wide.join("f7");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0)).unwrap();
    let r = Held::open(&wide).unwrap().bytes();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    if usys::geteuid().unwrap() == 0 {
        assert!(r.is_ok_and(|w| w >= 200 << 20), "root reads every folder");
    } else {
        assert!(r.as_ref().is_err_and(|e| e.contains("f7")), "a folder it cannot list: {r:?}");
    }
    std::fs::remove_dir_all(&d).unwrap();
}
