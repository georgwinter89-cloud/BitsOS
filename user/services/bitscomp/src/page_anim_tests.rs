//! AS-3: the model of the page's animation sets: one card per installed set in the runner's order, what each offers
//! by its verdict, the buttons of its programs, the cards' room, and the list settingsd gets. No picture is compared
//! and no click imitated (Georg 17.11.): the parts are checked as data.

use super::*;
use crate::animset::test_set;

fn refused(id: &str, why: &str) -> Entry {
    Entry { id: id.into(), name_de: String::new(), name_en: String::new(), state: State::Refused(why.into()) }
}

fn named(id: &str, tag: u64, name: &str, ready: bool) -> Entry {
    let set = test_set::set(id, tag, 400);
    let mut e = test_set::entry(&set, ready);
    e.name_de = name.into();
    e
}

fn sets(cards: Vec<SetCard>, still: bool) -> Sets {
    Sets { cards, still }
}

/// AS-3: red if a set is missing from the page, out of order or without its verdict, or a missing choice gets no card.
#[test]
fn one_card_per_installed_set_in_its_order_with_its_verdict() {
    let entries = vec![
        named("licht", 1, "Licht und Glas", true),
        named("absicht", 2, "Absicht", false),
        refused("neon", "set.json: line 3: unknown key \"blink\"\nmore"),
    ];
    let c = cards(&entries, "licht", None);
    let ids: Vec<&str> = c.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["licht", "absicht", "neon"]);
    assert_eq!(c[0].name, "Licht und Glas");
    assert_eq!((c[0].state.clone(), c[0].chosen), (CardState::Ready, true));
    assert_eq!((c[1].state.clone(), c[1].chosen), (CardState::Checking, false));
    assert_eq!(c[2].state, CardState::Refused("set.json: line 3: unknown key \"blink\"".into()), "the reason's first line");
    assert_eq!(c[2].name, "neon", "a manifest that could not be read is named by its folder");
    assert!(c[2].progs.is_empty());
    // The setting names a set no folder has: a card says so, and no other card looks chosen.
    let c = cards(&entries, "weg", None);
    assert_eq!(c.len(), 4);
    assert_eq!((c[3].id.as_str(), c[3].state.clone(), c[3].chosen), ("weg", CardState::Missing, true));
    assert!(c[..3].iter().all(|c| !c.chosen));
    // Chosen and refused: that card is the chosen one, greyed with its reason.
    let c = cards(&entries, "neon", None);
    assert_eq!(c.len(), 3);
    assert!(c[2].chosen && matches!(c[2].state, CardState::Refused(_)));
}

/// AS-3, spec §3: red if a card's line hides that its set is chosen, broken (with the reason) or missing.
#[test]
fn the_lines_say_each_state_in_plain_words() {
    let entries = vec![named("licht", 1, "Licht und Glas", true), refused("neon", "boot.frag (boot): 0:4: syntax error")];
    let c = cards(&entries, "licht", None);
    assert_eq!(line(&c[0]), ("Gewählt: so bewegt sich der Bildschirm jetzt.".to_string(), false));
    assert_eq!(line(&c[1]), ("Kaputt und nicht benutzbar: boot.frag (boot): 0:4: syntax error".to_string(), true));
    let c = cards(&entries, "neon", None);
    assert_eq!(line(&c[0]).0, "Ein Klick auf „Wählen“, und der Bildschirm bewegt sich so.");
    assert_eq!(
        line(&c[1]),
        ("Gewählt, aber kaputt: es bewegt sich nichts, bis du ein anderes wählst. boot.frag (boot): 0:4: syntax error".to_string(), true)
    );
    let c = cards(&entries, "weg", None);
    assert_eq!(line(&c[2]), ("Gewählt, aber nicht installiert: es bewegt sich nichts, bis du ein anderes wählst.".to_string(), true));
}

/// AS-3: red if the preview buttons leave the spec's event order or name a program by its code word.
#[test]
fn the_programs_are_the_events_in_the_specs_order_then_the_variants() {
    let set = test_set::set("probe", 1, 400);
    let p = progs(&set);
    let names: Vec<&str> = p.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["window-open", "window-close", "workspace-switch", "focus", "notice", "assistant", "ambient", "boot", "glitch"]);
    let texts: Vec<&str> = p.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(
        texts,
        ["Fenster öffnen", "Fenster schließen", "Arbeitsraum wechseln", "Fokus", "Meldung", "Assistent", "Hintergrund", "Start", "Arbeitsraum wechseln (glitch)"]
    );
}

/// AS-1: red if one of absicht's moving effects of design v2 (four events, four variants) loses its button.
#[test]
fn the_shipped_absicht_offers_its_four_events_and_four_variants() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("animsets");
    let set = crate::animset::load::read(&dir, "absicht", 1).expect("absicht is read");
    let names: Vec<String> = progs(&set).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names[..4], ["workspace-switch", "assistant", "ambient", "boot"]);
    let mut variants = names[4..].to_vec();
    variants.sort();
    assert_eq!(variants, ["carousel", "glitch", "morph", "title"]);
}

