//! The runner on a virtual clock: events cut each other, nothing waits for them, no frame while nothing moves, the
//! three tempos, a live set change, one preview, and a chosen set that is missing or refused (AS-1 (1), (5)).

use std::time::Duration;

use super::{Inputs, Owner, Phase, Runner, State, Verdict, turn};
use crate::animset::test_set::{entry, set};
use crate::animset::Event;
use crate::theme::Motion;

fn ms(v: u64) -> Duration {
    Duration::from_millis(v)
}

const REFRESH: Duration = Duration::from_millis(7);

/// A runner with the sets `absicht` (tag 1) and `licht` (tag 2) compiled, `licht` chosen, at `motion`.
fn runner(motion: Motion) -> Runner {
    let mut r = Runner::default();
    r.set_entries(vec![entry(&set("absicht", 1, 400), true), entry(&set("licht", 2, 400), true)], ms(0));
    r.choose("licht", motion, ms(0));
    r
}

fn at() -> Inputs {
    Inputs { rect: [10.0, 10.0, 100.0, 100.0], ..Inputs::default() }
}

fn event_of(r: &Runner, owner: Owner, now: Duration) -> Option<Event> {
    r.look(owner, now).map(|l| l.set.progs[l.prog].event)
}

/// Spec §3 cut, no queue: red if a window's close waits behind its open, or another window's event cuts it.
#[test]
fn a_new_event_of_a_window_cuts_the_running_one_no_queue() {
    let mut r = runner(Motion::Medium);
    let w = Owner::Window(7);
    assert!(r.start(w, Event::WindowOpen, at(), ms(0)).is_some());
    r.frame(ms(100));
    assert_eq!(event_of(&r, w, ms(100)), Some(Event::WindowOpen));
    r.start(w, Event::WindowClose, at(), ms(100));
    assert_eq!(r.playing(Event::WindowOpen), [], "the open is cut");
    assert_eq!(r.playing(Event::WindowClose), [w], "one play for the window");
    let close = r.look(w, ms(100)).expect("the close plays");
    assert_eq!(close.p, 0.0, "from its own start");
    r.start(Owner::Window(8), Event::WindowOpen, at(), ms(100));
    assert_eq!(r.playing(Event::WindowClose), [w], "another window's event cuts nothing");
    r.start(w, Event::WindowOpen, at(), ms(200));
    assert_eq!(r.playing(Event::WindowClose), [], "and back again: still one");
}

/// Spec §3 input first: red if an event shows a frame late, asks frames after its end, or plays at off.
#[test]
fn an_event_asks_for_the_next_frame_at_once_and_holds_nothing() {
    let mut r = runner(Motion::Medium);
    r.start(Owner::Switch, Event::WorkspaceSwitch, at(), ms(1000));
    let l = r.look(Owner::Switch, ms(1000)).expect("it shows in the very frame it began");
    assert_eq!(l.p, 0.0);
    assert_eq!(r.step(REFRESH), Some(REFRESH), "the next frame is the next refresh");
    r.frame(ms(1200));
    assert_eq!(r.look(Owner::Switch, ms(1200)).map(|l| l.p), Some(0.5));
    r.frame(ms(1400));
    assert!(r.look(Owner::Switch, ms(1400)).is_none(), "over at its length, nothing to wait for");
    assert_eq!(r.step(REFRESH), None);
    let mut off = runner(Motion::Off);
    assert_eq!(off.start(Owner::Switch, Event::WorkspaceSwitch, at(), ms(0)), None, "off: the end picture at once");
    assert_eq!(off.step(REFRESH), None, "and no frame for it");
}

