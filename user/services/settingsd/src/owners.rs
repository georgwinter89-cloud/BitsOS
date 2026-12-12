//! Who the owner names are (A2) and whose secrets are whose (CL-S). An owner name is bound at its first
//! registration to the program that made it: the uid and the executable the kernel named for the registering
//! peer (`peer.rs`), kept in `owners.list` next to the values, so the next start of settingsd still knows it
//! before the owner comes back. A secret key points at its owner. An owner name in a request is only a claim;
//! it counts when the peer is that program.
//!
//! - registering or removing keys under an owner name: that program (the first registration binds the name; it
//!   stays bound until its program removes every key and value it has, as a package's removal leaves nothing,
//!   PK-2); a program in the assistant's process tree registers and removes nothing at all (`vouch::in_tree`);
//! - registering in a namespace of one's own (not `builtin::SHARED`): the owner name the namespace was bound to
//!   at its first registration there, kept with the name, so no other name takes over its stored values while
//!   its owner is away (a start, the fallback);
//! - registering a key in a namespace several owners share (`builtin::SHARED`): the owner name that key was bound
//!   to at its first registration, kept with the name like a namespace of one's own, so no other name adopts or
//!   retypes its stored value (a confirmed `claude.actions.<tool>`) while its owner is away;
//! - reading a secret: the key's owner, from that program;
//! - registering a key name on record as someone's secret, or a key in a namespace of its own that holds
//!   one: that owner (so nobody adopts the stored value or squats the namespace before the owner is back);
//! - writing a secret: that program, or a change Georg confirmed himself: `"confirmed": true` from the
//!   session's compositor or from root, nobody else's (`vouch.rs`);
//! - a namespace several owners share holds no secrets registered over the socket; the provider keys settingsd
//!   makes itself from the list `ai.providers` (CL-5s, `providers.rs`) are the program `assist`'s from
//!   settingsd's own directory without a registration: settingsd makes the record with the key (`hold`).
//!
//! Every refusal is an event naming the peer, never a value: `owner.refused`, or `peer.unknown` (error
//! `peer_unknown`) when the refusal turns on a program settingsd could not tell.

use crate::builtin;
use crate::events::{Level, q};
use crate::json::{self, Json};
use crate::key::{self, KeyDef, Safety};
use crate::peer::{Ident, Peer};
use crate::registry::{Error, Registry, err};
use crate::store::{Job, Place};
use std::collections::{BTreeMap, BTreeSet};

pub const FILE: &str = "owners.list";

/// An owner name's program (`peer::Ident`): a uid of 0 means it was registered by root, which stands for no user
/// in particular (see [`Ident::admits`]).
impl Ident {
    /// The same program, run by the same user. Root passes for any user (it reads the files anyway), and a
    /// record root made admits every user of the program until one of them registers (the console is root's,
    /// the desktop uid 1000's; the first registration from the desktop makes the record that user's).
    pub fn admits(&self, p: &Peer) -> bool {
        p.exe.as_deref() == Some(self.exe.as_str()) && p.uid.is_some_and(|u| u == 0 || self.uid == 0 || u == self.uid)
    }

    /// Two records of the same program that `admits` would not tell apart (one of them root's).
    fn agrees(&self, o: &Ident) -> bool {
        self.exe == o.exe && (self.uid == o.uid || self.uid == 0 || o.uid == 0)
    }
}

/// One table of owners, and the secrets pointing at theirs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Records {
    /// Owner name -> its program.
    pub progs: BTreeMap<String, Ident>,
    /// Namespace of one's own (outside `builtin::SHARED`) -> the owner name it was bound to at its first
    /// registration (A2): nobody else registers there, also while its owner has no key registered (a start,
    /// the fallback). Always an owner of `progs`; freed with the name.
    pub spaces: BTreeMap<String, String>,
    /// Key in a shared namespace (`builtin::SHARED`) -> the owner name it was bound to at its first registration
    /// there, as `spaces` for a namespace of one's own. Always an owner of `progs`; freed with its value or the name.
    pub keys: BTreeMap<String, String>,
    /// Secret key -> its owner's name (always one of `progs`).
    pub secrets: BTreeMap<String, String>,
}

