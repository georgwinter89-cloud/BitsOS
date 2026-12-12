use super::*;

fn tv() -> Device {
    Device {
        name: "Fernseher Wohnzimmer".into(),
        mac: "AA:BB:CC:DD:EE:FF".into(),
        ip: Some("192.168.100.20".into()),
        online: true,
    }
}

pub(crate) fn state(blocked: Option<bool>, until: Option<i64>, error: Option<&str>) -> State {
    State { set_up: true, tv: Some(tv()), blocked, until, error: error.map(String::from) }
}

fn hm(t: i64) -> String {
    format!("{:02}:{:02}", (t / 3600) % 24, (t / 60) % 60)
}

/// Each state of fritzd gives its own label and look: blocked with the icon crossed out, timed with its end,
/// until further notice, grey with the error and the last confirmed state in the tooltip, grey while nothing is
/// known; set up with no TV named by the box yet (fritzd's error state before its first contact) is grey too; not
/// set up there is no item at all.
#[test]
fn each_state_gives_its_label() {
    let at_2030 = 20 * 3600 + 30 * 60;
    let s = |b, u, e| shown(&state(b, u, e), &hm).expect("an item");
    assert_eq!(s(Some(true), None, None), Shown { label: "TV gesperrt".into(), crossed: true, grey: false, tip: None });
    assert_eq!(
        s(Some(false), Some(at_2030), None),
        Shown { label: "TV frei bis 20:30".into(), crossed: false, grey: false, tip: None }
    );
    assert_eq!(s(Some(false), None, None), Shown { label: "TV frei".into(), crossed: false, grey: false, tip: None });
    let grey = s(Some(true), None, Some("Die Fritzbox antwortet nicht."));
    assert_eq!((grey.label.as_str(), grey.crossed, grey.grey), (GREY, true, true));
    assert_eq!(grey.tip.as_deref(), Some("Die Fritzbox antwortet nicht. Zuletzt bestätigter Stand: gesperrt."));
    let grey_free = s(Some(false), Some(at_2030), Some("Sperren ging nicht."));
    assert_eq!(
        (grey_free.crossed, grey_free.tip.as_deref()),
        (false, Some("Sperren ging nicht. Zuletzt bestätigter Stand: frei bis 20:30."))
    );
    assert_eq!(s(None, None, None), Shown { label: ASKING.into(), crossed: false, grey: true, tip: None });
    assert_eq!(shown(&State { set_up: false, ..state(Some(true), None, None) }, &hm), None, "not set up: no item");
    let unnamed = |e: Option<&str>| shown(&State { tv: None, ..state(None, None, e) }, &hm);
    assert_eq!(
        unnamed(Some("Anmeldung abgelehnt.")),
        Some(Shown {
            label: GREY.into(),
            crossed: false,
            grey: true,
            tip: Some("Anmeldung abgelehnt. Zuletzt bestätigter Stand: noch keiner.".into())
        }),
        "set up, the box not reached yet: the grey item"
    );
    assert_eq!(unnamed(None), Some(Shown { label: ASKING.into(), crossed: false, grey: true, tip: None }));
}

/// A click acts on the state the box confirmed last: blocked opens the list, free (timed or not) blocks, nothing
/// known does nothing; the grey state keeps the last confirmed one.
#[test]
fn a_click_follows_the_confirmed_state() {
    assert_eq!(click(&state(Some(true), None, None)), Click::List);
    assert_eq!(click(&state(Some(false), Some(5), None)), Click::Block);
    assert_eq!(click(&state(Some(false), None, None)), Click::Block);
    assert_eq!(click(&state(Some(true), None, Some("weg"))), Click::List);
    assert_eq!(click(&state(None, None, None)), Click::Nothing);
}

