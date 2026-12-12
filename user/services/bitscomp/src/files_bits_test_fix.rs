//! Wave 61: what the BitsOS look's host tests share: the three boards' moments (plan/spec/dateiansicht-bitsos/
//! project) as the view holds them, at the draft's size. The engine is not run: the view gets its answers as the
//! process would hand them over (the devices, the listings with their facts, the tree's folders).

use std::path::PathBuf;
use std::time::Duration;

use bitsfiles::{DriveInfo, Entry, Listing, Space};
use laufwerke::Letter;
use smithay::input::keyboard::Keysym as K;

use crate::files_bits::{Count, Devices, Facts, Node, Write};
use crate::files_bits_layout::{Layout, layout};
use crate::files_bits_look::{BitsHit, BitsLook};
use crate::files_input::Mods;
use crate::files_layout::{Metrics, R};
use crate::files_look::{Hit, Mode};
use crate::files_model::{Cmd, Place, View};
use crate::files_test_fix::{self as fix, GB, entry};

pub const HOME: &str = "/data/home/1000";

pub fn devices() -> Devices {
    let orte = crate::files_bits::ORTE.into_iter().map(|n| (n, PathBuf::from(HOME).join(n))).collect();
    let drive = |c: char, root: &str, name: &str, space| DriveInfo {
        letter: Letter::new(c).unwrap(),
        root: PathBuf::from(root),
        name: name.into(),
        space: Ok(space),
    };
    let drives = vec![
        drive('D', "/data", "Daten", Space { free: 612 * GB, total: 884 * GB }),
        drive('E', "/media/stick", "USB-Stick", Space { free: 16 * GB + 400 * (1 << 20), total: 63 * GB }),
    ];
    Devices { orte, drives, c_root: Some(PathBuf::from("/data/windows/drive_c")), error: None }
}

/// The Main board's Bilder: three folders and nine pictures.
pub fn bilder() -> Vec<Entry> {
    let d = &format!("{HOME}/Bilder");
    let mut v =
        vec![entry(d, "Bildschirmfotos", true, 0), entry(d, "Hintergründe", true, 0), entry(d, "Urlaub 2026", true, 0)];
    for (n, s) in [
        ("Hafen.jpg", 4_404_019),
        ("Hafen.JPG", 3_100_000),
        ("Berge.png", 2_000_000),
        ("Katze.webp", 900_000),
        ("Sonnenuntergang.jpg", 5_000_000),
        ("Steam-Screenshot.png", 1_200_000),
        ("Familienfeier.heic", 3_300_000),
        ("Logo-Entwurf.svg", 40_000),
        ("Wiese.jpg", 2_600_000),
    ] {
        v.push(entry(d, n, false, s));
    }
    v
}

/// A BitsOS look's view at the draft's size with its devices known (no folder listed yet).
pub fn bare() -> View {
    let mut v = View::bits(PathBuf::from(HOME));
    v.geo = Some(fix::geo());
    v.size = fix::board_size(&fix::geo());
    v.b_mut().devices = devices();
    v
}

/// The view's pane gets the listing of `dir` as the engine would give it (with the facts this look shows).
pub fn list(v: &mut View, dir: &str, entries: Vec<Entry>) {
    let facts = Facts {
        modes: entries.iter().map(|e| (e.name.raw.clone(), if e.folder_like() { 0o40750 } else { 0o100640 })).collect(),
        inside: entries
            .iter()
            .filter(|e| e.folder_like())
            .map(|e| (e.name.raw.clone(), Count { at: e.modified, shown: 12, all: 14 }))
            .collect(),
        free: Some(Ok(Space { free: 612 * GB, total: 884 * GB })),
        fs: Some(Ok(("ext4".into(), false))),
    };
    v.b_mut().facts.insert(PathBuf::from(dir), facts);
    v.go(Place::Folder(PathBuf::from(dir)));
    let seq = v.seq;
    v.listed(seq, Ok(Listing { dir: PathBuf::from(dir), entries, hidden: 0, unreadable: Vec::new() }));
}

/// Main.dc.html: Bilder in Symbole, Hafen.jpg selected.
pub fn view() -> View {
    let mut v = bare();
    list(&mut v, &format!("{HOME}/Bilder"), bilder());
    v.sel.only("Hafen.jpg".as_ref());
    v
}

pub fn key(v: &mut View, sym: K, m: Mods) -> Vec<Cmd> {
    let text = match sym {
        K::Tab => "\t",
        _ => "",
    };
    v.bits_key(sym, text, m, Duration::ZERO)
}

pub fn ctrl() -> Mods {
    Mods { ctrl: true, ..Mods::default() }
}

pub fn alt() -> Mods {
    Mods { alt: true, ..Mods::default() }
}