impl Records {
    /// The program a secret key belongs to.
    pub fn of_secret(&self, key: &str) -> Option<&Ident> {
        self.secrets.get(key).and_then(|o| self.progs.get(o))
    }

    fn is_empty(&self) -> bool {
        self.progs.is_empty() && self.spaces.is_empty() && self.keys.is_empty() && self.secrets.is_empty()
    }

    /// Takes `other`'s records where this one has none (a start that finds the fallback of an earlier run).
    pub(crate) fn add_missing(&mut self, other: &Records) {
        for (o, b) in &other.progs {
            self.progs.entry(o.clone()).or_insert_with(|| b.clone());
        }
        for (ns, o) in &other.spaces {
            self.spaces.entry(ns.clone()).or_insert_with(|| o.clone());
        }
        for (k, o) in &other.keys {
            self.keys.entry(k.clone()).or_insert_with(|| o.clone());
        }
        for (k, o) in &other.secrets {
            self.secrets.entry(k.clone()).or_insert_with(|| o.clone());
        }
    }
}

/// An owner line `{"owner","uid","exe"}` with its namespaces `"spaces"` and its keys in shared namespaces `"keys"`
/// when it has any, or a secret's
/// `{"key","owner"}` (written with its owner's `uid` and `exe`: the form every settingsd before A2 wrote and
/// reads, so an older generation started again keeps the secrets' owners; an older one skips the field
/// `spaces` and `keys`). Lines that are neither, and secrets or namespaces whose owner has no program, are dropped (the
/// count is reported by the caller).
pub fn parse(text: &str) -> (Records, usize) {
    let mut out = Records::default();
    let mut bad = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(j) = json::parse(line) else {
            bad += 1;
            continue;
        };
        let owner = j.str("owner").filter(|o| key::valid_owner(o)).map(str::to_string);
        let uid = j.get("uid").and_then(Json::as_i64).and_then(|u| u32::try_from(u).ok());
        let prog = uid.zip(j.str("exe").filter(|e| e.starts_with('/'))).map(|(uid, exe)| Ident { uid, exe: exe.to_string() });
        match (owner, j.get("key").map(|k| k.as_str().filter(|k| key::valid_name(k))), prog) {
            (Some(o), None, Some(b)) => {
                if let Some(Json::Arr(spaces)) = j.get("spaces") {
                    for ns in spaces.iter().filter_map(Json::as_str) {
                        if key::valid_owner(ns) && !builtin::SHARED.contains(&ns) {
                            out.spaces.entry(ns.to_string()).or_insert_with(|| o.clone());
                        } else {
                            bad += 1;
                        }
                    }
                }
                if let Some(Json::Arr(keys)) = j.get("keys") {
                    for k in keys.iter().filter_map(Json::as_str) {
                        if key::valid_name(k) && builtin::SHARED.contains(&key::group(k)) {
                            out.keys.entry(k.to_string()).or_insert_with(|| o.clone());
                        } else {
                            bad += 1;
                        }
                    }
                }
                out.progs.insert(o, b);
            }
            // A secret line names its owner's program too; an owner line, before or after it, says the same.
            (Some(o), Some(Some(k)), b) => {
                if let Some(b) = b {
                    out.progs.entry(o.clone()).or_insert(b);
                }
                out.secrets.insert(k.to_string(), o);
            }
            _ => bad += 1,
        }
    }
    let before = out.secrets.len() + out.spaces.len() + out.keys.len();
    let progs = &out.progs;
    out.secrets.retain(|_, o| progs.contains_key(o));
    out.spaces.retain(|_, o| progs.contains_key(o));
    out.keys.retain(|_, o| progs.contains_key(o));
    let orphaned = before - out.secrets.len() - out.spaces.len() - out.keys.len();
    (out, bad + orphaned)
}