/// Spec §3 idle: red if an idle desktop, a covered ambient, a standing focus or a frozen clock asks a frame.
#[test]
fn no_frame_while_nothing_moves_or_the_ambient_is_covered() {
    let mut r = runner(Motion::Medium);
    assert_eq!(r.step(REFRESH), None, "idle, nothing shown");
    r.shown_continuous();
    assert_eq!(r.step(REFRESH), Some(REFRESH), "the ambient on the screen: every refresh, no faster");
    assert_eq!(r.step(REFRESH), None, "a frame that did not draw it (a fullscreen window over it) asks for none");
    r.start(Owner::Focus, Event::Focus, at(), ms(0));
    r.frame(ms(500));
    assert_eq!(r.look(Owner::Focus, ms(500)).map(|l| l.p), Some(1.0), "focus stands at its end picture");
    assert_eq!(r.step(REFRESH), None, "and asks for no frame there");
    r.frozen = Some(3.0);
    r.shown_continuous();
    assert_eq!(r.step(REFRESH), None, "a frozen clock asks for none");
    assert_eq!(r.time(ms(9000)), 3.0);
}

/// A-2 calm: red if the clock is not half speed, a long one-shot runs past 600 ms, or frames beat 66 ms.
#[test]
fn calm_halves_the_continuous_clock_and_caps_a_one_shot_at_600_ms() {
    let mut r = Runner::default();
    r.set_entries(vec![entry(&set("licht", 2, 1000), true)], ms(0));
    r.choose("licht", Motion::Calm, ms(0));
    assert_eq!(r.time(ms(4000)), 2.0);
    r.start(Owner::Switch, Event::WorkspaceSwitch, at(), ms(0));
    assert_eq!(r.look(Owner::Switch, ms(300)).map(|l| l.p), Some(0.5), "1000 ms played in 600");
    r.frame(ms(600));
    assert!(r.look(Owner::Switch, ms(600)).is_none());
    r.shown_continuous();
    assert_eq!(r.step(REFRESH), Some(crate::animset::clock::CALM_STEP));
}

/// A-2 off: red if a one-shot plays, focus or card miss their end picture at once, or the clock moves.
#[test]
fn off_shows_each_end_picture_at_once_and_holds_the_continuous_motion() {
    let mut r = runner(Motion::Off);
    assert_eq!(r.time(ms(5000)), 0.0, "every continuous shader at its picture at 0");
    for e in [Event::WindowOpen, Event::WindowClose, Event::WorkspaceSwitch] {
        assert_eq!(r.start(Owner::Window(1), e, at(), ms(0)), None, "{e:?}");
    }
    r.start(Owner::Focus, Event::Focus, at(), ms(0));
    assert_eq!(r.look(Owner::Focus, ms(0)).map(|l| (l.p, l.t)), Some((1.0, 0.0)), "focus at its end picture at once");
    r.start(Owner::Notice, Event::Notice, at(), ms(0));
    assert_eq!(r.look(Owner::Notice, ms(0)).map(|l| l.p), Some(1.0), "the card stands");
    r.notice_out(ms(10));
    assert!(r.look(Owner::Notice, ms(10)).is_none(), "and goes at once");
    r.start(Owner::Boot, Event::Boot, at(), ms(0));
    assert_eq!(r.look(Owner::Boot, ms(900)).map(|l| (l.p, l.t)), Some((0.0, 0.0)), "the start screen stands");
    r.boot_leave(ms(1000));
    assert!(r.look(Owner::Boot, ms(1000)).is_none(), "the desktop at once");
    r.shown_continuous();
    assert_eq!(r.step(REFRESH), None);
}

/// Spec §3 live change: red if a new set waits for a restart, or an event under way jumps into it.
#[test]
fn a_set_change_shows_on_the_next_frame_and_a_running_event_ends_in_its_old_set() {
    let mut r = runner(Motion::Medium);
    r.start(Owner::Switch, Event::WorkspaceSwitch, at(), ms(0));
    r.choose("absicht", Motion::Medium, ms(100));
    assert_eq!(r.current().map(|s| s.tag), Some(1), "absicht plays from now on");
    assert_eq!(r.time(ms(100)), 0.0, "its clock starts with it");
    assert_eq!(r.look(Owner::Switch, ms(200)).map(|l| l.set.tag), Some(2), "the switch under way stays licht's");
    r.start(Owner::Window(3), Event::WindowOpen, at(), ms(200));
    assert_eq!(r.look(Owner::Window(3), ms(200)).map(|l| l.set.tag), Some(1), "a new event is absicht's");
    r.choose("absicht", Motion::Medium, ms(300));
    assert_eq!(r.time(ms(300)), 0.2, "choosing it again changes nothing");
}

