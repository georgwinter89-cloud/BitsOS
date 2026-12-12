//! Wave 60: what the file view's host tests share: the drawing numbers of the test theme, a Windows room's map
//! with C:, D: and a stick E:, Dieser PC's data and the folders of the approved draft (D:\Bilder of
//! Ordner.dc.html, D:\ of Kopieren.dc.html). The engine is not run: the view gets its answers as the process
//! would hand them over.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bitsfiles::{DriveInfo, Entry, EntryKind, Name, Pinned, Room, Space};
use laufwerke::{DriveId, Letter, Letters, Map, Volume};

use crate::files_layout::{Layout, R};
use crate::files_layout_body::Body;
use crate::files_look::Hit;
use crate::files_model::{PcData, Place, View};
use crate::files_wire::Geo;

pub const GB: u64 = 1 << 30;

/// The test theme's drawing numbers (2560x1440 at 125 %).
pub fn geo() -> Geo {
    crate::files_page::geo_of(crate::theme::test_theme())
}

/// The drawing numbers of another output: `scale` and its board factor.
pub fn geo_at(scale: f64) -> Geo {
    let t = crate::theme::test_theme();
    Geo { scale, board: t.board / t.scale * scale, ..geo() }
}

/// The logical size whose design px are `w` x `h` at `g`.
pub fn logical(g: &Geo, w: f32, h: f32) -> (i32, i32) {
    let k = g.board / g.scale;
    ((w as f64 * k).round() as i32, (h as f64 * k).round() as i32)
}

/// The draft's window content: 1600 x 900 design px less the 44 px header (bitscomp's deco).
pub fn board_size(g: &Geo) -> (i32, i32) {
    logical(g, 1600.0, 856.0)
}

pub fn map() -> Map {
    let layout = laufwerke::Layout::under(Path::new("/data"));
    let mut letters = Letters::default();
    let id = DriveId::FatSerial(0x1A2B_3C4D);
    letters.assign(&id).expect("a free letter");
    let stick = Volume { mount: PathBuf::from("/media/stick"), fstype: "vfat".into(), source: "/dev/sdb1".into(), id: Some(id), label: None };
    Map::build(&layout, &letters, &[stick]).map
}

pub fn pc() -> PcData {
    let data = Space { free: 612 * GB, total: 884 * GB };
    let drive = |c: char, root: &str, name: &str, space| DriveInfo { letter: Letter::new(c).unwrap(), root: PathBuf::from(root), name: name.into(), space: Ok(space) };
    PcData {
        pinned: vec![Pinned { name: "Downloads", path: PathBuf::from("/home/1000/Downloads") }],
        drives: vec![
            drive('C', "/data/windows/drive_c", "Windows", data.clone()),
            drive('D', "/data", "Daten", data),
            drive('E', "/media/stick", "USB-Stick", Space { free: 16 * GB + 400 * (1 << 20), total: 63 * GB }),
        ],
        skipped: Vec::new(),
    }
}

fn at(day: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_790_000_000 + day * 86_400)
}

/// An entry of `dir` as the engine lists it.
pub fn entry(dir: &str, name: &str, folder: bool, size: u64) -> Entry {
    let label = if folder { bitsfiles::FOLDER_LABEL.to_string() } else { bitsfiles::label_of(name.as_ref()) };
    Entry {
        name: Name::new(name.as_ref()),
        path: Path::new(dir).join(name),
        kind: if folder { EntryKind::Folder } else { EntryKind::File },
        to_folder: false,
        size,
        modified: at(size % 300),
        hidden: false,
        label,
    }
}

/// D:\Bilder of Ordner.dc.html.
pub fn bilder() -> Vec<Entry> {
    let d = "/data/Bilder";
    vec![
        entry(d, "Bildschirmfotos", true, 0),
        entry(d, "Urlaub 2026", true, 0),
        entry(d, "Familie.png", false, 2_202_010),
        entry(d, "Hafen.JPG", false, 6_081_740),
        entry(d, "Hafen.jpg", false, 5_872_025),
        entry(d, "Skizze Wohnzimmer.svg", false, 86_016),
        entry(d, "Sonnenuntergang.jpg", false, 4_404_019),
        entry(d, "Weihnachtskarte.webp", false, 626_688),
    ]
}

/// A view of a Windows room at the draft's size, Dieser PC read, the drawing numbers known.
pub fn view() -> View {
    let mut v = View::new(Room::BitsOs, PathBuf::from("/home/1000"));
    v.geo = Some(geo());
    v.size = board_size(&geo());
    v.pc_read(Room::Windows(map()), pc());
    v
}

/// The view in D:\Bilder, listed.
pub fn in_bilder() -> View {
    let mut v = view();
    v.go(Place::Folder(PathBuf::from("/data/Bilder")));
    let seq = v.seq;
    v.listed(seq, Ok(bitsfiles::Listing { dir: PathBuf::from("/data/Bilder"), entries: bilder(), hidden: 0, unreadable: Vec::new() }));
    v
}

