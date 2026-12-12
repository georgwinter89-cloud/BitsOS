//! The table Georg reads: Test | Meldung | Ursache | was passiert, in plain German. The test column keeps the
//! register's identity (the one name a test has everywhere); the other columns say no code words.
use super::bisect::{Search, Try};
use super::derive::Role;
use super::judge::{Judged, Line};
use super::rerun;
use super::table::{Row, State};

/// The message's first line, shortened, as one table cell.
pub fn message_cell(m: Option<&str>) -> String {
    let first = match super::matching::first_line(m) {
        "" => "(keine Meldung)",
        l => l,
    };
    let mut c: String = first.chars().take(100).collect();
    if first.chars().count() > 100 {
        c.push('…');
    }
    c.replace('|', "\\|")
}

pub fn cause(l: &Line) -> String {
    match &l.red.role {
        Role::Collector(1) => "Sammelrot: ein roter Test darunter".into(),
        Role::Collector(n) => format!("Sammelrot: {n} rote Tests darunter"),
        Role::Follows(from) => format!("folgt aus {}", from.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", ")),
        Role::Own => match &l.trials {
            Some(Ok(t)) if rerun::is_load(t) => "nur unter Last rot: allein 3 von 3 grün".into(),
            Some(Ok(t)) => match rerun::not_started(t) {
                Some((n, why)) if rerun::unproven(t) => {
                    format!("allein nicht geprüft: {n} von {} Läufen nicht gestartet ({why}), {} grün", t.len(), rerun::greens(t))
                }
                not_started => {
                    let mut c = format!("echt: allein {} von {} grün", rerun::greens(t), t.len());
                    if let Some((n, why)) = rerun::no_result(t) {
                        c += &format!(", {n} ohne Ergebnis ({why})");
                    }
                    if let Some((n, why)) = not_started {
                        c += &format!(", {n} nicht gestartet ({why})");
                    }
                    c
                }
            },
            Some(Err(_)) if matches!(l.red.id, crate::testreg::id::TestId::Step(_)) => "der Schritt selbst ist rot, nicht nur durch rote Tests darunter".into(),
            Some(Err(why)) => format!("allein nicht wiederholt: {why}"),
            None => "allein nicht wiederholt".into(),
        },
    }
}

fn owner(r: &Row) -> String {
    if r.owner == "desk" { "der Desk".into() } else { format!("Lane {}", r.owner.to_uppercase()) }
}

fn due(r: &Row) -> String {
    r.due.map_or("ohne Fälligkeit".into(), |d| format!("fällig in Welle {d}"))
}

pub fn next(l: &Line, wave: u32) -> String {
    match &l.red.role {
        Role::Collector(_) => return "siehe die Tests darunter".into(),
        Role::Follows(_) => return "nichts Eigenes: wird mit dem Rot davor grün".into(),
        Role::Own => {}
    }
    if let Some(now) = &l.row {
        let r = &now.row;
        return match (now.before, r.state) {
            (None, _) => format!("neue Zeile angelegt: {}, {}", owner(r), due(r)),
            (Some(State::Watch), _) => format!("Beobachtung wird Zeile: {}, {}", owner(r), due(r)),
            (Some(State::Proven | State::Closed), _) => format!("war als behoben belegt, ist wieder rot: Zeile wieder offen, {}, {}", owner(r), due(r)),
            (_, _) if r.due.is_some_and(|d| d <= wave) => format!("bekannt, Zeile überfällig ({}): {} bekommt sie in der nächsten Welle", due(r), owner(r)),
            _ => format!("bekannt: {} bekommt es, {}", owner(r), due(r)),
        };
    }
    if l.no_owner.is_some() {
        return "neu, nur unter Last, aber keine Zeile: für diesen Test ist kein Eigner eingetragen".into();
    }
    match &l.trials {
        Some(Ok(t)) if rerun::is_load(t) => "neu, nur unter Last: der Lauf war schon gezählt, keine Zeile".into(),
        Some(Ok(_)) if l.is_new_and_always_red() => "neu und echt: die Suche nach der Lane folgt".into(),
        Some(Ok(t)) if rerun::unproven(t) => "neu, allein nicht geprüft: von Hand allein wiederholen".into(),
        Some(Ok(_)) => "neu, allein mal rot, mal grün: der Desk legt die Zeile mit ihrer Art an".into(),
        Some(Err(_)) if matches!(l.red.id, crate::testreg::id::TestId::Step(_)) => "neu: den Schritt einzeln wiederholen".into(),
        _ => "neu: von Hand allein wiederholen".into(),
    }
}

/// What the lane search found, for the "was passiert" column.
pub fn search_text(s: &Result<Search, String>) -> String {
    let s = match s {
        Ok(s) => s,
        Err(e) => return format!("neu und echt: Suche nach der Lane abgebrochen ({e})"),
    };
    let tr = |t: &Try| match t {
        Try::Green => "grün".to_string(),
        Try::Red => "rot".to_string(),
        Try::BuildFailed(w) => format!("Bau rot ({w})"),
        Try::NotRun(w) => format!("nicht gelaufen ({w})"),
        Try::Conflicts => "nicht versucht: die Rücknahme hat Konflikte".to_string(),
    };
    if s.base != Try::Green {
        return format!("neu und echt: schon vor der Welle {}, also aus keiner Lane dieser Welle", tr(&s.base));
    }
    let guilty = s.guilty();
    let rest: Vec<String> = s.lanes.iter().filter(|(_, t)| *t != Try::Green).map(|(l, t)| format!("ohne {l} {}", tr(t))).collect();
    let tail = if rest.is_empty() { String::new() } else { format!(" ({})", rest.join(", ")) };
    match guilty.as_slice() {
        [] if s.lanes.is_empty() => "neu und echt: vor der Welle grün, aber keine Lane-Merges gefunden".into(),
        [] => format!("neu und echt: ohne jede einzelne Lane rot{tail}"),
        [one] => format!("neu und echt: rot seit dem Merge der Lane {one} (ohne sie grün){tail}"),
        many => format!("neu und echt: ohne jede dieser Lanes grün: {}{tail}", many.join(", ")),
    }
}

pub fn print(j: &Judged, gate: &str) {
    println!("reds: Gate-Lauf {gate}: {} rot", j.lines.len());
    println!("| Test | Meldung | Ursache | was passiert |");
    println!("|---|---|---|---|");
    for l in &j.lines {
        println!("| `{}` | {} | {} | {} |", l.red.id, message_cell(l.red.message.as_deref()), l.cause.replace('|', "\\|"), l.next.replace('|', "\\|"));
    }
    for r in &j.gone {
        println!("reds: Beobachtung ohne Rot in {} Gates entfernt: {}", super::life::WATCH_GATES, r.test);
    }
    if j.counted_before {
        println!("reds: dieser Lauf war schon gezählt; die Zähler der Zeilen haben sich durch ihn nicht geändert");
    }
}
