//! The runner on the desktop (AS-1 (1), (5)): a chosen set that is missing or refused is said once, in the journal
//! and in plain German, plays no motion and takes no other set by itself, while design v2's still look stays (A-4);
//! the hooks give each event its real inputs and pictures; the ground's motion asks for frames only while it shows.
//! In this lane's branch the default set licht is not shipped yet, so the first case is the start it really has.

use smithay::reexports::wayland_server::Display;

use super::*;
use crate::animset::test_set;
use crate::theme::Motion;

fn app() -> (Display<App>, App) {
    let d = Display::<App>::new().expect("display");
    let a = App::new(d.handle(), "wy-animset-test".into(), (2560, 1440));
    (d, a)
}

/// The shipped absicht, read and compiled.
fn absicht() -> Entry {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("animsets");
    let set = Rc::new(load::read(&dir, "absicht", 1).expect("absicht is read"));
    Entry { id: set.id.clone(), name_de: set.name_de.clone(), name_en: set.name_en.clone(), state: State::Ready(set) }
}

/// An app with `entries` installed, the first one chosen, at `motion`.
fn playing(entries: Vec<Entry>, motion: Motion) -> (Display<App>, App) {
    let (d, mut app) = app();
    std::rc::Rc::make_mut(&mut app.theme).motion = motion;
    let id = entries[0].id.clone();
    app.settings.set(KEY, &id);
    app.anim_apply();
    app.sets.set_entries(entries, crate::pacer::now());
    (d, app)
}

/// An app playing the made-up set with every event (`test_set`, tag 9), one-shots of 400 ms.
fn full() -> (Display<App>, App) {
    playing(vec![test_set::entry(&test_set::set("probe", 9, 400), true)], Motion::Medium)
}

/// The made-up set with `f` done to each of its programs.
fn changed(f: impl Fn(&mut load::Prog)) -> Entry {
    let set = test_set::set("probe", 9, 400);
    let mut progs = Rc::try_unwrap(set).expect("one owner").progs;
    progs.iter_mut().for_each(f);
    let set = Rc::new(Set { tag: 9, id: "probe".into(), name_de: "probe".into(), name_en: "probe".into(), progs });
    test_set::entry(&set, true)
}

fn set_draw(e: &FxElement) -> &SetDraw {
    match &e.kind {
        Kind::Set(d) => d,
        other => panic!("a set element, not {other:?}"),
    }
}

fn is_set(e: &FxElement) -> bool {
    matches!(e.kind, Kind::Set(_))
}

const MAP: Rect = Rect { x: 1800, y: 200, w: 600, h: 400 };
const RING: Rect = Rect { x: 40, y: 20, w: 48, h: 48 };
const FELD: Rect = Rect { x: 900, y: 1300, w: 400, h: 60 };

/// AS-1 (5), A-4: red if a missing set is said twice, absicht plays in its place, or the still parts go.
#[test]
fn a_missing_chosen_set_is_said_once_and_the_desktop_keeps_its_still_look() {
    let (_d, mut app) = app();
    let journal = crate::report::tests::capture();
    app.sets.set_entries(vec![absicht()], crate::pacer::now());
    app.desk.notice = None;
    say(&mut app);
    let lines = crate::report::tests::lines(&journal);
    assert_eq!(lines, [format!("bitscomp animset.missing id=licht dir={DIR}")]);
    let notice = app.desk.notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(notice.starts_with("Animationen: Das Set „licht“ ist nicht installiert."), "{notice}");
    assert!(app.sets.current().is_none(), "absicht is not taken in its place");
    app.desk.notice = None;
    say(&mut app);
    assert_eq!(crate::report::tests::lines(&journal).len(), 1, "said once");
    assert!(app.desk.notice.is_none());
    app.anim_switch();
    assert!(app.sets.playing(Event::WorkspaceSwitch).is_empty(), "the switch shows its end picture at once");
    assert!(crate::fx::plan::ground(&mut app, false).iter().all(|e| !is_set(e)), "no ambient");
    assert!(overlays(&mut app).is_empty());
    // A-4: design v2's dots, dash and sweep at rest stay where no set draws them.
    let ring = crate::animset::parts::ring(&mut app, Part::RingTop, RING, 48.0, 0.0).expect("the ring");
    assert!(matches!(ring.kind, Kind::Ring { .. }), "Claude's dash at rest: {:?}", ring.kind);
    let feld = crate::animset::parts::feld(&mut app, FELD).expect("the Feld's ring");
    assert!(matches!(feld.kind, Kind::Dot { stroke, .. } if stroke > 0.0), "the Feld's ring at rest");
    let dot = crate::animset::parts::headline(&mut app, MAP).expect("the headline's dot");
    assert!(matches!(dot.kind, Kind::Dot { stroke: 0.0, .. }), "the headline's dot at rest");
    assert!(crate::animset::parts::map(&mut app, MAP).is_none(), "no sweep of a set over the map");
    let disc = crate::fx::plan::disc(&mut app, MAP).expect("the map's disc");
    assert!(matches!(disc.kind, Kind::Disc { sweep: 1.0, .. }), "its sweep at rest is the disc's");
    assert_eq!(app.sets.step(app.refresh), None, "nothing moves, no frame");
    app.settings.set(KEY, "absicht");
    app.anim_apply();
    assert_eq!(app.sets.current().map(|s| s.id.as_str()), Some("absicht"), "until a valid set is chosen");
    assert!(crate::fx::plan::ground(&mut app, false).iter().any(is_set));
    let ring = crate::animset::parts::ring(&mut app, Part::RingTop, RING, 48.0, 0.0).expect("the ring");
    assert!(is_set(&ring), "absicht draws the ring, dash and core");
    let disc = crate::fx::plan::disc(&mut app, MAP).expect("the map's disc");
    assert!(matches!(disc.kind, Kind::Disc { sweep: 0.0, .. }), "absicht's sweep turns over the disc instead");
}

