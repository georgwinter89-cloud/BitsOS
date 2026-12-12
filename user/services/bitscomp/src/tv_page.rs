//! Wave 70 (TB): the page "Fernseher-Sperre" (Einstellungen › Heimnetz, `einstellungen/fernseher-sperre`;
//! plan/spec/tv-block.md 2): the FRITZ!Box user and its password (a secret: the row knows only "gespeichert" or
//! "fehlt"), the line that says whom fritzd reached (`probe`: the box and its FRITZ!OS, or the error in plain
//! German), the pinned certificate with "Neu vertrauen", and the TV chosen from the box's devices (`devices`),
//! written to `fritz.tv` as its MAC. Pure: built from fritzd's answers and what settingsd says.

use crate::ki::{Built, plain};
use crate::page::{Kind, Row};
use crate::page_draw::Tone;
use crate::tv::{Device, Probe, State};

pub const ADDRESS: &str = "einstellungen/fernseher-sperre";
/// The same page under the card it belongs to.
pub const ADDRESS_LONG: &str = "einstellungen/heimnetz/fernseher-sperre";
pub const TITLE: &str = "Fernseher-Sperre";
pub const HINT: &str =
    "Sperrt und öffnet das Internet des Fernsehers über die Kindersicherung der Fritzbox. Das WLAN bleibt.";
pub const USER_KEY: &str = "fritz.user";
pub const PASSWORD_KEY: &str = "fritz.password";
pub const TV_KEY: &str = "fritz.tv";
/// Rows of the page that are no keys of settingsd.
pub const STATUS_KEY: &str = "fritz.verbindung";
pub const CERT_KEY: &str = "fritz.zertifikat";
pub const ASK_KEY: &str = "fritz.neu";
/// The Heimnetz card's way to this page (a key settingsd never has).
pub const LINK_KEY: &str = "fritz.sperre";
pub const STORED: &str = crate::update_page::STORED;
pub const MISSING: &str = crate::update_page::MISSING;
const ASKING: &str = "Wird abgefragt …";

pub fn link_row() -> Row {
    Row {
        key: LINK_KEY.into(),
        kind: Kind::Link("fernseher-sperre".into()),
        default: String::new(),
        label: "Fernseher-Sperre: das Internet des Fernsehers oben in der Leiste sperren und freigeben".into(),
        short: TITLE.into(),
        note: String::new(),
        confirm: false,
        stack: false,
    }
}

/// fritzd's answers for the page (None: asked, no answer yet).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Data {
    pub devices: Option<Result<Vec<Device>, String>>,
    pub probe: Option<Result<Probe, String>>,
    /// The last "Neu vertrauen": Ok, or why not.
    pub trust: Option<Result<(), String>>,
}

/// What settingsd says for the page's keys, and fritzd's state (its chosen TV).
pub struct Keys<'a> {
    pub user: &'a str,
    pub password: bool,
    pub tv: &'a str,
    pub state: Option<&'a State>,
}

fn bad(s: &str) -> (String, Tone) {
    (s.to_string(), Tone::Bad)
}