/// Geteilt.dc.html: Downloads in Details at the left (three files selected, active), the stick's Sicherung in
/// Symbole at the right.
pub fn split_view() -> View {
    let mut v = bare();
    let dl = format!("{HOME}/Downloads");
    let files = vec![
        entry(&dl, "Rechnungen", true, 0),
        entry(&dl, "Urlaubsvideo.mp4", false, 2_254_857_830),
        entry(&dl, "Fotos-Sommer.zip", false, 817_889_280),
        entry(&dl, "Mietvertrag.pdf", false, 1_468_006),
        entry(&dl, "README.TXT", false, 2048),
        entry(&dl, "readme.txt", false, 3072),
    ];
    list(&mut v, &dl, files);
    v.set_mode(Mode::Details);
    let cmds = v.toggle_split();
    assert_eq!(cmds, [Cmd::Bits(crate::files_bits::BitsCmd::ListParked)]);
    crate::files_bits::swap_panes(&mut v);
    let stick = "/media/stick/Sicherung";
    let s = vec![
        entry(stick, "Alte Fotos", true, 0),
        entry(stick, "Steuer", true, 0),
        entry(stick, "Lebenslauf.odt", false, 30_000),
    ];
    list(&mut v, stick, s);
    v.set_mode(Mode::Icons);
    crate::files_bits::swap_panes(&mut v);
    for n in ["Urlaubsvideo.mp4", "Fotos-Sommer.zip", "Mietvertrag.pdf"] {
        v.sel.set.insert(n.into());
    }
    v.sel.focus = Some("Urlaubsvideo.mp4".into());
    v
}

/// Baum.dc.html: the person's folder in Details with hidden files shown, the tree open down to it, the address as
/// text completing `.c`.
pub fn tree_view() -> View {
    let mut v = bare();
    v.show_hidden = true;
    let mut files = vec![
        entry(HOME, ".cache", true, 0),
        entry(HOME, ".config", true, 0),
        entry(HOME, ".local", true, 0),
        entry(HOME, "Bilder", true, 0),
        entry(HOME, "notizen.txt", false, 4096),
        entry(HOME, ".bash_history", false, 18_000),
    ];
    for e in &mut files {
        e.hidden = e.name.shown.starts_with('.');
    }
    list(&mut v, HOME, files);
    v.set_mode(Mode::Details);
    v.b_mut().tree_on = true;
    let asks = v.tree_follow();
    assert!(!asks.is_empty(), "the tree asks for the folders down to the person's");
    let node = |p: &str, w: Write| Node {
        name: PathBuf::from(p).file_name().unwrap().to_os_string(),
        path: PathBuf::from(p),
        write: w,
    };
    v.tree_read(
        "/".into(),
        Ok(vec![
            node("/bin", Write::ReadOnly),
            node("/data", Write::No),
            node("/dev", Write::No),
            node("/tmp", Write::Yes),
            node("/usr", Write::ReadOnly),
        ]),
    );
    v.tree_read(
        "/data".into(),
        Ok(vec![node("/data/appdata", Write::No), node("/data/home", Write::No), node("/data/windows", Write::Yes)]),
    );
    v.tree_read("/data/home".into(), Ok(vec![node(HOME, Write::Yes), node("/data/home/system", Write::ReadOnly)]));
    v.begin_address();
    if let Some(f) = v.address.as_mut() {
        *f = crate::files_field::Field::new(&format!("{HOME}/.c"));
    }
    v.complete_typed();
    v.complete_read(PathBuf::from(HOME), Ok(vec![".cache".into(), ".config".into(), ".local".into(), "Bilder".into()]));
    v.complete_step(1);
    v
}

/// The Geteilt board as its look.
pub fn split_look() -> BitsLook {
    split_view().bits_look().expect("a look")
}

pub fn laid(l: &BitsLook) -> Layout {
    layout(l, &Metrics::new(&l.geo))
}

