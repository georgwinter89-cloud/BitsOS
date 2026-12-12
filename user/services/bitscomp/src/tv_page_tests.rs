use super::*;
use crate::tv::tests::state;
use crate::werhatwas::rows_text;

fn dev(name: &str, mac: &str, online: bool) -> Device {
    Device { name: name.into(), mac: mac.into(), ip: online.then(|| "192.168.100.30".to_string()), online }
}

fn keys<'a>(tv: &'a str, password: bool, s: Option<&'a State>) -> Keys<'a> {
    Keys { user: "bitsos", password, tv, state: s }
}

fn probe(may_change: bool) -> Probe {
    Probe { model: "FRITZ!Box 7590".into(), os: "8.20".into(), may_change, cert: "ab".repeat(32) }
}

/// The page holds the user, the password only as "gespeichert"/"fehlt" (never a value), the box's line from
/// `probe` with its plain German failure, the certificate's hash, and the TV choices: "Keiner" first, devices in
/// the network before the others, each with its address and whether it is online.
#[test]
fn the_page_shows_what_fritzd_answered_and_never_the_password() {
    let d = Data {
        devices: Some(Ok(vec![dev("Zz Handy", "BB", false), dev("Fernseher", "AA", true)])),
        probe: Some(Ok(probe(true))),
        trust: None,
    };
    let b = build(&d, &keys("AA", true, None));
    let text = rows_text(&b);
    assert!(text.contains("Benutzer der Fritzbox | bitsos |"), "{text}");
    assert!(text.contains("Passwort | gespeichert |"), "{text}");
    assert!(text.contains("Verbindung | Verbunden mit FRITZ!Box 7590, FRITZ!OS 8.20 |"), "{text}");
    assert!(text.contains(&format!("SHA-256: {}", crate::tv::cert_words(&"ab".repeat(32)))), "{text}");
    assert!(text.contains("Fernseher | AA |"), "{text}");
    let r = b.row_of(TV_KEY).unwrap();
    let Kind::Pills { opts, notes, multi: false, .. } = &b.model.rows[r].kind else { panic!("pills") };
    let names: Vec<&str> = opts.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(names, ["Keiner", "Fernseher", "Zz Handy"]);
    assert_eq!(notes[1], "192.168.100.30 · im Netz");
    assert_eq!(notes[2], "keine Adresse · nicht im Netz");
    assert!(matches!(b.model.rows[b.row_of(PASSWORD_KEY).unwrap()].kind, Kind::Secret { .. }));
    assert!(rows_text(&build(&d, &keys("AA", false, None))).contains("Passwort | fehlt |"));
}

/// A failed probe or device list is said in fritzd's words; a user without the right to change settings is
/// named; a TV the box does not list now stays choosable under the name fritzd last gave it.
#[test]
fn failures_are_said_and_the_chosen_tv_stays() {
    let d = Data {
        devices: Some(Err("Fritzbox nicht erreichbar".into())),
        probe: Some(Err("Anmeldung abgelehnt".into())),
        trust: Some(Err("weg".into())),
    };
    let text = rows_text(&build(&d, &keys("", false, None)));
    assert!(text.contains("Verbindung | Anmeldung abgelehnt |"), "{text}");
    assert!(text.contains("Fernseher | Fritzbox nicht erreichbar |"), "{text}");
    assert!(text.contains("Neu vertrauen ging nicht: weg"), "{text}");
    let d = Data { devices: Some(Ok(vec![])), probe: Some(Ok(probe(false))), trust: None };
    let s = state(Some(true), None, None);
    let b = build(&d, &keys("AA:BB:CC:DD:EE:FF", true, Some(&s)));
    assert!(rows_text(&b).contains("darf die Kindersicherung nicht ändern"), "{}", rows_text(&b));
    let Kind::Pills { opts, .. } = &b.model.rows[b.row_of(TV_KEY).unwrap()].kind else { panic!("pills") };
    assert_eq!(opts.last(), Some(&("AA:BB:CC:DD:EE:FF".to_string(), "Fernseher Wohnzimmer".to_string())));
    let asking = rows_text(&build(&Data::default(), &keys("", false, None)));
    assert!(
        asking.contains("Verbindung | Wird abgefragt …") && asking.contains("Fernseher | Wird abgefragt …"),
        "{asking}"
    );
}