/// Kopieren.dc.html's moment: three pictures of D:\Bilder copied onto the stick E:, held at „Hafen.jpg“, which
/// meets „Hafen.JPG“ there (FAT knows no case); 5,8 of 17,0 MB done. The job's id.
pub fn asking(v: &mut View) -> u64 {
    use bitsfiles::{Conflict, Meeting, Op, Phase, Progress, Side, Why};
    let src = |n: &str| PathBuf::from("/data/Bilder").join(n);
    let sources = vec![src("Hafen.JPG"), src("Hafen.jpg"), src("Sonnenuntergang.jpg")];
    v.start_job(Op::Copy { sources, to: PathBuf::from("/media/stick"), room: v.room.kind() });
    let id = v.jobs.last().expect("the job").id;
    let side = |p: PathBuf, size| Side { name: Name::new(p.file_name().unwrap()), path: p, kind: EntryKind::File, size, modified: at(3) };
    let q = Conflict { source: side(src("Hafen.jpg"), 5_872_025), target: side(PathBuf::from("/media/stick/Hafen.JPG"), 6_081_740), why: Why::Meets { fstype: "vfat".into() }, replace: Ok(()) };
    let meeting = Meeting { dir: PathBuf::from("/media/stick"), names: vec![Name::new("Hafen.JPG".as_ref()), Name::new("Hafen.jpg".as_ref())], fstype: "vfat".into() };
    let mb = |x: f64| (x * 1048576.0) as u64;
    let p = Progress { items_done: 1, items_total: 3, bytes_done: mb(5.8), bytes_total: mb(17.0), phase: Phase::Asking, current: Some(src("Hafen.jpg")), meetings: vec![meeting] };
    v.job_state(id, p, Some(q));
    v.tick(std::time::Instant::now());
    id
}

/// Every hit box of a layout, grouped by the row it belongs to.
pub fn boxes(lay: &Layout) -> Vec<(&'static str, Hit, R)> {
    let mut v: Vec<(&'static str, Hit, R)> = Vec::new();
    v.extend(lay.tools.iter().map(|(t, r)| ("bar", Hit::Tool(*t), *r)));
    v.extend(lay.rounds.iter().map(|(h, r)| ("row", *h, *r)));
    v.push(("row", Hit::Search, lay.search));
    v.extend(lay.crumbs.iter().map(|(i, r)| ("crumbs", Hit::Crumb(*i), *r)));
    v.extend(lay.nav_rows.iter().enumerate().map(|(i, r)| ("nav", Hit::Nav(i), *r)));
    v.extend(lay.status_modes.iter().map(|(m, r)| ("status", Hit::StatusView(*m), *r)));
    match &lay.body {
        Body::Pc { folders, drives, .. } => {
            v.extend(folders.iter().enumerate().map(|(i, r)| ("pc", Hit::Pinned(i), *r)));
            v.extend(drives.iter().enumerate().map(|(i, r)| ("pc", Hit::Drive(i), *r)));
        }
        Body::Items { head, cells, grid, .. } => {
            if let Some((_, cols)) = head {
                v.extend(cols.iter().zip(crate::files_look::Col::ALL).map(|(r, c)| ("head", Hit::Column(c), *r)));
            }
            v.extend(cells.iter().filter(|(_, r)| r.y >= grid.view.y && r.bottom() <= grid.view.bottom()).map(|(i, r)| ("items", Hit::Item(*i), *r)));
        }
        Body::Lines { .. } => {}
    }
    for (level, m) in lay.floats.menus.iter().enumerate() {
        let name = if level == 0 { "menu" } else { "submenu" };
        v.extend(m.entries.iter().enumerate().filter(|(_, r)| r.h > crate::files_layout_float::SEP_H).map(|(i, r)| (name, Hit::Menu(level, i), *r)));
    }
    if let Some(c) = &lay.floats.copy {
        v.extend(c.choices.iter().enumerate().map(|(i, r)| ("copy", Hit::Choice(i), *r)));
        v.extend(c.buttons.iter().map(|(b, r)| ("copy", Hit::Button(*b), *r)));
        if let Some(f) = c.for_all {
            v.push(("copy", Hit::ForAll, f));
        }
    }
    if let Some(p) = &lay.floats.props {
        v.push(("props", Hit::PropsClose, p.close));
    }
    v
}

/// The middle of the part `h` of the view as laid out now.
pub fn spot(v: &View, h: Hit) -> (f32, f32) {
    let (_, lay) = v.laid_out().expect("laid out");
    let r = boxes(&lay).into_iter().find(|(_, x, _)| *x == h).map(|(_, _, r)| r).unwrap_or_else(|| panic!("{h:?} is not on screen"));
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}