/// Spec §3: red if a set still being checked or refused can be chosen or previewed, or the chosen one again.
#[test]
fn only_a_usable_set_offers_its_choice_its_loop_and_its_programs() {
    let entries = vec![named("licht", 1, "Licht und Glas", true), named("absicht", 2, "Absicht", true), named("neu", 3, "Neu", false), refused("neon", "x")];
    let s = sets(cards(&entries, "licht", None), false);
    let parts = controls(&s, 4, 100, 200, 840);
    let of = |k: usize| parts.iter().filter(|(p, _)| matches!(p, Part::SetLoop(_, c) | Part::SetPick(_, c) | Part::SetPlay(_, c, _) if *c == k)).map(|(p, _)| *p).collect::<Vec<_>>();
    let chosen = of(0);
    assert!(chosen.contains(&Part::SetLoop(4, 0)) && !chosen.contains(&Part::SetPick(4, 0)), "the chosen set is not chosen again: {chosen:?}");
    assert_eq!(chosen.iter().filter(|p| matches!(p, Part::SetPlay(..))).count(), 9, "one Vorschau per program");
    let other = of(1);
    assert!(other.contains(&Part::SetPick(4, 1)) && other.contains(&Part::SetLoop(4, 1)));
    assert!(of(2).is_empty(), "a set still being checked offers nothing yet");
    assert!(of(3).is_empty(), "a refused set offers nothing");
    assert_eq!(part_name(&s, Part::SetPick(4, 1)), "set-pick=absicht");
    assert_eq!(part_name(&s, Part::SetPlay(4, 0, 8)), "set-play=licht=glitch");
    assert_eq!(part_name(&s, Part::SetLoop(4, 0)), "set-loop=licht");
}

/// AS-3 layout: red if cards overlap, a button leaves its card at some width, or the 16:9 picture is bent.
#[test]
fn the_cards_stand_one_under_the_other_with_every_button_inside_its_card() {
    let entries = vec![named("licht", 1, "Licht und Glas", true), named("absicht", 2, "Absicht", true)];
    for avail in [840, 560, 300] {
        let s = sets(cards(&entries, "licht", None), false);
        let b = boxes(&s, 20, 50, avail);
        assert_eq!(b.len(), 2);
        assert!(b[1].card.y >= b[0].card.y + b[0].card.h, "{avail}: no overlap");
        for x in &b {
            let inside = |r: &Rect| r.x >= x.card.x && r.y >= x.card.y && r.x + r.w <= x.card.x + x.card.w && r.y + r.h <= x.card.y + x.card.h;
            assert!(inside(&x.pic) && inside(&x.pick) && x.progs.iter().all(inside), "{avail}: {x:?}");
            assert_eq!(x.pic.w * 9 / 16, x.pic.h, "{avail}: the picture is 16:9 like the output it stands for");
        }
        let still = sets(cards(&entries, "licht", None), true);
        assert!(height(&still, avail) > height(&s, avail), "the line at Bewegung aus has its room");
        let line = still_line(&still, 20, 50, avail);
        assert!(line.y >= b[1].card.y + b[1].card.h);
    }
}

/// AS-3: red if the playing card marks the wrong program, or a refused set shows as playing.
#[test]
fn the_card_that_plays_knows_what_it_plays() {
    let entries = vec![named("licht", 1, "Licht und Glas", true), named("absicht", 2, "Absicht", true), refused("neon", "x")];
    let c = cards(&entries, "licht", Some(("absicht", Some("glitch"))));
    assert_eq!((c[0].playing, c[1].playing), (None, Some(Some(8))));
    let c = cards(&entries, "licht", Some(("licht", None)));
    assert_eq!((c[0].playing, c[1].playing), (Some(None), None));
    let c = cards(&entries, "licht", Some(("neon", None)));
    assert!(c.iter().all(|c| c.playing.is_none()), "a refused set plays nothing");
}

/// AS-3: red if settingsd gets the list before the verdicts, a bad folder name as a set, or a reason it refuses.
#[test]
fn settingsd_gets_the_usable_sets_and_the_refused_ones_once_every_verdict_is_final() {
    let mut entries = vec![named("licht", 1, "Licht und Glas", true), named("absicht", 2, "Absicht", false)];
    assert_eq!(offer(&entries), None, "absicht is still being checked");
    entries[1] = refused("absicht", "wipe.frag (workspace-switch): 0:12: 'u_nope' : undeclared identifier\n0:13: more");
    entries.push(refused("Mein Set", "set.json: id: want [a-z0-9-]"));
    let j = offer(&entries).expect("final");
    assert_eq!(j.get("op").and_then(Json::as_str), Some("choices"));
    assert_eq!(j.get("key").and_then(Json::as_str), Some("desktop.animset"));
    let strs = |k: &str| j.get(k).and_then(Json::as_array).unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(strs("choices"), ["licht"]);
    assert_eq!(strs("choices_de"), ["Licht und Glas"]);
    let r = j.get("refused").and_then(Json::as_array).unwrap();
    assert_eq!(r.len(), 1, "a folder whose name is no set id cannot be chosen at all");
    assert_eq!(r[0].get("id").and_then(Json::as_str), Some("absicht"));
    assert_eq!(r[0].get("reason").and_then(Json::as_str), Some("wipe.frag (workspace-switch): 0:12: 'u_nope' : undeclared identifier"));
    // A reason settingsd would not take is made one it takes: no control characters, at most 300 characters.
    let long = format!("a\tb{}", "x".repeat(400));
    let j = offer(&[refused("lang", &long)]).unwrap();
    let reason = j.get("refused").and_then(Json::as_array).unwrap()[0].get("reason").and_then(Json::as_str).unwrap().to_string();
    assert!(reason.starts_with("a b") && reason.chars().count() == 300, "{reason}");
    // No set at all is a list too: settingsd then answers that none is usable.
    let none = offer(&[]).unwrap();
    assert_eq!(none.get("choices").and_then(Json::as_array).map(<[Json]>::len), Some(0));
}
