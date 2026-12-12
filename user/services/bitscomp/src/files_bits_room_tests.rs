//! Wave 61: the room rule. A BitsOS room opens the file view in the BitsOS look (its argv says so, so a restored
//! session finds it again), a Windows room keeps the Windows look with its argv as before wave 61; a drive path
//! never opens in a BitsOS room; the look's view begins at the person's folder or the Linux path given.

use std::path::PathBuf;

use smithay::reexports::wayland_server::Display;

use crate::files_page::{BITS_WORD, argv, look_of, name_in, title_tail};
use crate::files_proc::PC_WORD;
use crate::room::RoomKind;
use crate::state::App;

/// Each room's look, and its argv both ways.
#[test]
fn each_room_opens_its_look() {
    let bits = argv(RoomKind::BitsOs, None);
    assert_eq!(&bits[1..], ["page", "dateien", BITS_WORD]);
    assert_eq!(look_of(&bits[3..]), (RoomKind::BitsOs, ""));
    let at = argv(RoomKind::BitsOs, Some("/data/home/1000/Bilder"));
    assert_eq!(look_of(&at[3..]), (RoomKind::BitsOs, "/data/home/1000/Bilder"));
    let win = argv(RoomKind::Windows, Some("D:\\Bilder"));
    assert_eq!(look_of(&win[3..]), (RoomKind::Windows, "D:\\Bilder"));
    assert_eq!(look_of(&[]), (RoomKind::Windows, PC_WORD), "a session of wave 60 restores the Windows look");
    assert_eq!(look_of(&[PC_WORD.to_string()]), (RoomKind::Windows, PC_WORD));
    assert!(crate::room::restartable(&at), "a restored session starts it again");
    assert_eq!((name_in(RoomKind::BitsOs), name_in(RoomKind::Windows)), ("Dateien", "Datei-Explorer"));
    assert_eq!((title_tail(RoomKind::BitsOs), title_tail(RoomKind::Windows)), (" · Dateien", " – Datei-Explorer"));
}

/// A drive path asked for in a BitsOS room starts nothing and says why (real Linux paths there).
#[test]
fn a_drive_path_starts_nothing_in_a_bitsos_room() {
    let d = Display::<App>::new().expect("display");
    let mut app = App::new(d.handle(), "wl-files-bits-room".into(), (2560, 1440));
    assert_eq!(app.room(), RoomKind::BitsOs);
    app.files_open(Some("D:\\Bilder"), crate::address::Where::Tile, None);
    assert!(app.spawned.is_empty() && app.pending_open.is_empty());
    assert!(app.desk.notice.as_ref().is_some_and(|n| n.text.contains("Laufwerksbuchstabe")), "{:?}", app.desk.notice);
}

/// The look begins at the person's folder, or at a Linux path; something else is said and the folder shown.
#[test]
fn the_look_begins_at_the_persons_folder() {
    use crate::files_bits::BitsCmd;
    use crate::files_model::{Cmd, Place};
    let mut v = crate::files_bits_test_fix::bare();
    let out = v.bits_start("");
    assert_eq!(v.place, Place::Folder(PathBuf::from(crate::files_bits_test_fix::HOME)));
    assert!(
        out.contains(&Cmd::Bits(BitsCmd::Devices))
            && out.contains(&Cmd::List(PathBuf::from(crate::files_bits_test_fix::HOME)))
    );
    let mut v = crate::files_bits_test_fix::bare();
    v.bits_start("/data/windows");
    assert_eq!(v.place, Place::Folder(PathBuf::from("/data/windows")));
    let mut v = crate::files_bits_test_fix::bare();
    v.bits_start("D:\\Bilder");
    assert_eq!(v.place, Place::Folder(PathBuf::from(crate::files_bits_test_fix::HOME)));
    assert_eq!(v.note, Some(crate::files_bits_text::no_letters("D:\\Bilder")), "the drive letters' line, as typed");
    assert_eq!(v.room, bitsfiles::Room::BitsOs, "real Linux paths, dot files hidden");
}

/// Wave 61 integration (BL's request to FA's engine): Dieser PC's answer carries the drive map's Windows room; a
/// BitsOS room's view keeps `Room::BitsOs`, so its copies carry the BitsOS kind (a copy into its own folder is
/// refused as cp refuses it) and its sorting keeps Dolphin's folders first. A Windows view takes the map.
#[test]
fn dieser_pcs_answer_keeps_a_bitsos_views_room() {
    use crate::files_test_fix as win;
    let mut v = crate::files_bits_test_fix::view();
    v.pc_read(bitsfiles::Room::Windows(win::map()), win::pc());
    assert_eq!(v.room, bitsfiles::Room::BitsOs);
    assert_eq!(v.room.kind(), bitsfiles::RoomKind::BitsOs);
    let w = win::view();
    assert!(matches!(w.room, bitsfiles::Room::Windows(_)), "the Windows look takes the drive map's room");
}
