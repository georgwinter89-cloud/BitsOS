//! Wave 61: the copy card's data (Geteilt.dc.html): its title names the target by its crumbs, its figures the
//! bytes and the file, its time what is left at the rate so far; Anhalten and Abbrechen reach the job; the file
//! arriving shows "wird kopiert" in the pane of its target; the information panel and the status line say what
//! the draft says of the selection.

use std::time::{Duration, Instant};

use super::*;
use crate::files_bits_test_fix as fix;
use crate::files_look::Btn;
use crate::files_model::Cmd;

/// The copy card's title names the target by its crumbs, its figures the bytes and the file, its time what is left; Anhalten and Abbrechen reach the job.
#[test]
fn the_copy_card() {
    let mut v = fix::split_view();
    let id = fix::copying(&mut v);
    let since = v.jobs[0].since;
    let c = v.card_look(since + Duration::from_secs(10)).expect("the card");
    assert_eq!(c.title, "3 Elemente nach USB-Stick › Sicherung");
    assert_eq!(c.left, "1,2 GB von 2,9 GB · Urlaubsvideo.mp4");
    assert_eq!(c.right, "noch etwa 15 s", "1,7 GB at 0,12 GB a second");
    assert_eq!(
        c.buttons.iter().map(|(b, s)| (*b, s.as_str())).collect::<Vec<_>>(),
        [(Btn::Pause, "Anhalten"), (Btn::Cancel, "Abbrechen")]
    );
    assert_eq!(v.card_look(since).unwrap().right, "", "nothing said before a second went");
    assert_eq!(v.click(Hit::Button(Btn::Pause)), [Cmd::Pause(id)]);
    assert_eq!(v.click(Hit::Button(Btn::Cancel)), [Cmd::Cancel(id)]);
    assert!(eta(&v.jobs[0], Instant::now()).starts_with("noch etwa") || eta(&v.jobs[0], Instant::now()).is_empty());
}

/// The file a copy is writing shows as "wird kopiert" in the pane of its target folder.
#[test]
fn the_file_being_copied_in_shows_in_its_target() {
    let mut v = fix::split_view();
    fix::copying(&mut v);
    crate::files_bits::swap_panes(&mut v);
    let stick = "/media/stick/Sicherung";
    v.entries.push(crate::files_test_fix::entry(stick, "Urlaubsvideo.mp4", false, 1_288_490_188));
    crate::files_bits::swap_panes(&mut v);
    let look = v.bits_look().unwrap();
    let other = &look.panes[1];
    let i = other.items.items.iter().position(|it| it.name == "Urlaubsvideo.mp4").expect("listed");
    assert!(other.extra[i].copying);
    assert!(other.extra.iter().filter(|x| x.copying).count() == 1);
    assert!(!look.panes[0].extra.iter().any(|x| x.copying), "not in its source");
}

/// Main.dc.html's lines: the status line's count and selection, the free space, the slider in Symbole; the
/// information panel's rows of the one selected file with its Linux place and the case twin's note.
#[test]
fn the_status_line_and_the_information() {
    let mut v = fix::view();
    let look = v.bits_look().unwrap();
    let bar = look.bar.as_ref().unwrap();
    assert_eq!(bar.count, "12 Elemente (3 Ordner, 9 Dateien)");
    assert_eq!(bar.selection, "1 ausgewählt, 4,2 MB");
    assert_eq!((bar.free.as_str(), bar.slider), ("612 GB frei", Some(3)));
    let info = look.info.as_ref().unwrap();
    assert_eq!(info.title, "Hafen.jpg");
    let keys: Vec<&str> = info.rows.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(keys, ["Typ", "Größe", "Geändert", "Ort"]);
    assert_eq!(info.rows[3].value, "/data/home/1000/Bilder");
    assert_eq!(info.rows.iter().map(|r| r.mono).collect::<Vec<_>>(), [false, false, false, true], "the place in mono");
    assert_eq!(info.note, "Hafen.jpg und Hafen.JPG sind zwei Dateien: Groß und klein zählt, wie unter Linux.");
    assert!(info.open_with && info.picture);
    v.b_mut().dims = Some((v.selected_paths()[0].clone(), Some((4032, 3024))));
    let rows = v.bits_look().unwrap().info.unwrap().rows;
    assert!(
        rows.iter().any(|r| (r.label.as_str(), r.value.as_str()) == ("Abmessung", "4032 × 3024")),
        "a size from the PNG's header where one was read"
    );
    v.set_mode(crate::files_look::Mode::Details);
    assert_eq!(v.bits_look().unwrap().bar.unwrap().slider, None, "the keys' hint in Details (Baum.dc.html)");
    let t = fix::tree_view().bits_look().unwrap();
    assert_eq!(t.bar.unwrap().count, "6 Elemente, davon 4 versteckt");
    let p = fix::split_look();
    assert_eq!(p.panes[0].status, "6 Elemente · 3 ausgewählt, 2,9 GB · 612 GB frei");
}