/// A-3: red if the start keeps the default's look after a late setting, or a leave under way changes set.
#[test]
fn the_start_screen_is_the_chosen_sets_even_when_the_setting_comes_late() {
    let mut r = runner(Motion::Medium);
    r.start(Owner::Boot, Event::Boot, at(), ms(0));
    r.choose("absicht", Motion::Medium, ms(300));
    assert_eq!(r.look(Owner::Boot, ms(400)).map(|l| l.set.tag), Some(1), "the boot goes on in absicht");
    r.choose("nothing", Motion::Medium, ms(500));
    assert!(r.look(Owner::Boot, ms(500)).is_none(), "no set, no start screen of one");
    let mut r = runner(Motion::Medium);
    r.start(Owner::Boot, Event::Boot, at(), ms(0));
    r.boot_leave(ms(100));
    r.choose("absicht", Motion::Medium, ms(200));
    assert_eq!(r.look(Owner::Boot, ms(200)).map(|l| l.set.tag), Some(2), "a leave under way ends in its own set");
}

/// Spec §3 (no fallback): red if another set stands in for a missing one, or it is said twice or never again.
#[test]
fn a_missing_chosen_set_is_said_once_plays_nothing_and_no_other_set_is_taken() {
    let mut r = Runner::default();
    let absicht = set("absicht", 1, 400);
    r.set_entries(vec![entry(&absicht, true)], ms(0));
    assert_eq!(r.chosen(), crate::animset::DEFAULT);
    assert!(r.current().is_none(), "licht is not there, and absicht is not taken in its place");
    assert_eq!(r.verdict(), Some(Verdict::Missing("licht".into())));
    assert_eq!(r.verdict(), None, "said once");
    assert_eq!(r.start(Owner::Switch, Event::WorkspaceSwitch, at(), ms(0)), None, "every event at its end picture");
    assert!(r.start_named("glitch", at(), ms(0)).is_err());
    r.choose("absicht", Motion::Medium, ms(10));
    assert_eq!(r.current().map(|s| s.id.as_str()), Some("absicht"), "until a valid one is chosen");
    assert_eq!(r.verdict(), None, "a valid set is said nothing of");
    r.choose("licht", Motion::Medium, ms(20));
    assert!(r.current().is_none());
    assert_eq!(r.verdict(), Some(Verdict::Missing("licht".into())), "chosen again: said again");
}

/// Spec §3 refusal: red if a refused set can play or preview, or the page loses the compiler's reason.
#[test]
fn a_refused_set_is_never_played_and_its_reason_is_kept() {
    let mut r = Runner::default();
    let licht = set("licht", 2, 400);
    r.set_entries(vec![entry(&set("absicht", 1, 400), false), entry(&licht, false)], ms(0));
    assert_eq!(r.to_compile().map(|s| s.id.clone()), Some("licht".into()), "the chosen set compiles first");
    assert_eq!(r.verdict(), None, "nothing said before its verdict");
    let why = "boot.frag (boot): 0:12(3): error: `x' undeclared".to_string();
    assert_eq!(r.compiled(2, Err(why.clone()), ms(0)), Err(("licht".into(), why.clone())));
    assert!(r.current().is_none());
    assert!(matches!(&r.entries()[1].state, State::Refused(w) if *w == why), "the page lists it with its reason");
    assert_eq!(r.verdict(), Some(Verdict::Refused { id: "licht".into(), name: "licht".into(), reason: why }));
    assert_eq!(r.to_compile().map(|s| s.id.clone()), Some("absicht".into()), "then the others");
    assert_eq!(r.compiled(1, Ok(()), ms(0)), Ok(()));
    assert!(r.current().is_none(), "absicht is offered, not taken");
    assert!(r.preview("licht", None, None, ms(0)).is_err(), "a refused set has no preview");
}

