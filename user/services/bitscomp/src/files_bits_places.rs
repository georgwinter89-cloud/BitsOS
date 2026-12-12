//! Wave 61: the places panel (Main.dc.html: Orte with the person's folder, its five folders and the Papierkorb;
//! Geräte with the data volume and each stick, a bar of its fill and a stick's eject; System with the root) and the
//! crumbs of a place (`Persönlicher Ordner › Bilder`, `USB-Stick › Sicherung`, `/ › etc`): the deepest place of the
//! panel that holds the folder begins them, as Dolphin's breadcrumb does. Real Linux paths behind every row, never
//! drive letters; a stick is shown by its name.

use std::path::{Path, PathBuf};

use bitsfiles::DriveInfo;
use laufwerke::Letter;

use crate::files_bits_look::{CrumbLook, DeviceLook, PlaceIco, PlaceRow};
use crate::files_bits_text as bw;
use crate::files_look::Ico;
use crate::files_model::{Place, View};
use crate::files_text as words;

fn orte_icon(name: &str) -> Ico {
    match name {
        "Dokumente" => Ico::Doc,
        "Downloads" => Ico::Download,
        "Bilder" => Ico::Picture,
        "Musik" => Ico::Music,
        "Videos" => Ico::Video,
        _ => Ico::Folder,
    }
}

/// A device's shown name: the data volume "Daten", a stick by its label (FA's answer), else "USB-Stick".
pub fn device_name(d: &DriveInfo) -> String {
    match d.letter {
        Letter::D => bw::DATA.into(),
        _ => {
            let n = d.name.to_string();
            if n.is_empty() { bw::STICK.into() } else { n }
        }
    }
}

pub fn device_look(d: &DriveInfo) -> DeviceLook {
    let (used, caption) = match &d.space {
        Ok(s) if s.total > 0 => (Some(1.0 - s.free as f32 / s.total as f32), bw::free(s.free)),
        Ok(_) => (None, "Kein Platz bekannt".into()),
        Err(e) => (None, e.to_string()),
    };
    // Georg's answer of 27.11.: the bar warns from 90 % used, one rule for both looks (files_model_look::warns).
    let low = d.space.as_ref().is_ok_and(crate::files_model_look::warns);
    DeviceLook { low, used, caption, eject: d.letter.is_for_volumes() }
}

impl View {
    /// The places panel's rows and where each goes.
    pub fn bits_places(&self) -> Vec<(PlaceRow, Place)> {
        let b = self.b();
        let row = |head: Option<&str>, icon: PlaceIco, text: String, place: Place| {
            let r = PlaceRow {
                head: head.map(str::to_string),
                icon,
                text,
                tail: String::new(),
                selected: self.place == place,
                target: false,
                other: false,
                device: None,
            };
            (r, place)
        };
        let mut v =
            vec![row(Some(bw::PLACES), PlaceIco::Ico(Ico::Home), bw::HOME.into(), Place::Folder(self.home.clone()))];
        for (name, path) in &b.devices.orte {
            v.push(row(None, PlaceIco::Ico(orte_icon(name)), (*name).into(), Place::Folder(path.clone())));
        }
        v.push(row(None, PlaceIco::Ico(Ico::Trash), words::TRASH.into(), Place::Trash));
        for (i, d) in b.devices.drives.iter().enumerate() {
            let icon = if d.letter.is_for_volumes() { Ico::Stick } else { Ico::Drive };
            let mut r = row(
                (i == 0).then_some(bw::DEVICES),
                PlaceIco::Ico(icon),
                device_name(d),
                Place::Folder(d.root.clone()),
            );
            r.0.device = Some(device_look(d));
            v.push(r);
        }
        let mut root = row(Some(bw::SYSTEM), PlaceIco::Root, bw::ROOT.into(), Place::Folder(PathBuf::from("/")));
        root.0.tail = "/".into();
        v.push(root);
        if let Some(o) = b.parked.as_ref().and_then(|p| holder(&p.place, v.iter().map(|(_, pl)| pl))) {
            v[o].0.other = true;
        }
        if let Some(hl) = self.drop_place() {
            for (r, t) in &mut v {
                r.target = *t == hl;
            }
        }
        v
    }

    /// The place a drag would drop on now, when it is a place row.
    fn drop_place(&self) -> Option<Place> {
        match (&self.press, self.hover) {
            (
                Some(crate::files_model::Press::Item { dragging: true, .. }),
                Some(crate::files_look::Hit::Bits(crate::files_bits_look::BitsHit::Place(i))),
            ) => self.bits_places().into_iter().nth(i).map(|(_, p)| p),
            _ => None,
        }
    }

    /// The roots the crumbs may begin with: the person's folder, the devices, deepest first.
    fn crumb_roots(&self) -> Vec<(PathBuf, CrumbLook)> {
        let mut v = vec![(self.home.clone(), CrumbLook { icon: Some(Ico::Home), text: bw::HOME.into() })];
        for d in &self.b().devices.drives {
            let icon = if d.letter.is_for_volumes() { Ico::Stick } else { Ico::Drive };
            v.push((d.root.clone(), CrumbLook { icon: Some(icon), text: device_name(d) }));
        }
        v.sort_by_key(|(p, _)| std::cmp::Reverse(p.components().count()));
        v
    }