/// A-4, set.json `parts`: red if a part the set leaves out loses design v2's still dot or map sweep.
#[test]
fn a_set_that_leaves_a_part_out_keeps_the_still_look_there() {
    let entry = changed(|p| {
        if p.event == Event::Ambient {
            p.def.parts = vec![Part::Ground];
        }
    });
    let (_d, mut app) = playing(vec![entry], Motion::Medium);
    assert!(crate::fx::plan::ground(&mut app, false).iter().any(is_set), "it draws the ground");
    let dot = crate::animset::parts::headline(&mut app, MAP).expect("the headline's dot");
    assert!(matches!(dot.kind, Kind::Dot { .. }), "and leaves the headline's dot at rest");
    let disc = crate::fx::plan::disc(&mut app, MAP).expect("the disc");
    assert!(matches!(disc.kind, Kind::Disc { sweep: 1.0, .. }), "and the map's sweep");
    assert!(drawer(&app, Part::Map).is_none() && drawer(&app, Part::Ground).is_some());
}

/// Spec §3 (refused whole, no fallback): red if a broken chosen set plays anything, even by ctl fx play.
#[test]
fn a_refused_chosen_set_is_said_and_never_played() {
    let (_d, mut app) = app();
    let refused = Entry {
        id: "licht".into(),
        name_de: "Licht und Glas".into(),
        name_en: "Light and glass".into(),
        state: State::Refused("boot.frag (boot): 0:3(1): error: syntax error".into()),
    };
    app.sets.set_entries(vec![absicht(), refused], crate::pacer::now());
    app.desk.notice = None;
    say(&mut app);
    let notice = app.desk.notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(notice.starts_with("Animationen: Das Set „Licht und Glas“ ist kaputt"), "{notice}");
    assert!(app.sets.current().is_none());
    assert!(app.anim_play("workspace-switch", None).is_err(), "nothing plays, not even by ctl");
}

/// Spec §3: red if `animset.refused` is missing, said twice, or carries more than the reason's first line.
#[test]
fn a_refusal_is_one_journal_line_with_the_reason_s_first_line() {
    let journal = crate::report::tests::capture();
    refused("licht", "boot.frag (boot): 0:3(1): error: syntax error\n0:4(2): error: more\n");
    let lines = crate::report::tests::lines(&journal);
    let want = format!("bitscomp animset.refused id=licht reason={}", svcevents::q("boot.frag (boot): 0:3(1): error: syntax error"));
    assert_eq!(lines, [want]);
}

/// AS-1 (5): red if licht is said missing before settingsd answered, while another set may yet be chosen.
#[test]
fn nothing_is_said_before_the_setting_is_known() {
    let (_d, mut app) = app();
    let journal = crate::report::tests::capture();
    let (w, _rx) = crate::settings_write::Writer::for_test();
    (app.settings_writer, app.settings_live) = (Some(w), false);
    app.sets.set_entries(vec![absicht()], crate::pacer::now());
    app.desk.notice = None;
    say(&mut app);
    assert!(crate::report::tests::lines(&journal).is_empty(), "settingsd has not answered: licht may yet be chosen");
    assert!(app.desk.notice.is_none());
    app.settings_live = true;
    say(&mut app);
    assert_eq!(crate::report::tests::lines(&journal).len(), 1, "once it has");
}

