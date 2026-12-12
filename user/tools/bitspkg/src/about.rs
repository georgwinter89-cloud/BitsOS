//! What an installed program is (CR-PK-7a-5, wave 53; `bitspkg info NAME`, bitspkgd's `info`): its versions
//! and when each came, its description, where it came from and who signed it, what it wants, its size and what
//! needs it. pacman's model is `pacman -Qi` (src/pacman/package.c:192 dump_pkg_full: Version, Description,
//! Install Date, Validated By, Required By); the signer is the keyring's user ID of the key whose fingerprint
//! the install recorded for the program's own package (`[[origin]] key`). What needs it: no other program (D8,
//! every program is its own closure), so the answers say so instead of a list.

use crate::fsx;
use crate::kind::{Kind, KindOf, Refusal};
use crate::manifest::{Manifest, Origin};
use crate::pgp::{self, Keyring};
use crate::space::{self, ProgramSpace, human};
use crate::store::Store;

pub struct About {
    pub prog: String,
    pub current: Option<String>,
    pub previous: Option<String>,
    pub versions: Vec<String>,
    /// The current version's manifest.
    pub manifest: Option<Manifest>,
    /// The program's own package (format 2 only).
    pub origin: Option<Origin>,
    /// The signing key's user ID; None with the reason in `notes`.
    pub signer: Option<String>,
    /// German lines, one per permission of the current version.
    pub permissions: Vec<String>,
    /// (version, Unix seconds the version folder was made: its birth time, statx's stx_btime, which no later
    /// change moves; a file system that keeps none gives a note instead, never the change time).
    pub dates: Vec<(String, i64)>,
    pub space: Option<ProgramSpace>,
    /// What could not be told, and why (German).
    pub notes: Vec<String>,
}

pub fn about(st: &Store, prog: &str) -> Result<About, Refusal> {
    crate::names::check_name(prog).kind(Kind::NotFound)?;
    let versions = st.versions(prog).kind(Kind::Unreadable)?;
    if versions.is_empty() {
        return Err(Refusal::new(Kind::NotFound, format!("{prog} ist nicht installiert")));
    }
    let current = st.current_read(prog).kind(Kind::Unreadable)?;
    let previous = st.previous_read(prog).kind(Kind::Unreadable)?;
    let manifest = current.as_deref().map(|v| st.manifest(prog, v)).transpose().kind(Kind::Unreadable)?;
    let mut a = About { prog: prog.to_string(), current, previous, versions, manifest, origin: None, signer: None, permissions: Vec::new(), dates: Vec::new(), space: None, notes: Vec::new() };
    if let Some(m) = &a.manifest {
        a.permissions = m.permissions.iter().map(|p| p.describe_de()).collect();
        a.origin = m.top_origin().cloned();
    }
    if let Some(o) = &a.origin {
        a.signer = signer(st, o, &mut a.notes);
    }
    for v in &a.versions {
        let dir = st.version_dir(prog, v);
        let when = fsx::s(&dir).and_then(|p| usys::statx::birth_time(p).map_err(|e| fsx::err(&dir, e)));
        match when {
            Ok(Some(t)) => a.dates.push((v.clone(), t)),
            Ok(None) => a.notes.push(format!("{v}: Zeitpunkt der Installation nicht bekannt (das Dateisystem nennt keinen Entstehungszeitpunkt)")),
            Err(e) => a.notes.push(format!("{v}: Zeitpunkt nicht lesbar ({e})")),
        }
    }
    match space::report(st, Some(prog)) {
        Ok((mut ps, _)) => a.space = ps.pop(),
        Err(e) => a.notes.push(format!("Größe nicht lesbar: {e}")),
    }
    Ok(a)
}

/// Who signed the program's package: the key recorded at the install, looked up in today's keyring.
fn signer(st: &Store, o: &Origin, notes: &mut Vec<String>) -> Option<String> {
    if o.key.is_empty() {
        notes.push(format!("{}: kein Signaturschlüssel verzeichnet", o.name));
        return None;
    }
    let kr = match pgp::default_dir(&st.root).and_then(|d| Keyring::load(&d)) {
        Ok(k) => k,
        Err(e) => {
            notes.push(format!("Unterzeichner nicht feststellbar: Schlüsselbund nicht lesbar ({e})"));
            return None;
        }
    };
    match kr.owner_of(&o.key) {
        Some(u) => Some(u.to_string()),
        None => {
            notes.push(format!("Schlüssel {} nicht mehr im Schlüsselbund", o.key));
            None
        }
    }
}

impl About {
    /// German, one fact per line (`bitspkg info`, Claude's `programs_info`).
    pub fn lines(&self) -> Vec<String> {
        let mut o = vec![format!(
            "{} {} (vorher {}); Fassungen: {}",
            self.prog,
            self.current.as_deref().unwrap_or("-"),
            self.previous.as_deref().unwrap_or("-"),
            self.versions.join(", ")
        )];
        if let Some(m) = &self.manifest {
            for d in [&m.de, &m.en].into_iter().filter(|d| !d.is_empty()) {
                o.push(format!("Beschreibung: {d}"));
            }
            if let Some(p) = &m.program {
                o.push(format!("Programm: {p}"));
            }
            if !m.with.is_empty() {
                o.push(format!("Zusätze: {}", m.with.join(", ")));
            }
        }
        if let Some(g) = &self.origin {
            let by = if g.packager.is_empty() { String::new() } else { format!(", gepackt von {}", g.packager) };
            o.push(format!("Herkunft: {}/{} {}{by}", g.repo, g.name, g.version));
            if let Some(s) = &self.signer {
                o.push(format!("Unterzeichnet von: {s} (Schlüssel {})", g.key));
            }
        }
        if let Some(s) = &self.space {
            let data = s.data.as_ref().map_or("kein Datenordner".to_string(), |d| format!("Daten {} (davon Zwischenspeicher {})", human(d.size.bytes), human(d.cache.bytes)));
            o.push(format!("Größe: Paket {} (eigen {}, mit anderen geteilt {}); {data}", human(s.package.bytes), human(s.own.bytes), human(s.shared.bytes)));
        }
        for (v, t) in &self.dates {
            o.push(format!("Installiert: {v} am {}", crate::repo::search::date(*t)));
        }
        for p in &self.permissions {
            o.push(format!("Recht: {p}"));
        }
        o.push(NEEDED_BY.to_string());
        o.extend(self.notes.iter().map(|n| format!("Hinweis: {n}")));
        o
    }
}

/// The answer to "what needs it" (D8).
pub const NEEDED_BY: &str = "Gebraucht von: keinem anderen Programm (jedes Programm hat seine eigenen Teile)";