/// State lines are read as section 4.1 writes them (with or without `ok`, null where it allows null); a line
/// with a field missing or of another type, and fritzd's refusal, are not taken as a state.
#[test]
fn state_lines_are_read_as_the_protocol_writes_them() {
    let line = r#"{"state":{"set_up":true,"tv":{"name":"Fernseher Wohnzimmer","mac":"AA:BB:CC:DD:EE:FF","ip":"192.168.100.20","online":true},"blocked":false,"until":1800000000,"error":null}}"#;
    assert_eq!(parse_state(line), Ok(state(Some(false), Some(1_800_000_000), None)));
    let with_ok = r#"{"ok":true,"state":{"set_up":false,"tv":null,"blocked":null,"until":null,"error":null}}"#;
    assert_eq!(parse_state(with_ok), Ok(State { set_up: false, tv: None, blocked: None, until: None, error: None }));
    let off = r#"{"state":{"set_up":true,"tv":{"name":"TV","mac":"x","ip":null,"online":false},"blocked":true,"until":null,"error":"Fritzbox nicht erreichbar"}}"#;
    let s = parse_state(off).expect("a state");
    assert_eq!(
        (s.tv.unwrap().ip, s.blocked, s.error.as_deref()),
        (None, Some(true), Some("Fritzbox nicht erreichbar"))
    );
    for bad in [
        "",
        "{",
        r#"{"ok":true}"#,
        r#"{"state":{"tv":null,"blocked":null,"until":null,"error":null}}"#,
        r#"{"state":{"set_up":true,"tv":null,"until":null,"error":null}}"#,
        r#"{"state":{"set_up":true,"tv":null,"blocked":"ja","until":null,"error":null}}"#,
        r#"{"state":{"set_up":true,"tv":{"name":"TV","mac":"x","ip":null},"blocked":true,"until":null,"error":null}}"#,
    ] {
        assert!(parse_state(bad).is_err(), "{bad}");
    }
    assert!(parse_state(r#"{"ok":false,"error":"Nur für Georg"}"#).unwrap_err().contains("Nur für Georg"));
}

/// The list's four lines and what each sends: 30 minutes, one and two hours from now, and null for "bis auf
/// Weiteres"; the request lines are one JSON object each, ended by a newline.
#[test]
fn the_list_offers_four_times_and_sends_their_ends() {
    let labels: Vec<String> = FREE.iter().map(|d| free_label(*d)).collect();
    assert_eq!(labels, ["30 Minuten", "1 Stunde", "2 Stunden", "bis auf Weiteres"]);
    let now = 1_800_000_000;
    let ends: Vec<Option<i64>> = FREE.iter().map(|d| free_until(*d, now)).collect();
    assert_eq!(ends, [Some(now + 1800), Some(now + 3600), Some(now + 7200), None]);
    assert_eq!(free(Some(now + 1800)), "{\"op\":\"free\",\"until\":1800001800}\n");
    assert_eq!(free(None), "{\"op\":\"free\",\"until\":null}\n");
    assert_eq!(request("block"), "{\"op\":\"block\"}\n");
    assert_eq!(request("watch"), "{\"op\":\"watch\"}\n");
}

/// `devices` and `probe` answers as 4.1 writes them; a refusal brings fritzd's own words; the certificate's hash
/// is shown in groups of eight.
#[test]
fn devices_and_probe_answers_are_read() {
    let d = Json::parse(r#"{"ok":true,"devices":[{"name":"TV","mac":"AA","ip":"192.168.100.20","online":true},{"name":"Handy","mac":"BB","ip":null,"online":false}]}"#).unwrap();
    let list = devices(&answer(&d).unwrap()).unwrap();
    assert_eq!((list.len(), list[1].ip.clone(), list[1].online), (2, None, false));
    let p = Json::parse(r#"{"ok":true,"model":"FRITZ!Box 7590","os":"8.20","may_change":true,"cert_sha256":"00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"}"#).unwrap();
    let pr = probe(&answer(&p).unwrap()).unwrap();
    assert_eq!((pr.model.as_str(), pr.os.as_str(), pr.may_change), ("FRITZ!Box 7590", "8.20", true));
    assert_eq!(cert_words(&pr.cert), "00112233 44556677 8899aabb ccddeeff 00112233 44556677 8899aabb ccddeeff");
    let no = Json::parse(r#"{"ok":false,"error":"Das Zertifikat der Fritzbox hat sich geändert"}"#).unwrap();
    assert_eq!(answer(&no), Err("Das Zertifikat der Fritzbox hat sich geändert".into()));
    assert!(answer(&Json::parse("{}").unwrap()).is_err(), "an answer without ok is none");
    assert!(probe(&Json::parse(r#"{"ok":true,"model":"x","os":"y"}"#).unwrap()).is_err());
}
