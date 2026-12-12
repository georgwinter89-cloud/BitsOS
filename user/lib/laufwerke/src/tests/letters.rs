use super::{fat, uuid};
use crate::{DriveId, Letter, LineError, LineWhy, Letters, NoFreeLetter};

fn l(c: char) -> Letter {
    Letter::new(c).unwrap()
}

#[test]
fn letters_are_only_a_to_z() {
    assert_eq!(Letter::new('d'), Letter::new('D'));
    assert_eq!(l('d').dos_name(), "d:");
    assert_eq!(l('d').to_string(), "D:");
    for c in ['1', '.', '/', ':', 'ä', ' '] {
        assert_eq!(Letter::new(c), None, "{c:?}: no dosdevices name like ../x can ever be made");
    }
    assert_eq!(Letter::for_volumes().map(Letter::as_char).collect::<String>(), "EFGHIJKLMNOPQRSTUVWXY", "never Z: (Wine's whole Linux root)");
    assert!(!l('Z').is_for_volumes() && !l('A').is_for_volumes() && !l('D').is_for_volumes() && l('Y').is_for_volumes());
}

#[test]
fn ids_have_one_text_form_each() {
    assert_eq!(fat(0x1a2b_3c4d).value(), "1A2B-3C4D");
    let id = DriveId::PartUuid([0x0a, 0x1b, 0x2c, 0x3d, 0x4e, 0x5f, 0x60, 0x71, 0x82, 0x93, 0xa4, 0xb5, 0xc6, 0xd7, 0xe8, 0xf9]);
    assert_eq!(id.value(), "0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9");
    for i in [fat(0), fat(u32::MAX), id, DriveId::FsUuid(uuid(7))] {
        assert_eq!(DriveId::parse(i.kind(), &i.value()), Some(i), "{i}");
    }
    for (k, v) in [("fat", "1a2b-3c4d"), ("fat", "1A2B3C4D"), ("fat", "1A2B-3C4"), ("partuuid", "0A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9"), ("fsuuid", "0a1b2c3d4e5f60718293a4b5c6d7e8f9"), ("uuid", "1A2B-3C4D"), ("fsuuid", "0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8fz")] {
        assert_eq!(DriveId::parse(k, v), None, "{k} {v}");
    }
}

#[test]
fn letters_are_given_in_order_and_kept() {
    let mut s = Letters::default();
    assert_eq!(s.assign(&fat(1)), Ok((l('E'), true)));
    assert_eq!(s.assign(&fat(2)), Ok((l('F'), true)));
    assert_eq!(s.assign(&fat(1)), Ok((l('E'), false)), "the same id keeps its letter");
    let again = Letters::parse(&s.render()).unwrap();
    assert_eq!(again, s, "kept across save and load");
    assert_eq!(s.render(), "laufwerke 1\nE fat 0000-0001\nF fat 0000-0002\n");
}

#[test]
fn an_absent_sticks_letter_stays_reserved_and_forget_frees_it() {
    let mut s = Letters::default();
    s.assign(&fat(1)).unwrap();
    s.assign(&fat(2)).unwrap();
    // Stick 1 is away: a third stick never takes its letter.
    assert_eq!(s.assign(&fat(3)), Ok((l('G'), true)));
    assert_eq!(s.letter_of(&fat(1)), Some(l('E')));
    assert_eq!(s.forget(&fat(1)), Some(l('E')));
    assert_eq!(s.forget(&fat(1)), None);
    assert_eq!(s.assign(&fat(4)), Ok((l('E'), true)), "a forgotten letter is free again");
}

#[test]
fn a_serial_and_a_uuid_are_different_drives() {
    let mut s = Letters::default();
    let b = uuid(1);
    assert_eq!(s.assign(&DriveId::PartUuid(b)), Ok((l('E'), true)));
    assert_eq!(s.assign(&DriveId::FsUuid(b)), Ok((l('F'), true)), "same bytes, another kind");
}

#[test]
fn twenty_one_volumes_then_no_free_letter() {
    let mut s = Letters::default();
    for i in 0..21 {
        s.assign(&fat(i)).unwrap();
    }
    assert_eq!(s.letter_of(&fat(20)), Some(l('Y')), "the 21st volume gets Y:, the last one");
    assert_eq!(s.assign(&fat(99)), Err(NoFreeLetter));
    assert_eq!(s.assign(&fat(0)), Ok((l('E'), false)), "a known id still has its letter");
}

#[test]
fn a_damaged_text_names_its_line() {
    let e = |text: &str| Letters::parse(text).unwrap_err();
    let ok = "laufwerke 1\nE fat 0000-0001\n";
    assert!(Letters::parse(ok).is_ok());
    assert_eq!(e(""), LineError { line: 1, why: LineWhy::Header });
    assert_eq!(e("laufwerke 2\n"), LineError { line: 1, why: LineWhy::Header });
    assert_eq!(e(&format!("{ok}\n")), LineError { line: 3, why: LineWhy::Fields }, "an empty line");
    assert_eq!(e(&format!("{ok}F fat\n")), LineError { line: 3, why: LineWhy::Fields });
    assert_eq!(e(&format!("{ok}F  fat 0000-0002\n")), LineError { line: 3, why: LineWhy::Fields });
    assert_eq!(e(&format!("{ok}f fat 0000-0002\n")), LineError { line: 3, why: LineWhy::Letter });
    assert_eq!(e(&format!("{ok}FF fat 0000-0002\n")), LineError { line: 3, why: LineWhy::Letter });
    assert_eq!(e(&format!("{ok}C fat 0000-0002\n")), LineError { line: 3, why: LineWhy::NotForVolumes(Letter::C) });
    assert_eq!(e(&format!("{ok}D fat 0000-0002\n")), LineError { line: 3, why: LineWhy::NotForVolumes(Letter::D) });
    assert_eq!(e(&format!("{ok}A fat 0000-0002\n")), LineError { line: 3, why: LineWhy::NotForVolumes(l('A')) });
    assert_eq!(e(&format!("{ok}B fat 0000-0002\n")), LineError { line: 3, why: LineWhy::NotForVolumes(l('B')) });
    assert_eq!(e(&format!("{ok}Z fat 0000-0002\n")), LineError { line: 3, why: LineWhy::NotForVolumes(l('Z')) }, "Z: is never a drive");
    assert_eq!(e(&format!("{ok}F fat 0000-000x\n")), LineError { line: 3, why: LineWhy::Id });
    assert_eq!(e(&format!("{ok}E fat 0000-0002\n")), LineError { line: 3, why: LineWhy::SameLetter(l('E')) });
    assert_eq!(e(&format!("{ok}F fat 0000-0001\n")), LineError { line: 3, why: LineWhy::SameId(fat(1)) });
}