pub fn text(r: &Records) -> String {
    let line = |j: Json| format!("{}\n", j.to_text());
    let owners = r.progs.iter().map(|(o, b)| {
        let j = Json::obj().with("owner", o.as_str()).with("uid", u64::from(b.uid)).with("exe", b.exe.as_str());
        let of = |m: &BTreeMap<String, String>| -> Vec<Json> { m.iter().filter(|(_, x)| *x == o).map(|(n, _)| Json::from(n.as_str())).collect() };
        let (spaces, keys) = (of(&r.spaces), of(&r.keys));
        let j = if spaces.is_empty() { j } else { j.with("spaces", spaces) };
        if keys.is_empty() { j } else { j.with("keys", keys) }
    });
    let secrets = r.secrets.iter().filter_map(|(k, o)| {
        let b = r.progs.get(o)?;
        Some(Json::obj().with("key", k.as_str()).with("owner", o.as_str()).with("uid", u64::from(b.uid)).with("exe", b.exe.as_str()))
    });
    owners.chain(secrets).map(line).collect()
}

/// Why a program of the assistant's tree may not act under any owner name.
const FROM_TREE: &str = "Aus dem Assistenten heraus werden keine Einstellungen an- oder abgemeldet.";

impl Registry {
    /// The program an owner name is bound to.
    pub(crate) fn bound(&self, owner: &str) -> Option<&Ident> {
        self.records.progs.get(owner)
    }

    pub(crate) fn refuse(&self, what: &str, key: &str, owner: &str, peer: &Peer, msg: String) -> Error {
        self.ev.emit(
            Level::Warn,
            "owner.refused",
            &format!("what={what} key={} owner={} {}", q(key), q(owner), peer.show()),
        );
        err("not_owner", msg)
    }

    /// A refusal that turns on who the peer is. A program on the socket that settingsd could not tell (gone
    /// or replaced before it was looked at) is told so, with a code and an event of its own: its next try on
    /// a connection it keeps open may pass, and the log does not show an owner's hasty exit as an intruder.
    fn deny(&self, what: &str, key: &str, owner: &str, peer: &Peer, msg: String) -> Error {
        if !peer.untold() {
            return self.refuse(what, key, owner, peer, msg);
        }
        self.ev.emit(
            Level::Warn,
            "peer.unknown",
            &format!("what={what} key={} owner={} {}", q(key), q(owner), peer.show()),
        );
        let why = "settingsd could not tell which program asks (it must stay connected until the answer)";
        err("peer_unknown", format!("{msg}; {why}"))
    }

    /// Whether `peer` may act under the owner name `owner`: a name that is nobody's yet is free to bind (by a
    /// program settingsd can tell, `check_register`), a bound one is its program's.
    pub(crate) fn check_owner(&self, what: &str, owner: &str, peer: &Peer) -> Result<(), Error> {
        if crate::vouch::in_tree(peer) {
            return Err(self.refuse(what, "-", owner, peer, format!("{owner}: {FROM_TREE}")));
        }
        match self.bound(owner) {
            Some(b) if !b.admits(peer) => Err(self.deny(what, "-", owner, peer, format!("{owner} is the program {}", b.exe))),
            _ => Ok(()),
        }
    }

    /// Whether `peer`, saying it is `as_owner`, gets the clear value of the secret `d`.
    pub(crate) fn check_reveal(&self, d: &KeyDef, as_owner: &str, peer: &Peer) -> Result<(), Error> {
        if as_owner == d.owner && self.records.of_secret(&d.name).is_some_and(|b| b.admits(peer)) {
            return Ok(());
        }
        let msg = format!("{}: only its owner's program reads a secret", d.name);
        // Under another owner's name the answer is no, whoever asks.
        let no = if as_owner == d.owner { Self::deny } else { Self::refuse };
        Err(no(self, "get", &d.name, as_owner, peer, msg))
    }

