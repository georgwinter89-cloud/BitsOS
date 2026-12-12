//! A stick that cannot be read where an update decides what to keep or delete (CONFIG.TXT's sys_keep, the PIN, the
//! SYS folder and a generation's folder): the update stops before its first write and names the file. What is not
//! there still counts as nothing there.

use crate::devices::{self, BlockDev};
use crate::stick;
use crate::tests::{ID, Scratch, image, plan, with_fs};
use crate::{fat, gens, sha};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The stick with every read that touches one 4 KiB block failing (flash gone bad there), and its writes counted.
struct Faulty<'a> {
    img: &'a mut devices::ImageFile,
    bad: Option<u64>,
    pos: u64,
    writes: usize,
}

impl Read for Faulty<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if self.bad.is_some_and(|bad| self.pos < bad + 4096 && bad < self.pos + b.len() as u64) {
            return Err(io::Error::other("injected read error"));
        }
        let n = self.img.read(b)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Write for Faulty<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.writes += 1;
        let n = self.img.write(b)?;
        self.pos += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.img.flush()
    }
}

impl Seek for Faulty<'_> {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        self.pos = self.img.seek(p)?;
        Ok(self.pos)
    }
}

impl BlockDev for Faulty<'_> {
    fn size(&self) -> u64 {
        self.img.size()
    }
    fn sync(&mut self) -> io::Result<()> {
        self.img.sync()
    }
}

/// The 4 KiB block of the image that holds `marker`, which must be on it exactly once. The FAT's clusters do not line
/// up with the blocks, so every marker sits between 4 KiB of its own file or folder on each side: no other file's
/// read touches that block.
fn block_of(path: &Path, marker: &[u8]) -> u64 {
    let b = std::fs::read(path).unwrap();
    let at: Vec<usize> = b.windows(marker.len()).enumerate().filter(|(_, w)| *w == marker).map(|(i, _)| i).collect();
    assert_eq!(at.len(), 1, "{} is on the stick once", String::from_utf8_lossy(marker));
    at[0] as u64 / 4096 * 4096
}

fn hash(path: &Path) -> String {
    sha::of_reader(std::fs::File::open(path).unwrap()).unwrap().0
}

/// A BitsOS stick with one confirmed generation and `config` as its CONFIG.TXT.
fn stick(s: &Scratch, config: &str) -> devices::ImageFile {
    let mut img = image(&s.0, 128);
    stick::fresh(&mut img, &plan(&s.0, "1", &[("BITSOS2/mesa/a", b"1".to_vec())], Vec::new()), ID, config, &mut |_| {}).unwrap();
    img
}

/// An update of the stick, with reads of the block holding `marker` failing, is refused naming `why`; not one byte of
/// the stick was written.
fn refused_untouched(s: &Scratch, img: &mut devices::ImageFile, marker: Option<&[u8]>, why: &str) {
    let path = s.0.join("stick.img");
    let bad = marker.map(|m| block_of(&path, m));
    let before = hash(&path);
    let p = plan(&s.0, "2", &[("BITSOS2/mesa/a", b"2".to_vec())], Vec::new());
    let mut dev = Faulty { img, bad, pos: 0, writes: 0 };
    let e = stick::update(&mut dev, &p, &mut |_| {}).unwrap_err();
    assert!(e.contains(why) && e.ends_with("Nothing was written."), "{e}");
    assert_eq!(dev.writes, 0, "{e}");
    assert_eq!(hash(&path), before, "the stick changed although: {e}");
}

/// 4 KiB of padding on each side of `marker`.
fn padded(marker: &str) -> String {
    format!("{0}{marker}{0}", "x".repeat(8192))
}

/// Empty files around a short-named one in `dir`: its entry lands mid-folder, away from other folders' blocks.
fn padded_entry<T: fatfs::ReadWriteSeek>(r: &fatfs::Dir<T>, dir: &str, name: &str) {
    for i in 0..600 {
        if i == 300 {
            fat::write_bytes(r, &format!("{dir}/{name}"), b"").unwrap();
        }
        fat::write_bytes(r, &format!("{dir}/F{i}.JNK"), b"").unwrap();
    }
}

#[test]
fn an_unreadable_config_txt_stops_the_update_before_the_prune() {
    let s = Scratch::new("unread-config");
    let mut img = stick(&s, &format!("token=t\nsys_keep=9\n# {}\n", padded("ZQXCFGMARK")));
    refused_untouched(&s, &mut img, Some(b"ZQXCFGMARK"), "\\BITSOS2\\CONFIG.TXT cannot be read (injected read error)");
}

