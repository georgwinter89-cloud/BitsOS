use super::disk;
use crate::{Room, drive_name, drives, pinned, space};
use laufwerke::{DriveId, Layout, Letter, Letters, Map, Volume};
use std::path::PathBuf;

/// Dieser PC: C:, D: and a stick with their names and statfs space, C: and D: the same numbers; the six pinned folders of the home in the draft's order, only where they exist
#[test]
fn this_pc_shows_the_drives_and_the_pinned_folders() {
    let d = disk("places");
    std::fs::create_dir_all(d.join("windows/drive_c")).unwrap();
    let stick = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let id = DriveId::FatSerial(0x1a2b_3c4d);
    let mut letters = Letters::default();
    letters.assign(&id).unwrap();
    let vol = Volume { mount: stick.clone(), fstype: "vfat".into(), source: "/dev/msd1p1".into(), id: Some(id), label: None };
    let map = Map::build(&Layout::under(&d), &letters, &[vol]).map;
    let ds = drives(&map);
    let named: Vec<(char, &str)> = ds.iter().map(|x| (x.letter.as_char(), x.name.as_str())).collect();
    assert_eq!(named, [('C', "Windows"), ('D', "Daten"), ('E', "USB-Stick")]);
    let (c, dd) = (ds[0].space.clone().unwrap(), ds[1].space.clone().unwrap());
    assert!(c.total > 0 && c.free <= c.total);
    assert_eq!(c.total, dd.total, "C: lies inside D:'s volume");
    assert_eq!(ds[2].root, stick);
    assert!(ds[2].space.is_ok());
    assert!(space(&d.join("nirgends")).is_err());
    let home = d.join("home/1000");
    std::fs::create_dir_all(&home).unwrap();
    assert!(pinned(&home).is_empty(), "only folders that exist");
    std::fs::create_dir_all(home.join("Downloads")).unwrap();
    let p = pinned(&home);
    assert_eq!(p.len(), 1);
    assert_eq!((p[0].name, p[0].path.clone()), ("Downloads", home.join("Downloads")));
    // Georg 27.11.: the other five beside Downloads, in the draft's order whatever order they were made in.
    for n in ["Videos", "Bilder", "Desktop", "Musik", "Dokumente"] {
        std::fs::create_dir_all(home.join(n)).unwrap();
    }
    std::fs::write(home.join("Fotos"), "").unwrap();
    let p = pinned(&home);
    assert_eq!(p.iter().map(|x| x.name).collect::<Vec<_>>(), ["Desktop", "Downloads", "Dokumente", "Bilder", "Musik", "Videos"]);
    assert!(p.iter().all(|x| x.path == home.join(x.name)));
    std::fs::remove_dir(home.join("Musik")).unwrap();
    std::fs::write(home.join("Musik"), "").unwrap();
    assert!(!pinned(&home).iter().any(|x| x.name == "Musik"), "a file of that name is no folder");
    assert_eq!(map.root(Letter::new('E').unwrap()), Some(stick.as_path()));
    let _ = std::fs::remove_dir_all(&d);
}

/// The address line takes D:\Bilder or /data/Bilder in a Windows room and shows the Windows form there; a BitsOS room takes Linux paths
#[test]
fn the_address_line_takes_both_forms_in_a_windows_room() {
    let room = Room::Windows(Map::build(&Layout::bitsos(), &Letters::default(), &[]).map);
    assert_eq!(room.address("D:\\Bilder"), Ok(PathBuf::from("/data/Bilder")));
    assert_eq!(room.address("d:\\Bilder\\"), Ok(PathBuf::from("/data/Bilder")));
    assert_eq!(room.address(" /data/Bilder "), Ok(PathBuf::from("/data/Bilder")));
    assert_eq!(room.address("C:\\Program Files"), Ok(PathBuf::from("/data/windows/drive_c/Program Files")));
    assert!(room.address("D:\\system").is_err(), "a folder the map hides");
    assert!(room.address("Bilder").is_err());
    assert_eq!(room.location(std::path::Path::new("/data/Bilder")).windows, Some(Ok("D:\\Bilder".into())));
    assert_eq!(room.location(std::path::Path::new("/data")).windows, Some(Ok("D:\\".into())));
    assert!(Room::BitsOs.address("D:\\Bilder").is_err());
    assert_eq!(Room::BitsOs.address("/data/Bilder"), Ok(PathBuf::from("/data/Bilder")));
}

/// Georg 27.11.: a stick shows its own label (FAT pads it with blanks at the end; "NO NAME" is none), else "USB-Stick"; C: and D: keep their names
#[test]
fn a_stick_shows_its_own_label() {
    let d = disk("label");
    let (e, f) = (DriveId::FatSerial(1), DriveId::FatSerial(2));
    let mut letters = Letters::default();
    letters.assign(&e).unwrap();
    letters.assign(&f).unwrap();
    let vol = |at: &str, id, label: Option<&str>| Volume { mount: d.join(at), fstype: "vfat".into(), source: "/dev/msd1p1".into(), id: Some(id), label: label.map(str::to_string) };
    let map = Map::build(&Layout::under(&d), &letters, &[vol("e", e, Some("URLAUB     ")), vol("f", f, Some("   "))]).map;
    let named: Vec<(char, String)> = drives(&map).into_iter().map(|x| (x.letter.as_char(), x.name)).collect();
    assert_eq!(named, [('C', "Windows".into()), ('D', "Daten".into()), ('E', "URLAUB".into()), ('F', "USB-Stick".into())]);
    assert_eq!(drive_name(Letter::new('G').unwrap(), None), "USB-Stick");
    assert_eq!(drive_name(Letter::new('G').unwrap(), Some("NO NAME    ")), "USB-Stick", "mkfs.fat's placeholder is no label");
    assert_eq!(drive_name(Letter::new('G').unwrap(), Some(" FOTOS     ")), " FOTOS", "only the pad at the end goes, as blkid strips it");
    assert_eq!(drive_name(Letter::D, Some("BITSOS")), "Daten", "D: is the data area whatever its file system calls itself");
    let _ = std::fs::remove_dir_all(&d);
}