/// Spec §3: red if a new renderer (mode change, GPU reset) draws sets it did not compile, or keeps a failed one.
#[test]
fn the_sets_in_use_are_compiled_again_in_a_new_renderer_or_refused_then() {
    let mut r = runner(Motion::Medium);
    r.start(Owner::Switch, Event::WorkspaceSwitch, at(), ms(0));
    r.choose("absicht", Motion::Medium, ms(10));
    let tags: Vec<u64> = r.in_use().iter().map(|s| s.tag).collect();
    assert_eq!(tags, [1, 2], "the current set and the one the running switch ends in, once each");
    assert_eq!(r.compiled(1, Ok(()), ms(20)), Ok(()), "compiled again: still offered");
    assert_eq!(r.current().map(|s| s.tag), Some(1));
    assert!(r.compiled(1, Err("link failed".into()), ms(30)).is_err());
    assert!(r.current().is_none(), "a set that no longer compiles is refused");
}

/// Spec §3: red if a set refused in a new renderer still draws by a standing focus or a preview.
#[test]
fn a_set_refused_in_a_new_renderer_leaves_nothing_that_draws_with_it() {
    let mut r = runner(Motion::Medium);
    r.start(Owner::Focus, Event::Focus, at(), ms(0));
    r.frame(ms(500));
    r.preview("licht", None, None, ms(500)).expect("a preview of licht");
    assert!(r.in_use().iter().any(|s| s.tag == 2));
    assert!(r.compiled(2, Err("link failed".into()), ms(510)).is_err());
    assert!(r.in_use().iter().all(|s| s.tag != 2), "its standing focus and its preview ended: no compile per frame");
    assert!(r.look(Owner::Focus, ms(510)).is_none() && r.preview_look(ms(510)).is_none());
    assert!(r.compiled(2, Err("link failed".into()), ms(520)).is_err(), "a later word on it is never swallowed");
}

/// Spec §2/§3 idle-cheap: red if a standing focus or card changes u_t or T while it stands, or asks frames.
#[test]
fn a_standing_play_is_the_picture_of_the_moment_it_came_to_stand() {
    let mut r = runner(Motion::Medium);
    r.start(Owner::Focus, Event::Focus, at(), ms(0));
    r.start(Owner::Notice, Event::Notice, at(), ms(0));
    r.frame(ms(500));
    for o in [Owner::Focus, Owner::Notice] {
        let (a, b) = (r.look(o, ms(500)).expect("it stands"), r.look(o, ms(9000)).expect("it still stands"));
        assert_eq!((a.p, a.t, a.time), (1.0, 0.4, 0.4), "{o:?}: the picture at its way in's end");
        assert_eq!((b.p, b.t, b.time), (a.p, a.t, a.time), "{o:?}: no time runs on it");
        assert!(!a.paced(), "{o:?} paces no frames");
    }
    assert_eq!(r.step(REFRESH), None);
    r.start(Owner::Boot, Event::Boot, at(), ms(0));
    assert!(r.look(Owner::Boot, ms(10)).is_some_and(|l| l.paced()), "a boot still starting paces its frames");
}

/// A-2, spec 7.3: red if a Bewegung change makes T, the boot's u_t or a standing focus's picture jump.
#[test]
fn a_tempo_change_goes_on_from_where_the_clock_is() {
    let mut r = runner(Motion::Medium);
    r.start(Owner::Boot, Event::Boot, at(), ms(0));
    r.start(Owner::Focus, Event::Focus, at(), ms(0));
    r.frame(ms(500));
    let stood = |r: &Runner, now| r.look(Owner::Focus, ms(now)).map(|l| (l.p, l.t, l.time));
    assert_eq!(stood(&r, 4000), Some((1.0, 0.4, 0.4)), "the focus stands at the picture of 400 ms");
    assert_eq!(r.time(ms(4000)), 4.0);
    r.choose("licht", Motion::Calm, ms(4000));
    assert_eq!(r.time(ms(4000)), 4.0, "calm goes on from 4 s");
    assert_eq!(r.time(ms(6000)), 5.0, "at half speed");
    assert_eq!(r.look(Owner::Boot, ms(6000)).map(|l| l.t), Some(5.0), "the boot's u_t too");
    assert_eq!(stood(&r, 6000), Some((1.0, 0.4, 0.4)), "calm changes no standing picture");
    r.choose("licht", Motion::Off, ms(6000));
    assert_eq!((r.time(ms(6000)), r.time(ms(9000))), (5.0, 5.0), "off holds it where it is");
    assert_eq!(stood(&r, 9000), Some((1.0, 0.4, 0.4)), "nor does off");
    r.choose("licht", Motion::Medium, ms(9000));
    assert_eq!((r.time(ms(9000)), r.time(ms(10000))), (5.0, 6.0), "and medium goes on from there");
    assert_eq!(r.look(Owner::Boot, ms(10000)).map(|l| l.t), Some(6.0));
    assert_eq!(stood(&r, 10000), Some((1.0, 0.4, 0.4)), "nor medium again");
    r.choose("absicht", Motion::Medium, ms(10000));
    assert_eq!(r.time(ms(10000)), 0.0, "a new set starts its clock at 0");
    assert_eq!(stood(&r, 10000), Some((1.0, 0.4, 0.4)), "the focus goes on in the new set from its own picture");
}

