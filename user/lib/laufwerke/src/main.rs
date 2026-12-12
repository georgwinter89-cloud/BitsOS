//! `laufwerke`: the drive map for the wine launcher (user/ports/wine-launcher/bitsos/wine), run as Wine's user.
#![forbid(unsafe_code)]

use laufwerke::{Built, DosReport, Layout, Map, load, read_volumes_in, remember, write_dosdevices};
use std::path::PathBuf;
use std::process::exit;

const USAGE: &str = "usage: laufwerke COMMAND [--data DIR] [--mountinfo FILE] [--sys DIR]
  dosdevices   write Wine's drive letters into DIR/windows/dosdevices from the drive map, before Wine starts
               (a new stick's letter is remembered in DIR/appdata/laufwerke/letters)
  map          the drive map, one `X: PATH` per line, and the volumes without a letter; writes nothing
  --data DIR         the data area (default /data)
  --mountinfo FILE   the mount table (default /proc/self/mountinfo)
  --sys DIR          where the kernel shows a stick's id and label, DIR/class/block/<dev>/{id,label} (default /sys)
It never runs as root: the Windows folder and the letters file are Wine's user's own.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(lines) => lines.iter().for_each(|l| println!("{l}")),
        Err(e) => {
            eprintln!("laufwerke: {e}");
            exit(1);
        }
    }
}

fn run(args: &[String]) -> Result<Vec<String>, String> {
    let Some((cmd, rest)) = args.split_first() else { return Err(USAGE.into()) };
    if matches!(cmd.as_str(), "-h" | "--help") {
        return Ok(vec![USAGE.into()]);
    }
    let (mut data, mut mountinfo, mut sys) = (None, PathBuf::from("/proc/self/mountinfo"), PathBuf::from("/sys"));
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().map(PathBuf::from).ok_or_else(|| format!("{a} needs a value\n{USAGE}"));
        match a.as_str() {
            "--data" => data = Some(value()?),
            "--mountinfo" => mountinfo = value()?,
            "--sys" => sys = value()?,
            _ => return Err(format!("unknown argument {a}\n{USAGE}")),
        }
    }
    // As root a link the user put in place of the letters folder or the prefix would be followed with root's
    // rights, and dosdevices would become root's (Wine's user could no longer change it).
    if usys::geteuid() == Ok(0) {
        return Err("läuft nie als root (der Windows-Ordner gehört Wines Benutzer)".into());
    }
    let layout = data.map_or_else(Layout::bitsos, |d| Layout::under(&d));
    let volumes = read_volumes_in(&mountinfo, &sys, &layout).map_err(|e| e.to_string())?;
    match cmd.as_str() {
        "map" => {
            let letters = load(&layout.letters_file).map_err(|e| e.to_string())?;
            Ok(map_lines(&Map::build(&layout, &letters, &volumes)))
        }
        "dosdevices" => {
            let built = remember(&layout, &volumes).map_err(|e| e.to_string())?;
            let report = write_dosdevices(&built.map, &layout.prefix).map_err(|e| e.to_string())?;
            let mut lines = report_lines(&report);
            lines.extend(built.skipped.iter().map(ToString::to_string));
            Ok(lines)
        }
        _ => Err(format!("unknown command {cmd}\n{USAGE}")),
    }
}

fn map_lines(b: &Built) -> Vec<String> {
    let drives = b.map.drives().iter().map(|d| format!("{} {}", d.letter, d.root.display()));
    drives.chain(b.skipped.iter().map(ToString::to_string)).collect()
}

/// One line per kind of change that happened: `made c: d:`, `removed z: d::`, ...
fn report_lines(r: &DosReport) -> Vec<String> {
    let left: Vec<String> = r.left.iter().map(|n| n.to_string_lossy().into_owned()).collect();
    let kinds = [("made", &r.made), ("replaced", &r.replaced), ("removed", &r.removed), ("unchanged", &r.unchanged), ("left (no link, not touched)", &left)];
    kinds.iter().filter(|(_, names)| !names.is_empty()).map(|(what, names)| format!("{what} {}", names.join(" "))).collect()
}