/// Spec 7.4 window-open: red if the window shows twice (itself and the set) or its picture lags behind it.
#[test]
fn an_opening_window_is_held_out_and_drawn_by_the_set_at_its_place() {
    let (_d, mut app) = full();
    let at = Inputs { rect: [100.0, 100.0, 800.0, 600.0], ..Inputs::default() };
    assert!(app.sets.start(Owner::Window(5), Event::WindowOpen, at, crate::pacer::now()).is_some());
    let e = play(&mut app, Owner::Window(5)).expect("the open plays");
    assert_eq!(set_draw(&e).tex, [Tex::Hidden([100, 100, 800, 600]), Tex::None, Tex::None]);
    assert!(holds(&e), "its own elements go into u_win");
    app.sets.move_to(Owner::Window(5), [120.0, 90.0, 800.0, 600.0]);
    let e = play(&mut app, Owner::Window(5)).expect("the open plays");
    assert_eq!(set_draw(&e).tex[0], Tex::Hidden([120, 90, 800, 600]), "the picture follows the window");
    assert_eq!(set_draw(&e).u.rect, [120.0, 90.0, 800.0, 600.0]);
}

/// Spec §3 GPU budget: red if a program that reads no u_win or u_new still costs a picture or a desktop draw.
#[test]
fn a_program_that_does_not_read_a_picture_gets_none_made() {
    let (_d, mut app) = playing(vec![changed(|p| p.samples = [false, true, false])], Motion::Medium);
    let at = Inputs { rect: [100.0, 100.0, 800.0, 600.0], ..Inputs::default() };
    app.sets.start(Owner::Window(5), Event::WindowOpen, at, crate::pacer::now());
    let e = play(&mut app, Owner::Window(5)).expect("the open plays");
    assert_eq!(set_draw(&e).tex, [Tex::None; 3]);
    assert!(!holds(&e), "a program without u_win draws over the window, which stays in the frame");
    app.anim_switch();
    let e = overlays(&mut app);
    assert_eq!(set_draw(&e[0]).tex[2], Tex::None, "no live scene drawn for a switch that does not read u_new");
}

/// Spec 7.9: red if absicht starts drawing window opens, or ctl cannot play its title reveal on a window picture.
#[test]
fn absicht_plays_its_title_reveal_as_a_window_opening_from_ctl() {
    let (_d, mut app) = playing(vec![absicht()], Motion::Medium);
    let at = Inputs { rect: [100.0, 100.0, 800.0, 600.0], ..Inputs::default() };
    assert!(
        app.sets.start(Owner::Window(5), Event::WindowOpen, at, crate::pacer::now()).is_none(),
        "absicht has no window-open: drawn as ever"
    );
    assert!(app.anim_play("title", Some(0.5)).is_ok(), "its title reveal plays as a window opening");
    let e = overlays(&mut app);
    let d = set_draw(e.first().expect("the variant's element"));
    assert!(matches!(d.tex[0], Tex::Cut { .. }), "ctl's window picture is cut from the last frame");
    assert_eq!(d.u.p, as_curve_rise(0.5));
}

/// A-3: red if absicht draws over its own start scene, asks frames for it, or wipes it without its last picture.
#[test]
fn absicht_draws_nothing_over_its_start_scene_and_leaves_it_with_the_wipe() {
    let (_d, mut app) = playing(vec![absicht()], Motion::Medium);
    app.anim_boot_begin();
    assert!(overlays(&mut app).is_empty(), "its start screen is the design-v2 scene, which stands");
    assert_eq!(app.sets.step(app.refresh), None, "and asks for no frame");
    app.anim_boot_leave();
    let e = overlays(&mut app);
    let d = set_draw(e.first().expect("the leave's element"));
    // The wipe reads only the old picture: the desktop shows through its hole, no live scene is drawn for it.
    assert!(
        matches!(d.tex, [Tex::None, Tex::Cut { rect: [0, 0, 2560, 1440], .. }, Tex::None]),
        "the scene's last picture over the desktop: {:?}",
        d.tex
    );
    assert_eq!(app.sets.step(app.refresh), Some(app.refresh), "the leave gets every refresh");
}

/// Spec §2 workspace-switch: red if the switch lacks the old picture or the live new scene, or covers less than all.
#[test]
fn a_switch_plays_over_the_whole_screen_with_the_old_and_the_new_picture() {
    let (_d, mut app) = full();
    app.anim_switch();
    let e = overlays(&mut app);
    assert_eq!(e.len(), 1, "one element: {e:?}");
    assert!(matches!(set_draw(&e[0]).tex, [Tex::None, Tex::Cut { rect: [0, 0, 2560, 1440], .. }, Tex::Live]));
    assert_eq!(set_draw(&e[0]).u.area, [0.0, 0.0, 2560.0, 1440.0]);
}