    /// The crumbs of the pane's place and where each goes.
    pub fn bits_crumbs(&self) -> Vec<(CrumbLook, Place)> {
        crumbs_of(&self.place, &self.crumb_roots())
    }

    /// The crumbs of another place (the parked pane's) with the same roots.
    pub fn bits_crumbs_of(&self, p: &Place) -> Vec<(CrumbLook, Place)> {
        crumbs_of(p, &self.crumb_roots())
    }
}

/// The row of the deepest place that holds `place` (the board rings "USB-Stick" for `USB-Stick › Sicherung`).
fn holder<'a>(place: &Place, rows: impl Iterator<Item = &'a Place>) -> Option<usize> {
    let rows: Vec<&Place> = rows.collect();
    if let Some(i) = rows.iter().position(|r| *r == place) {
        return Some(i);
    }
    let Place::Folder(p) = place else { return None };
    rows.iter()
        .enumerate()
        .filter_map(|(i, r)| match r {
            Place::Folder(f) if p.starts_with(f) => Some((f.components().count(), i)),
            _ => None,
        })
        .max()
        .map(|(_, i)| i)
}

fn crumbs_of(place: &Place, roots: &[(PathBuf, CrumbLook)]) -> Vec<(CrumbLook, Place)> {
    let p = match place {
        Place::Folder(p) => p,
        Place::Trash => return vec![(CrumbLook { icon: Some(Ico::Trash), text: words::TRASH.into() }, Place::Trash)],
        Place::Pc | Place::Start => return Vec::new(),
    };
    let (root, first) = match roots.iter().find(|(r, _)| p.starts_with(r)) {
        Some((r, c)) => (r.clone(), c.clone()),
        None => (PathBuf::from("/"), CrumbLook { icon: None, text: "/".into() }),
    };
    let mut v = vec![(first, Place::Folder(root.clone()))];
    let mut at = root.clone();
    for c in p.strip_prefix(&root).map(Path::components).into_iter().flatten() {
        at.push(c);
        v.push((CrumbLook { icon: None, text: bitsfiles::Name::new(c.as_os_str()).shown }, Place::Folder(at.clone())));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files_bits_test_fix as fix;

    /// The crumbs begin at the deepest place that holds the folder: the person's folder, a stick by its name, else
    /// the root; the Papierkorb is one crumb.
    #[test]
    fn crumbs_begin_at_the_deepest_place() {
        let v = fix::view();
        let texts = |p: &str| {
            v.bits_crumbs_of(&Place::Folder(PathBuf::from(p))).into_iter().map(|(c, _)| c.text).collect::<Vec<_>>()
        };
        assert_eq!(texts("/data/home/1000/Bilder"), ["Persönlicher Ordner", "Bilder"]);
        assert_eq!(texts("/data/home/1000"), ["Persönlicher Ordner"]);
        assert_eq!(texts("/media/stick/Sicherung"), ["USB-Stick", "Sicherung"]);
        assert_eq!(texts("/data/windows"), ["Daten", "windows"]);
        assert_eq!(texts("/etc/ssl"), ["/", "etc", "ssl"]);
        let last = v.bits_crumbs_of(&Place::Folder(PathBuf::from("/media/stick/Sicherung"))).pop().unwrap().1;
        assert_eq!(last, Place::Folder(PathBuf::from("/media/stick/Sicherung")), "each crumb goes to its own folder");
        assert_eq!(v.bits_crumbs_of(&Place::Trash).len(), 1);
    }

    /// The places panel in the draft's order, only the folders that exist, the devices with their bars (warm from
    /// 90 % used) and the stick's eject, the root last.
    #[test]
    fn the_places_in_the_drafts_order() {
        let v = fix::view();
        let rows = v.bits_places();
        let texts: Vec<&str> = rows.iter().map(|(r, _)| r.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Persönlicher Ordner",
                "Dokumente",
                "Downloads",
                "Bilder",
                "Musik",
                "Videos",
                "Papierkorb",
                "Daten",
                "USB-Stick",
                "Wurzel"
            ]
        );
        let heads: Vec<Option<&str>> = rows.iter().map(|(r, _)| r.head.as_deref()).collect();
        assert_eq!(heads[0], Some("Orte"));
        assert_eq!(heads[7], Some("Geräte"));
        assert_eq!(heads[9], Some("System"));
        assert!(rows[3].0.selected, "Bilder is open");
        let stick = rows[8].0.device.clone().expect("a device row");
        assert!(stick.eject && !rows[7].0.device.clone().unwrap().eject, "only a stick ejects");
        assert_eq!(rows[9].1, Place::Folder(PathBuf::from("/")));
        let d = |free: u64, total: u64| DriveInfo {
            letter: Letter::new('E').unwrap(),
            root: "/media/x".into(),
            name: "X".into(),
            space: Ok(bitsfiles::Space { free, total }),
        };
        assert!(device_look(&d(10, 100)).low, "90 % used warns");
        assert!(!device_look(&d(26, 100)).low, "74 % used does not (Georg's 90 %, not the board's colour)");
    }
}
