//! The shipped set licht (AS-2) as the runner reads it: every event, the lengths of spec §2, its parts and names, which
//! pictures its programs make, which uniforms its programs really read (the boot's still picture, no `u_scale`), its
//! helper block's one copy, and the one number its notice program shares with set.json. That its shaders compile and
//! link is `shipped_tests`' check of every shipped set.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::load::{self, Set};
use super::shipped_tests::{Scratch, reflect};
use super::{Event, Part, Shape, clock};

fn animsets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("animsets")
}

fn licht() -> Set {
    load::read(&animsets(), "licht", 1).unwrap_or_else(|e| panic!("the shipped set licht is refused: {e}"))
}

fn def(set: &Set, e: Event) -> &super::manifest::Def {
    let i = set.event(e).unwrap_or_else(|| panic!("licht has no {} program", e.name()));
    &set.progs[i].def
}

/// A-1/A-3: red if licht, the default, lacks an event's program or its boot is a still file, not drawn.
#[test]
fn licht_is_read_whole_with_a_program_for_every_event_and_no_variant() {
    let set = licht();
    for e in Event::ALL {
        assert!(set.event(e).is_some(), "licht plays {}", e.name());
    }
    assert_eq!(set.progs.len(), Event::ALL.len(), "one program per event, no variant");
    assert!(
        !def(&set, Event::Boot).still,
        "licht's start screen is its moving boot shader (A-3), drawn from the start"
    );
}

/// A-1: red if the default set is not licht, or the page shows licht under another name than Licht und Glas.
#[test]
fn licht_has_its_names() {
    let set = licht();
    assert_eq!(
        (set.id.as_str(), set.name_de.as_str(), set.name_en.as_str()),
        ("licht", "Licht und Glas", "Light and glass")
    );
    assert_eq!(super::DEFAULT, "licht", "A-1: licht is the default set");
}

/// Spec §2 lengths: red if a licht event leaves the spec's length, or calm would cut one of licht's one-shots.
#[test]
fn licht_s_lengths_are_spec_section_2_s_and_calm_shortens_none_of_its_one_shots() {
    let set = licht();
    let want = [
        (Event::WindowOpen, 450, 0),
        (Event::WindowClose, 350, 0),
        (Event::WorkspaceSwitch, 550, 0),
        (Event::Focus, 250, 0),
        (Event::Notice, 280, 240),
        (Event::Boot, 900, 0),
    ];
    for (e, ms, ms_out) in want {
        let d = def(&set, e);
        assert_eq!((d.ms, d.ms_out), (ms, ms_out), "{}", e.name());
    }
    for e in Event::ALL.into_iter().filter(|e| matches!(e.shape(), Shape::OneShot | Shape::Held)) {
        let d = def(&set, e);
        for ms in [d.ms, d.ms_out].into_iter().filter(|ms| *ms > 0) {
            assert!(
                Duration::from_millis(u64::from(ms)) <= clock::CALM_MOST,
                "{} {ms} ms is within calm's cap",
                e.name()
            );
        }
    }
    assert_eq!((def(&set, Event::Ambient).ms, def(&set, Event::Assistant).ms), (0, 0), "continuous");
}

/// A-4: red if licht draws over the map, mark or headline (design v2's still look) or leaves a ring undrawn.
#[test]
fn licht_draws_the_ground_and_every_ring_and_leaves_map_mark_and_headline_to_the_still_look() {
    let set = licht();
    assert_eq!(def(&set, Event::Ambient).parts, [Part::Ground]);
    assert_eq!(def(&set, Event::Assistant).parts, [Part::RingTop, Part::RingSide, Part::Feld]);
}

/// A program that names the old and new pictures gets them made, the live one a whole extra draw of the desktop each
/// frame: only the switch reads them, so the boot's leave and every preview card draw the desktop once. The window's
/// and the card's own picture is made for the events that draw it.
#[test]
fn only_licht_s_switch_makes_the_old_and_new_pictures() {
    let set = licht();
    for p in &set.progs {
        let switch = p.event == Event::WorkspaceSwitch;
        assert_eq!(p.samples[1..], [switch, switch], "{}: u_old, u_new", p.name);
        if matches!(p.event, Event::WindowOpen | Event::WindowClose | Event::Notice) {
            assert!(p.samples[0], "{}: u_win", p.name);
        }
    }
}

/// What the compiler finds each program really reading: the boot's start picture is boot.png (AB renders it from this
/// program at u_progress, u_t and u_p 0), so it reads no picture and nothing of the theme but the accent (no `u_dark`,
/// no `u_glow`); and no program sizes by `u_scale` (a preview card's R is its own size).
#[test]
fn licht_s_boot_reads_only_what_its_start_picture_may_and_no_program_reads_u_scale() {
    let set = licht();
    let tmp = Scratch::new("licht-reflect");
    let still = ["R", "A", "u_t", "u_p", "u_progress", "u_area", "u_origin"];
    for p in &set.progs {
        let read = reflect(&tmp.0, &format!("#version 100\n{}", p.source))
            .unwrap_or_else(|e| panic!("{} does not compile or link:\n{e}", p.name));
        assert!(!read.iter().any(|u| u == "u_scale"), "{} reads u_scale: {read:?}", p.name);
        if p.event == Event::Boot {
            let more: Vec<_> = read.iter().filter(|u| !["matrix", "tex_matrix"].contains(&u.as_str())).collect();
            assert!(more.iter().all(|u| still.contains(&u.as_str())), "boot reads beyond {still:?}: {more:?}");
            assert!(more.iter().any(|u| *u == "u_progress"), "boot shows the real progress: {more:?}");
        }
    }
}

/// The block between `licht helpers begin` and `end` in `file`.
fn helpers(file: &str) -> String {
    let text = std::fs::read_to_string(animsets().join("licht").join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
    let (b, e) = ("// --- licht helpers begin ---", "// --- licht helpers end ---");
    let from = text.find(b).unwrap_or_else(|| panic!("{file} has no mark {b}"));
    let to = text.find(e).unwrap_or_else(|| panic!("{file} has no mark {e}"));
    text[from..to].to_string()
}

/// workspace-switch.frag carries licht.frag's helpers (a file of its own, as only it may name the old and new
/// pictures): word for word, so the two never drift apart.
#[test]
fn workspace_switch_frag_s_helpers_are_licht_frag_s_word_for_word() {
    assert_eq!(helpers("workspace-switch.frag"), helpers("licht.frag"));
}

/// The notice program tells its way out from its way in by u_t past the way in's length; that length is set.json's.
#[test]
fn licht_s_notice_program_knows_set_json_s_way_in() {
    let set = licht();
    let i = set.event(Event::Notice).expect("notice");
    let line = set.progs[i]
        .source
        .lines()
        .find_map(|l| l.trim().strip_prefix("const float L_NOTICE_IN = "))
        .expect("licht.frag's L_NOTICE_IN");
    let secs: f32 = line.split(';').next().unwrap_or("").parse().expect("a number");
    assert_eq!((secs * 1000.0).round() as u32, def(&set, Event::Notice).ms);
}