/// Spec 7.4 notice: red if the same text restarts the way in, the card shows twice, or its way out lacks its picture.
#[test]
fn the_notice_comes_in_once_per_text_with_its_card_and_leaves_with_its_last_picture() {
    let (_d, mut app) = full();
    let card = [700, 80, 400, 60];
    let now = crate::pacer::now;
    let e = notice(&mut app, Some((card, "a"))).expect("the way in");
    let first = app.sets.look(Owner::Notice, now()).expect("it plays").serial;
    assert_eq!(set_draw(&e).tex[0], Tex::Hidden(card), "the card is held out and drawn by the set");
    notice(&mut app, Some((card, "a")));
    assert_eq!(app.sets.playing(Event::Notice), [Owner::Notice], "one play");
    assert_eq!(app.sets.look(Owner::Notice, now()).map(|l| l.serial), Some(first), "the same text goes on");
    notice(&mut app, Some((card, "b")));
    let l = app.sets.look(Owner::Notice, now()).expect("it plays");
    assert_eq!((l.serial, l.phase), (first, Phase::Run), "a new text while it comes in goes on with that way in");
    app.sets.frame(now() + std::time::Duration::from_secs(1));
    notice(&mut app, Some((card, "c")));
    let second = app.sets.look(Owner::Notice, now()).expect("it plays").serial;
    assert_ne!(second, first, "once it stands, a new text comes in again");
    let e = notice(&mut app, None).expect("the way out");
    let out = app.sets.look(Owner::Notice, now()).expect("it plays");
    assert_eq!(out.phase, Phase::Out);
    assert_eq!(set_draw(&e).tex[0], Tex::Cut { serial: out.serial, rect: card }, "the card's last picture");
    assert_ne!(out.serial, second, "taken anew when it leaves");
    assert!(!holds(&e), "nothing is held: the card is gone");
}

/// Spec §3 idle: red if a covered ambient asks frames, or a shown one asks off its tempo (refresh, 66 ms, none).
#[test]
fn the_ambient_asks_for_frames_only_while_it_shows() {
    for motion in [Motion::Medium, Motion::Calm, Motion::Off] {
        let (_d, mut app) = playing(vec![absicht()], motion);
        let step = match motion {
            Motion::Medium => Some(app.refresh),
            Motion::Calm => Some(super::super::clock::CALM_STEP.max(app.refresh)),
            Motion::Off => None,
        };
        let ground = crate::fx::plan::ground(&mut app, false);
        let set: Vec<&FxElement> = ground.iter().filter(|e| is_set(e)).collect();
        assert_eq!(set.len(), 1, "{motion:?}: the ground's part");
        assert_eq!(set_draw(set[0]).u.part, Part::Ground as u8 as f32);
        assert_eq!(app.sets.step(app.refresh), step, "{motion:?} while it shows");
        let covered = crate::fx::plan::ground(&mut app, true);
        assert!(covered.iter().all(|e| !is_set(e)), "{motion:?}: none under a fullscreen window");
        assert_eq!(app.sets.step(app.refresh), None, "{motion:?}: a covered idle desktop draws no frames");
    }
}

/// Spec §2/§3 idle-cheap: red if a standing focus asks frames or changes while still, or stays in the old set.
#[test]
fn a_standing_focus_asks_no_frame_and_follows_a_new_set() {
    use smithay::backend::renderer::element::Element;
    let other = test_set::set("other", 10, 400);
    let probe = test_set::set("probe", 9, 400);
    let (_d, mut app) = playing(vec![test_set::entry(&probe, true), test_set::entry(&other, true)], Motion::Medium);
    let at = Inputs { rect: [100.0, 100.0, 800.0, 600.0], ..Inputs::default() };
    let t0 = crate::pacer::now();
    app.sets.start(Owner::Focus, Event::Focus, at, t0);
    app.sets.frame(t0 + std::time::Duration::from_secs(1));
    let e = play(&mut app, Owner::Focus).expect("it stands");
    assert_eq!(set_draw(&e).u.p, 1.0);
    assert_eq!(app.sets.step(app.refresh), None, "no frame of its own once it stands");
    std::thread::sleep(std::time::Duration::from_millis(5));
    let again = play(&mut app, Owner::Focus).expect("it still stands");
    assert_eq!(set_draw(&again), set_draw(&e), "its T and u_t stand too: the same picture");
    assert_eq!(again.current_commit(), e.current_commit(), "so its area is not drawn again");
    app.sets.move_to(Owner::Focus, [120.0, 100.0, 800.0, 600.0]);
    let moved = play(&mut app, Owner::Focus).expect("it follows the window");
    assert_ne!(moved.current_commit(), e.current_commit(), "a moving window draws it again through its own change");
    app.settings.set(KEY, "other");
    app.anim_apply();
    let e = play(&mut app, Owner::Focus).expect("it still stands");
    assert_eq!(set_draw(&e).tag, 10, "in the new set's focus at once");
}

fn as_curve_rise(k: f32) -> f32 {
    super::super::curve::Curve::Rise.at(k)
}