#[test]
fn an_unreadable_pin_stops_the_update() {
    let s = Scratch::new("unread-pin");
    let mut img = stick(&s, "token=t\n");
    // The PIN's first bytes fail; what lies before it on the stick is a file no update reads.
    with_fs(&mut img, |r| {
        fat::write_bytes(r, "BITSOS2/SPACER", &[b'y'; 8192]).unwrap();
        fat::write_bytes(r, "BITSOS2/SYS/PIN", format!("ZQXPINMARK{}", "x".repeat(8192)).as_bytes()).unwrap();
    });
    refused_untouched(&s, &mut img, Some(b"ZQXPINMARK"), "\\BITSOS2\\SYS\\PIN cannot be read (injected read error)");
}

#[test]
fn an_unreadable_sys_or_generation_folder_stops_the_update() {
    let s = Scratch::new("unread-gen");
    let mut img = stick(&s, "token=t\n");
    // A short name (8.3, upper case) is stored as it is in its folder's entry: the marker finds that folder's block.
    with_fs(&mut img, |r| padded_entry(r, "BITSOS2/SYS/1", "ZQXGENMK.MRK"));
    refused_untouched(&s, &mut img, Some(b"ZQXGENMKMRK"), "\\BITSOS2\\SYS\\1 cannot be read (injected read error)");

    let s = Scratch::new("unread-sys");
    let mut img = stick(&s, "token=t\n");
    with_fs(&mut img, |r| padded_entry(r, "BITSOS2/SYS", "ZQXSYSMK.MRK"));
    refused_untouched(&s, &mut img, Some(b"ZQXSYSMKMRK"), "\\BITSOS2\\SYS cannot be read (injected read error)");

    // SYS is a file: it cannot be opened as the folder it must be.
    let s = Scratch::new("sys-file");
    let mut img = stick(&s, "token=t\n");
    with_fs(&mut img, |r| {
        fat::remove_tree(r, "BITSOS2/SYS").unwrap();
        fat::write_bytes(r, "BITSOS2/SYS", b"not a folder").unwrap();
    });
    refused_untouched(&s, &mut img, None, "\\BITSOS2\\SYS cannot be read (Not a directory)");
    assert!(stick::inspect(&mut img).unwrap().unwrap().sys.unwrap_err().contains("\\BITSOS2\\SYS cannot be read"));
}

#[test]
fn what_is_not_there_is_still_nothing_there() {
    let s = Scratch::new("absent");
    let mut img = stick(&s, "token=t\n");
    // No CONFIG.TXT: the default keeps 5 confirmed generations (here 3 to 7) besides the new one.
    with_fs(&mut img, |r| {
        r.remove("BITSOS2/CONFIG.TXT").unwrap();
        for n in 2..=7 {
            for f in ["KERNEL", "INITRD", "OK"] {
                fat::write_bytes(r, &format!("BITSOS2/SYS/{n}/{f}"), b"k").unwrap();
            }
        }
    });
    let d = stick::update(&mut img, &plan(&s.0, "8", &[("BITSOS2/mesa/a", b"8".to_vec())], Vec::new()), &mut |_| {}).unwrap();
    assert_eq!(d.sys, "3 OK, 4 OK, 5 OK, 6 OK, 7 OK, 8 NEW", "{:?}", d.notes);
    assert!(d.notes.iter().any(|n| n.contains("generation 1") && n.contains("sys_keep 5")), "{:?}", d.notes);

    // A PIN too large to hold a number names no generation, as bitsboot takes it.
    with_fs(&mut img, |r| fat::write_bytes(r, "BITSOS2/SYS/PIN", &vec![b'9'; 5000]).unwrap());
    assert_eq!(with_fs(&mut img, |r| gens::scan(r).unwrap()).pin, None);
    // No SYS folder, and no BITSOS2 at all: a stick without generations.
    with_fs(&mut img, |r| fat::remove_tree(r, "BITSOS2/SYS").unwrap());
    assert_eq!(with_fs(&mut img, |r| gens::scan(r).unwrap()), gens::Sys::default());
    with_fs(&mut img, |r| fat::remove_tree(r, "BITSOS2").unwrap());
    assert_eq!(with_fs(&mut img, |r| gens::scan(r).unwrap()), gens::Sys::default());
}