/// Every hit box of a layout, grouped by the row it belongs to (boxes of one row never overlap).
pub fn boxes(look: &BitsLook, lay: &Layout) -> Vec<(&'static str, Hit, R)> {
    let mut v: Vec<(&'static str, Hit, R)> = vec![
        ("bar", Hit::Back, lay.back),
        ("bar", Hit::Forward, lay.forward),
        ("bar", Hit::Bits(BitsHit::Split), lay.split),
        ("bar", Hit::Bits(BitsHit::Search), lay.search),
        ("bar", Hit::Bits(BitsHit::Menu), lay.menu),
    ];
    if let Some(h) = lay.hidden {
        v.push(("bar", Hit::Bits(BitsHit::Hidden), h));
    }
    if let Some((_, sw)) = &lay.switch {
        v.extend(sw.iter().map(|(m, r)| ("bar", Hit::Bits(BitsHit::View(*m)), *r)));
    }
    if let Some(a) = &lay.address {
        v.extend(a.crumbs.iter().map(|(i, r)| ("crumbs", Hit::Bits(BitsHit::Crumb(*i)), *r)));
        if a.edit.is_some() {
            v.push(("bar", Hit::Address, a.r));
        }
    }
    for (i, p) in lay.places.iter().enumerate() {
        v.push((
            "places",
            Hit::Bits(BitsHit::Place(i)),
            match p.eject {
                Some(e) => R::new(p.r.x, p.r.y, e.x - p.r.x, p.r.h),
                None => p.r,
            },
        ));
        if let Some(e) = p.eject {
            v.push(("places", Hit::Bits(BitsHit::Eject(i)), e));
        }
    }
    if let (Some(t), crate::files_bits_look::Left::Tree(tl)) = (&lay.tree, &look.left) {
        for (i, r) in t.rows.iter().enumerate().filter(|(_, r)| r.y >= t.view.y && r.bottom() <= t.view.bottom()) {
            let tw = crate::files_bits_layout::twist(*r, tl.rows[i].depth);
            v.push(("tree", Hit::Bits(BitsHit::Twist(i)), tw));
            v.push(("tree", Hit::Bits(BitsHit::Tree(i)), R::new(tw.right(), r.y, r.right() - tw.right(), r.h)));
        }
    }
    for (i, p) in lay.panes.iter().enumerate() {
        if i != look.active {
            v.push(("other", Hit::Bits(BitsHit::Other), p.r));
            continue;
        }
        v.extend(lay.pane_crumbs[i].iter().map(|(c, r)| ("pane crumbs", Hit::Bits(BitsHit::Crumb(*c)), *r)));
        if let Some((_, cols)) = &p.head {
            v.extend(cols.iter().filter_map(|(h, r)| match h {
                crate::files_bits_layout_panes::Head::Col(c) => Some(("head", Hit::Column(*c), *r)),
                crate::files_bits_layout_panes::Head::Rights => None,
            }));
        }
        let it = &look.panes[i].items;
        for n in it.first..it.first + it.items.len() {
            let r = p.grid.cell(n, it.scroll);
            if r.y >= p.grid.view.y && r.bottom() <= p.grid.view.bottom() {
                v.push(("items", Hit::Item(n), r));
            }
        }
    }
    if let Some(o) = lay.info.as_ref().and_then(|i| i.open_with) {
        v.push(("info", Hit::Bits(BitsHit::OpenWith), o));
    }
    if let Some((_, track)) = lay.bar.as_ref().and_then(|b| b.slider) {
        for s in 1..=crate::files_bits::SLIDER_MAX {
            let x = track.x + (s as f32 - 1.0) / 4.0 * track.w;
            v.push((
                "slider",
                Hit::Bits(BitsHit::Slider(s)),
                R::new((x - 8.0).max(track.x), track.y, 16.0_f32.min(track.right() - (x - 8.0).max(track.x)), track.h),
            ));
        }
    }
    if let Some((_, rows)) = &lay.complete {
        v.extend(rows.iter().enumerate().map(|(i, r)| ("complete", Hit::Bits(BitsHit::Complete(i)), *r)));
    }
    if let Some(c) = &lay.card {
        v.extend(c.buttons.iter().map(|(b, r)| ("card", Hit::Button(*b), *r)));
        v.extend(c.choices.iter().enumerate().filter(|(_, r)| r.w > 0.0).map(|(i, r)| ("card", Hit::Choice(i), *r)));
        if let Some(f) = c.for_all {
            v.push(("card", Hit::ForAll, f));
        }
    }
    for (level, m) in lay.floats.menus.iter().enumerate() {
        v.extend(
            m.entries
                .iter()
                .enumerate()
                .filter(|(_, r)| r.h > crate::files_layout_float::SEP_H)
                .map(|(i, r)| (if level == 0 { "menu" } else { "submenu" }, Hit::Menu(level, i), *r)),
        );
    }
    v
}

/// The middle of the part `h` of the view as laid out now.
pub fn spot(v: &View, h: Hit) -> (f32, f32) {
    let look = v.bits_look_with(None).expect("a look");
    let lay = laid(&look);
    let r = boxes(&look, &lay)
        .into_iter()
        .find(|(_, x, _)| *x == h)
        .map(|(_, _, r)| r)
        .unwrap_or_else(|| panic!("{h:?} is not on screen"));
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

/// Geteilt.dc.html's copy: three files onto the stick, 1,2 of 2,9 GB, running.
pub fn copying(v: &mut View) -> u64 {
    use bitsfiles::{Op, Phase, Progress};
    let dl = PathBuf::from(HOME).join("Downloads");
    let sources = ["Urlaubsvideo.mp4", "Fotos-Sommer.zip", "Mietvertrag.pdf"].map(|n| dl.join(n)).to_vec();
    v.start_job(Op::Copy { sources, to: "/media/stick/Sicherung".into(), room: v.room.kind() });
    let id = v.jobs.last().unwrap().id;
    let p = Progress {
        items_done: 0,
        items_total: 3,
        bytes_done: 1_288_490_188,
        bytes_total: 3_113_851_290,
        phase: Phase::Working,
        current: Some(dl.join("Urlaubsvideo.mp4")),
        meetings: Vec::new(),
    };
    v.job_state(id, p, None);
    v.tick(std::time::Instant::now() + crate::files_jobs::SHOW_AFTER);
    id
}