/// Spec §3 cut: red if a new focus does not learn how far the cut one had come (u_prev_p), so its light pops.
#[test]
fn a_new_focus_goes_on_from_the_picture_it_cut() {
    let mut r = runner(Motion::Medium);
    r.start(Owner::Focus, Event::Focus, at(), ms(0));
    assert_eq!(r.look(Owner::Focus, ms(0)).map(|l| l.at.prev_p), Some(1.0), "it cut none");
    r.start(Owner::Focus, Event::Focus, at(), ms(100));
    assert_eq!(r.look(Owner::Focus, ms(100)).map(|l| l.at.prev_p), Some(0.25), "cut a quarter in");
    r.frame(ms(1000));
    r.start(Owner::Focus, Event::Focus, at(), ms(1000));
    assert_eq!(r.look(Owner::Focus, ms(1000)).map(|l| l.at.prev_p), Some(1.0), "cut one that stood");
}

/// Spec 7.4 notice: red if the card's way in or out runs off its length, or a standing card asks frames.
#[test]
fn a_notice_comes_in_stands_and_goes_out() {
    let mut r = runner(Motion::Medium);
    r.start(Owner::Notice, Event::Notice, at(), ms(0));
    assert_eq!(r.look(Owner::Notice, ms(200)).map(|l| l.p), Some(0.5));
    r.frame(ms(400));
    assert_eq!(r.look(Owner::Notice, ms(400)).map(|l| l.p), Some(1.0), "shown");
    assert_eq!(r.step(REFRESH), None, "a standing card asks for none: it is a still picture");
    r.notice_out(ms(1000));
    assert_eq!(r.look(Owner::Notice, ms(1100)).map(|l| l.p), Some(0.5), "200 ms out: halfway");
    r.frame(ms(1200));
    assert!(r.look(Owner::Notice, ms(1200)).is_none());
}

/// Spec §5: red if u_progress is not the boot's real one (NaN let through) or the leave reuses an old picture.
#[test]
fn the_boot_runs_with_its_progress_then_leaves_from_a_new_old_picture() {
    let mut r = runner(Motion::Medium);
    let first = r.start(Owner::Boot, Event::Boot, at(), ms(0)).expect("the boot plays");
    r.boot_progress(0.4);
    let l = r.look(Owner::Boot, ms(2000)).expect("still starting");
    assert_eq!((l.p, l.t, l.phase == Phase::Leave, r.progress()), (0.0, 2.0, false, 0.4));
    r.boot_progress(f32::NAN);
    assert_eq!(r.progress(), 0.0, "no progress is no number");
    r.frame(ms(3000));
    assert!(r.look(Owner::Boot, ms(3000)).is_some(), "it lasts as long as the start");
    r.boot_leave(ms(3000));
    let l = r.look(Owner::Boot, ms(3200)).expect("leaving");
    assert!(l.phase == Phase::Leave && l.serial != first && l.p == 0.5 && r.progress() == 1.0);
    r.frame(ms(3400));
    assert!(r.look(Owner::Boot, ms(3400)).is_none());
}