    /// Whether `peer` may write the secret `key` (`set`, `reset`); other keys are not this module's business.
    /// The owner's program may. Anybody else's `confirmed` counts only when it can be Georg's own yes
    /// (`vouch.rs`): another program of his user must not be able to clear or replace a stored key.
    pub fn check_secret_write(&self, key: &str, peer: &Peer, confirmed: bool) -> Result<(), Error> {
        let Some(d) = self.defs.get(key).filter(|d| d.safety == Safety::Secret) else { return Ok(()) };
        if self.records.of_secret(key).is_some_and(|b| b.admits(peer)) {
            return Ok(());
        }
        let msg = format!(
            "{key}: Einen gespeicherten Schlüssel ändert oder löscht nur das Programm, dem er gehört, oder eine \
             Änderung, die du selbst bestätigst: {} (settings set --confirm, settings reset --confirm).",
            crate::vouch::WHERE
        );
        if !confirmed {
            return Err(self.deny("set", key, &d.owner, peer, msg));
        }
        self.vouches(Some(peer)).map_err(|why| self.not_confirmer("set", key, Some(peer), &why, format!("{msg} {}", crate::vouch::NOT_YOURS)))
    }

    /// The checks of a registration that concern its owner, who may make which keys, and secrets; nothing is
    /// changed here.
    pub(crate) fn check_register(&self, owner: &str, defs: &[KeyDef], peer: &Peer) -> Result<(), Error> {
        self.check_owner("register", owner, peer)?;
        for d in defs {
            if let Err(why) = crate::rules::may_own(&d.name, peer) {
                return Err(self.refuse("register", &d.name, owner, peer, format!("{}: {why}", d.name)));
            }
            let ns = key::group(&d.name);
            if let Some(o) = self.records.spaces.get(ns).filter(|o| *o != owner) {
                let msg = format!("{}: namespace {ns} belongs to {o}", d.name);
                return Err(self.refuse("register", &d.name, owner, peer, msg));
            }
            if let Some(o) = self.records.keys.get(&d.name).filter(|o| *o != owner) {
                let msg = format!("{}: a key of {o}", d.name);
                return Err(self.refuse("register", &d.name, owner, peer, msg));
            }
            if let Some(o) = self.records.secrets.get(&d.name)
                && o != owner
            {
                let msg = format!("{}: a secret of {o}", d.name);
                return Err(self.refuse("register", &d.name, owner, peer, msg));
            }
            // A namespace of one's own stays with the owner of the secrets in it, also before it is back.
            if !builtin::SHARED.contains(&ns)
                && let Some(o) = self.records.secrets.iter().find(|(k, o)| key::group(k) == ns && *o != owner).map(|(_, o)| o)
            {
                let msg = format!("{}: namespace {ns} holds a secret of {o}", d.name);
                return Err(self.refuse("register", &d.name, owner, peer, msg));
            }
            if d.safety == Safety::Secret && builtin::SHARED.contains(&ns) {
                let msg = format!("{}: the shared namespace {ns} holds no secrets here", d.name);
                return Err(self.refuse("register", &d.name, owner, peer, msg));
            }
        }
        // Last: where the answer is no whoever asks, it is the plain one.
        if self.bound(owner).is_none() && peer.ident().is_none() {
            let msg = format!("{owner}: an owner name needs a program settingsd can tell (a program on a socket)");
            return Err(self.deny("register", "-", owner, peer, msg));
        }
        Ok(())
    }