pub fn build(d: &Data, k: &Keys) -> Built {
    let mut b = Built::default();
    b.row(
        USER_KEY,
        Kind::Field { colour: false, max: 64 },
        "Benutzer der Fritzbox",
        "Benutzer",
        k.user,
        plain("Der Benutzer, den du in der Fritzbox unter System › FRITZ!Box-Benutzer für BitsOS angelegt hast."),
    );
    let (pw, pw_line) = if k.password {
        (STORED, "Zum Ändern ins Feld klicken, neu tippen und Enter. Es wird nie angezeigt.")
    } else {
        (MISSING, "Ins Feld klicken, tippen und Enter. Es wird nie angezeigt.")
    };
    b.row(PASSWORD_KEY, Kind::Secret { clear: false }, "Passwort", "Passwort", pw, plain(pw_line));
    let (status, line) = match &d.probe {
        None => (ASKING.to_string(), plain("")),
        Some(Err(e)) => {
            (e.clone(), bad("Benutzer, Passwort und in der Fritzbox „Zugriff für Anwendungen zulassen“ prüfen."))
        }
        Some(Ok(p)) if !p.may_change => (
            connected(p),
            bad(
                "Dieser Benutzer darf die Kindersicherung nicht ändern: in der Fritzbox das Recht „FRITZ!Box Einstellungen“ geben.",
            ),
        ),
        Some(Ok(p)) => (
            connected(p),
            (String::from("Die Fritzbox antwortet, der Benutzer darf die Kindersicherung ändern."), Tone::Good),
        ),
    };
    b.row(STATUS_KEY, Kind::Fixed(String::new()), "Verbindung", "Verbindung", &status, line);
    let cert = match (&d.trust, &d.probe) {
        (Some(Err(e)), _) => bad(&format!("Neu vertrauen ging nicht: {e}")),
        (_, Some(Ok(p))) => plain(&format!("SHA-256: {}", crate::tv::cert_words(&p.cert))),
        _ => plain("Noch keins gemerkt: BitsOS merkt sich das Zertifikat beim ersten Kontakt."),
    };
    b.row(
        CERT_KEY,
        Kind::Buttons(vec![("trust".into(), "Neu vertrauen".into())]),
        "Zertifikat der Fritzbox",
        "Zertifikat",
        "",
        cert,
    );
    b.section("FRITZ!BOX", 0);
    let from = b.model.rows.len();
    tv_row(&mut b, d, k);
    b.row(
        ASK_KEY,
        Kind::Buttons(vec![("ask".into(), "Neu abfragen".into())]),
        "Geräteliste und Verbindung",
        "Neu abfragen",
        "",
        plain("Fragt die Fritzbox noch einmal nach ihren Geräten und nach der Verbindung."),
    );
    b.section("FERNSEHER", from);
    b
}

fn connected(p: &Probe) -> String {
    format!("Verbunden mit {}, FRITZ!OS {}", p.model, p.os)
}

/// The TV row: one choice per device (online ones first), "Keiner" first, the chosen one also when the box does
/// not list it now.
fn tv_row(b: &mut Built, d: &Data, k: &Keys) {
    let list = match &d.devices {
        None => return b.row(TV_KEY, Kind::Fixed(String::new()), "Fernseher", "Fernseher", ASKING, plain("")),
        Some(Err(e)) => {
            return b.row(
                TV_KEY,
                Kind::Fixed(String::new()),
                "Fernseher",
                "Fernseher",
                e,
                bad("Ohne die Geräteliste der Fritzbox lässt sich kein Fernseher wählen."),
            );
        }
        Some(Ok(l)) => l,
    };
    let mut devs: Vec<&Device> = list.iter().collect();
    devs.sort_by(|a, b| b.online.cmp(&a.online).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    let mut opts = vec![(String::new(), "Keiner".to_string())];
    let mut notes = vec!["Kein Fernseher: oben in der Leiste steht nichts.".to_string()];
    for dv in devs {
        opts.push((dv.mac.clone(), dv.name.clone()));
        notes.push(format!(
            "{} · {}",
            dv.ip.as_deref().unwrap_or("keine Adresse"),
            if dv.online { "im Netz" } else { "nicht im Netz" }
        ));
    }
    if !k.tv.is_empty() && !opts.iter().any(|(m, _)| m == k.tv) {
        let name =
            k.state.and_then(|s| s.tv.as_ref()).filter(|t| t.mac == k.tv).map_or(k.tv.to_string(), |t| t.name.clone());
        opts.push((k.tv.to_string(), name));
        notes.push("Die Fritzbox kennt dieses Gerät gerade nicht.".into());
    }
    let w = crate::page::pill_w(opts.iter().map(|(_, n)| n.as_str()));
    let kind = Kind::Pills { opts, multi: false, w, notes };
    b.row(
        TV_KEY,
        kind,
        "Fernseher",
        "Fernseher",
        k.tv,
        plain("Der Fernseher, dessen Internet die Leiste oben sperrt und freigibt."),
    );
}

#[cfg(test)]
#[path = "tv_page_tests.rs"]
mod tests;