/// Spec 7.8 ctl fx: red if `hold` leaves a play moving or asking frames, `play` misses a variant, `stop` one.
#[test]
fn a_held_play_stands_and_ctl_plays_any_program_by_name() {
    let mut r = runner(Motion::Medium);
    assert!(r.start_named("glitch", at(), ms(0)).expect("a variant").is_some());
    assert!(r.start_named("shake", at(), ms(0)).is_err());
    r.hold(Some(0.25));
    r.frame(ms(5000));
    assert_eq!(r.look(Owner::Ctl, ms(5000)).map(|l| l.p), Some(0.25));
    assert_eq!(r.step(REFRESH), None, "a held picture asks for no frame");
    assert_eq!(r.report(), "ctl:glitch@0.25");
    r.stop();
    assert_eq!(r.report(), "none");
}

/// Spec 7.7: red if two previews play at once, one outlives its page, or an unknown program is accepted.
#[test]
fn one_preview_at_a_time_while_the_page_draws_it() {
    let mut r = runner(Motion::Medium);
    r.preview("absicht", None, None, ms(0)).expect("absicht previews");
    r.preview("licht", Some("boot"), None, ms(0)).expect("licht's boot previews");
    let l = r.preview_look(ms(100)).expect("the newest one plays");
    assert_eq!((l.set.id.as_str(), l.set.progs[l.prog].event), ("licht", Event::Boot));
    assert_eq!(r.step(REFRESH), Some(REFRESH));
    assert_eq!(r.step(REFRESH), None, "a frame that did not draw it ends it");
    assert!(r.preview_look(ms(200)).is_none());
    assert!(r.preview("licht", Some("shake"), None, ms(0)).is_err());
    r.preview("licht", Some("window-open"), None, ms(0)).expect("one event");
    assert!(r.preview_look(ms(100)).is_some());
    assert!(r.preview_look(ms(5000)).is_none(), "one event plays once");
}

/// A-2 off on the page: red if a preview at off moves, asks frames between turns, or never steps on.
#[test]
fn at_bewegung_aus_a_preview_asks_one_frame_per_turn_and_none_between() {
    let mut r = runner(Motion::Off);
    r.preview("licht", Some("window-open"), None, ms(0)).expect("one event");
    let l = r.preview_look(ms(100)).expect("its end picture");
    assert_eq!(l.p, 1.0, "the end picture at once");
    assert_eq!(r.step(REFRESH), Some(ms(400)), "one frame when its rest is over, none before");
    assert!(r.preview_look(ms(500)).is_none(), "then it is over");
    assert_eq!(r.step(REFRESH), None, "and asks for nothing more");
    // The loop steps from end picture to end picture, one frame per turn.
    r.preview("licht", None, None, ms(0)).expect("the loop");
    let first = r.preview_look(ms(0)).expect("its first event");
    assert_eq!(r.step(REFRESH), Some(ms(500)));
    let next = r.preview_look(ms(500)).expect("its next event");
    assert_eq!((first.set.progs[first.prog].event, next.set.progs[next.prog].event), (Event::WindowOpen, Event::WindowClose));
    assert_eq!(r.preview_event(ms(500)), Some(Event::WindowClose), "read without drawing");
}

/// Spec 7.7 loop: red if the loop skips an event or leaves the spec's order, or a one-event preview never ends.
#[test]
fn a_preview_loop_shows_every_event_of_the_set_in_turn() {
    let s = set("licht", 2, 400);
    let mut seen = Vec::new();
    let mut t = Duration::ZERO;
    let mut first_round = true;
    while first_round {
        let (p, _, round) = turn(&s, None, Motion::Medium, t).expect("a loop never ends");
        first_round = round < 16;
        if first_round && seen.last() != Some(&p) {
            seen.push(p);
        }
        t += ms(50);
    }
    let events: Vec<Event> = seen.iter().map(|p| s.progs[*p].event).collect();
    assert_eq!(events, Event::ALL, "every event once per round, in the spec's order, no variant");
    assert!(turn(&s, Some(0), Motion::Medium, Duration::from_secs(60)).is_none());
}