    /// Binds `owner`, its namespaces of its own and its keys in shared ones, and records the secrets of a registration that passed
    /// [`Registry::check_register`]. A key the owner now registers as an ordinary one loses its record (its own
    /// choice: the value is then shown to all).
    pub(crate) fn record(&mut self, owner: &str, defs: &[KeyDef], peer: &Peer) {
        let before = self.records.clone();
        // check_owner lets only a program it can tell bind a name, and only that program act under a bound one.
        let Some(id) = peer.ident() else { return };
        match self.records.progs.get_mut(owner) {
            // A record root made becomes the first user's who registers; a user's record stays that user's.
            Some(b) if b.uid == 0 => b.uid = id.uid,
            Some(_) => {}
            None => {
                self.records.progs.insert(owner.to_string(), id);
                self.ev.emit(Level::Info, "owner.bound", &format!("owner={} {}", q(owner), peer.show()));
            }
        }
        for d in defs {
            let ns = key::group(&d.name);
            if builtin::SHARED.contains(&ns) {
                self.records.keys.entry(d.name.clone()).or_insert_with(|| owner.to_string());
            } else {
                self.records.spaces.entry(ns.to_string()).or_insert_with(|| owner.to_string());
            }
            if d.safety == Safety::Secret {
                self.records.secrets.insert(d.name.clone(), owner.to_string());
            } else {
                self.records.secrets.remove(&d.name);
            }
        }
        self.store_owners(&before);
    }

    /// Binds the secret `key`, which settingsd defines itself (`providers.rs`), to the system program `holder`:
    /// the program of that name in settingsd's own directory, wherever an older record pointed. The record
    /// is for every user of the program, as one root made, until the program registers as a user (`record`);
    /// a user it already belongs to keeps it. Kept in memory here; the caller decides when to store.
    pub(crate) fn hold(&mut self, key: &str, holder: &str) {
        let Some(exe) = self.sysdir.as_deref().map(|d| d.join(holder)).and_then(|p| p.to_str().map(str::to_string)) else {
            self.ev.emit(Level::Warn, "holder.unknown", &format!("key={key} holder={holder}"));
            return;
        };
        let uid = self.bound(holder).map_or(0, |b| b.uid);
        self.records.progs.insert(holder.to_string(), Ident { uid, exe });
        self.records.secrets.insert(key.to_string(), holder.to_string());
    }

    /// Drops the records of secrets and shared keys whose values were forgotten, and `owner`'s name with its
    /// namespaces when nothing of it is left (no key registered, no secret or shared key on record): a removal
    /// without leftovers (PK-2) frees the name again.
    pub(crate) fn forget_records(&mut self, owner: &str, keys: &BTreeSet<String>) {
        let before = self.records.clone();
        self.records.secrets.retain(|k, _| !keys.contains(k));
        self.records.keys.retain(|k, _| !keys.contains(k));
        let left = self.defs.values().any(|d| d.owner == owner)
            || self.records.secrets.values().any(|o| o == owner)
            || self.records.keys.values().any(|o| o == owner);
        if !left && self.records.progs.remove(owner).is_some() {
            self.records.spaces.retain(|_, o| o != owner);
            self.ev.emit(Level::Info, "owner.released", &format!("owner={}", q(owner)));
        }
        self.store_owners(&before);
    }

    /// Drops the records the stick still had for keys the fallback's changes left with neither a definition
    /// nor a value: a provider removed while the stick was away (`providers.rs`). Before the pending keys
    /// are written back.
    pub(crate) fn drop_forgotten_records(&mut self) {
        let kept = |k: &String| self.defs.contains_key(k) || self.values.contains_key(k) || self.orphans.contains_key(k);
        let gone: BTreeSet<String> =
            self.pending.iter().filter(|k| self.records.secrets.contains_key(*k) && !kept(k)).cloned().collect();
        self.records.secrets.retain(|k, _| !gone.contains(k));
    }

    pub(crate) fn owners_job(&self, place: &Place) -> Job {
        let path = self.paths.dir(place).join(FILE);
        if self.records.is_empty() { Job::Remove(path) } else { Job::Write(path, text(&self.records).into_bytes()) }
    }

    pub(crate) fn store_owners(&mut self, before: &Records) {
        if *before == self.records {
            return;
        }
        if let Err(e) = self.writer.run(vec![self.owners_job(&self.place)]) {
            self.ev.emit(Level::Warn, "store.failed", &format!("what=owners error={}", q(&e)));
        }
    }

