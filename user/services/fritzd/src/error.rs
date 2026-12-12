//! What can go wrong with the box, and how the bar and the settings page say it (plain German,
//! plan/spec/tv-block.md 2: the grey state's text).

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoxError {
    /// fritzd is not set up.
    NotHome(String),
    /// 192.168.178.1 does not answer like a FRITZ!Box (no TR-064 description, a service missing).
    NotFritz(String),
    /// Connect, timeout, a cut answer.
    Unreachable(String),
    /// The box showed another certificate than the pinned one (its hash).
    CertChanged([u8; 32]),
    Tls(String),
    /// The digest login was refused for a fresh challenge.
    Login,
    /// The user may not do this (UPnP 606, HTTP 403).
    NotAllowed,
    /// Another UPnP error (code, description).
    Fault(u32, String),
    Protocol(String),
    /// The box knows no device with the TV's MAC (UPnP 714).
    UnknownTv,
    /// The box knows the TV but has no IPv4 address for it.
    NoAddress,
    /// The box answered the change but reads back the other value.
    NotTaken,
}

impl BoxError {
    /// The text for Georg.
    pub fn text(&self) -> String {
        match self {
            BoxError::NotHome(why) => format!("Fritzbox nicht gefunden: {why}"),
            BoxError::NotFritz(why) => format!(
                "Unter 192.168.178.1 antwortet keine Fritzbox ({why}). Ist „Zugriff für Anwendungen zulassen“ eingeschaltet?"
            ),
            BoxError::Unreachable(why) => format!("Fritzbox nicht erreichbar ({why})"),
            BoxError::CertChanged(_) => "Das Zertifikat der Fritzbox hat sich geändert".into(),
            BoxError::Tls(why) => format!("Die verschlüsselte Verbindung zur Fritzbox ging nicht ({why})"),
            BoxError::Login => "Die Fritzbox hat die Anmeldung abgelehnt: Benutzer oder Kennwort stimmen nicht".into(),
            BoxError::NotAllowed => {
                "Der Fritzbox-Benutzer darf das nicht: er braucht das Recht „FRITZ!Box Einstellungen“".into()
            }
            BoxError::Fault(code, what) => format!("Die Fritzbox meldet Fehler {code} ({what})"),
            BoxError::Protocol(why) => format!("Die Fritzbox antwortet unerwartet ({why})"),
            BoxError::UnknownTv => "Die Fritzbox kennt den Fernseher nicht (mehr)".into(),
            BoxError::NoAddress => "Die Fritzbox kennt gerade keine Adresse des Fernsehers".into(),
            BoxError::NotTaken => "Die Fritzbox hat die Änderung nicht übernommen".into(),
        }
    }
}

/// A hash as lowercase hex (the settings page shows it, fritz.state keeps it).
pub fn hex(h: &[u8; 32]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// The hash `hex` wrote.
pub fn unhex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}