/// The rights as `ls -l` writes them.
#[test]
fn rights_as_ls_writes_them() {
    assert_eq!(rights(0o40750), "rwxr-x---");
    assert_eq!(rights(0o100640), "rw-r-----");
    assert_eq!(rights(0o1777), "rwxrwxrwt");
    assert_eq!(rights(0o4755), "rwsr-xr-x");
    let t = fix::tree_view().bits_look().unwrap();
    assert!(
        t.panes[0].rights && t.panes[0].extra.iter().all(|x| !x.rights.is_empty()),
        "the rights column alone in Details"
    );
    assert!(t.panes[0].extra.iter().filter(|x| x.hidden).count() == 4, "hidden shown slanted");
}

/// A PNG's size comes from its header alone.
#[test]
fn a_pngs_size_from_its_header() {
    let mut h = [0u8; 24];
    h[..8].copy_from_slice(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']);
    h[12..16].copy_from_slice(b"IHDR");
    h[16..20].copy_from_slice(&4032u32.to_be_bytes());
    h[20..24].copy_from_slice(&3024u32.to_be_bytes());
    assert_eq!(crate::files_bits_disk::header_size(&h), Some((4032, 3024)));
    h[1] = b'X';
    assert_eq!(crate::files_bits_disk::header_size(&h), None);
}

/// Wave 61 integration (BL's request B): "Endgültig löschen?" (FA's files_forever) where no Papierkorb is shows in
/// the BitsOS look's card with its words and Ja and Nein, the panes dimmed behind it; the look's own keys do not
/// reach the panes while it asks; Enter takes the proposed Nein (Georg 28.11.) and deletes nothing, Tab to Ja and
/// Enter deletes for good only what it asked for, and the running delete keeps its name.
#[test]
fn the_card_asks_before_a_delete_for_good() {
    use bitsfiles::{End, Error, Kind, Op, Outcome, Report};
    use smithay::input::keyboard::Keysym as K;
    let paths = vec![std::path::PathBuf::from("/tmp/b.txt")];
    let why = "Auf diesem Laufwerk (tmpfs) gibt es keinen Papierkorb; nichts wurde gelöscht oder ersetzt.";
    let asking = || {
        let mut v = fix::view();
        v.start_job(Op::Delete { paths: paths.clone() });
        let id = v.jobs[0].id;
        let e = Error { kind: Kind::NoTrash(why.into()), path: Some(paths[0].clone()) };
        v.job_done(id, Outcome { end: End::Failed(e), report: Report { forever: paths.clone(), ..Report::default() } });
        v
    };
    let mut v = asking();
    let l = v.bits_look().expect("the look");
    let c = l.card.expect("the question");
    assert_eq!(c.title, "Endgültig löschen?");
    assert_eq!(c.lines, ["Möchten Sie „b.txt“ wirklich endgültig löschen?", why]);
    assert_eq!(c.buttons, [(Btn::Yes, "Ja".to_string()), (Btn::No, "Nein".to_string())]);
    assert!(l.dim, "the panes wait behind it");
    for sym in [K::F3, K::F7, K::Delete] {
        assert!(fix::key(&mut v, sym, Default::default()).is_empty(), "{sym:?} reached the panes");
    }
    assert!(!v.b().split(), "F3 did not split behind the question");
    assert_eq!(c.focus, Some(crate::files_look::Hit::Button(Btn::No)), "the card proposes Nein");
    let mut asked = asking();
    assert!(fix::key(&mut asked, K::Return, Default::default()).is_empty(), "Enter on the proposed Nein");
    assert!(asked.bits_look().unwrap().card.is_none() && asked.jobs.is_empty(), "nothing deleted, the card gone");
    assert!(fix::key(&mut v, K::Tab, Default::default()).is_empty());
    let c = fix::key(&mut v, K::Return, Default::default());
    assert!(matches!(c.as_slice(), [Cmd::Job(_, Op::DeleteForever { paths: p })] if *p == paths), "{c:?}");
    v.tick(Instant::now() + Duration::from_secs(60));
    let card = v.bits_look().and_then(|l| l.card).expect("the running delete's card");
    assert_eq!(card.title, "1 Element wird endgültig gelöscht", "the running delete keeps its name");
}