    /// Takes in the records of a place just read (the stick coming back, the fallback at a start). `theirs`
    /// win over a different record held here: an owner name bound meanwhile to another program loses the keys
    /// it registered and the namespaces it bound, a namespace bound meanwhile to another owner loses the keys
    /// registered there, and a key registered meanwhile without its secret's or its shared key's record loses its
    /// definition; the
    /// stored values stay with the settings nobody registered until their owner comes.
    pub(crate) fn merge_records(&mut self, theirs: &Records) {
        let mut dropped = BTreeSet::new();
        for (o, b) in &theirs.progs {
            match self.records.progs.get_mut(o) {
                Some(m) if m.agrees(b) => {
                    if m.uid == 0 {
                        m.uid = b.uid;
                    }
                    continue;
                }
                Some(m) => {
                    let meanwhile = m.exe.clone();
                    let keys: Vec<String> = self.defs.values().filter(|d| d.owner == *o).map(|d| d.name.clone()).collect();
                    self.ev.emit(
                        Level::Warn,
                        "owner.reclaimed",
                        &format!("owner={} exe={} bound_meanwhile={} keys={}", q(o), q(&b.exe), q(&meanwhile), keys.len()),
                    );
                    for k in keys {
                        self.unregister_meanwhile(&k);
                        dropped.insert((o.clone(), k));
                    }
                    self.records.spaces.retain(|ns, x| x != o || theirs.spaces.get(ns) == Some(o));
                    self.records.keys.retain(|k, x| x != o || theirs.keys.get(k) == Some(o));
                }
                None => {}
            }
            self.records.progs.insert(o.clone(), b.clone());
        }
        for (k, o) in &theirs.secrets {
            if self.records.secrets.get(k) == Some(o) {
                continue;
            }
            self.records.secrets.insert(k.clone(), o.clone());
            if let Some(d) = self.defs.get(k).map(|d| d.owner.clone()) {
                self.unregister_meanwhile(k);
                self.ev.emit(Level::Warn, "owner.reclaimed", &format!("key={k} owner={} registered_as={}", q(o), q(&d)));
                dropped.insert((d, k.clone()));
            }
        }
        for (k, o) in &theirs.keys {
            if self.records.keys.get(k) == Some(o) {
                continue;
            }
            self.records.keys.insert(k.clone(), o.clone());
            if let Some(d) = self.defs.get(k).map(|d| d.owner.clone()).filter(|d| d != o) {
                self.unregister_meanwhile(k);
                self.ev.emit(Level::Warn, "owner.reclaimed", &format!("key={k} owner={} registered_as={}", q(o), q(&d)));
                dropped.insert((d, k.clone()));
            }
        }
        for (ns, o) in &theirs.spaces {
            if self.records.spaces.get(ns) == Some(o) {
                continue;
            }
            let keys: Vec<(String, String)> =
                self.defs.values().filter(|d| key::group(&d.name) == ns && d.owner != *o).map(|d| (d.owner.clone(), d.name.clone())).collect();
            if !keys.is_empty() {
                self.ev.emit(Level::Warn, "owner.reclaimed", &format!("space={ns} owner={} keys={}", q(o), keys.len()));
            }
            for (x, k) in keys {
                self.unregister_meanwhile(&k);
                dropped.insert((x, k));
            }
            self.records.spaces.insert(ns.clone(), o.clone());
        }
        let owners: BTreeSet<&str> = dropped.iter().map(|(o, _)| o.as_str()).collect();
        for o in owners {
            let keys: BTreeSet<String> = dropped.iter().filter(|(x, _)| x == o).map(|(_, k)| k.clone()).collect();
            self.notify_keys("unregistered", o, &keys);
        }
    }

    /// Takes the definition of `key` away and keeps its value unregistered: what an unchecked registration
    /// wrote meanwhile does not replace the owner's stored value.
    fn unregister_meanwhile(&mut self, key: &str) {
        self.defs.remove(key);
        if let Some(v) = self.values.remove(key) {
            self.orphans.insert(key.to_string(), v);
        }
        self.pending.remove(key);
    }
}
