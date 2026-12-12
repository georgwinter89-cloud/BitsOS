//! AS-3 in the app: the row of `desktop.animset` in the card "Animationen" beside Bewegung, what a card's parts do
//! (the choice is a change to settingsd, a preview the runner's one preview), the chosen set's loop on its own, the
//! preview's data in its card, the preview ending when its card goes, the agents' list of the cards, and settingsd's
//! list of the sets: sent once every verdict is final, again only when it changed or settingsd was lost. The parts
//! are acted on as the page's own handler does; no click is imitated through input.

use std::sync::mpsc::Receiver;
use std::time::Instant;

use smithay::reexports::wayland_server::Display;

use super::*;
use crate::animset::runner::{Entry, State};
use crate::animset::test_set;
use crate::page_app::PageState;
use crate::page_schema::{Spec, Ty, builtin, model};
use crate::settings_write::Writer;

const PID: u32 = 7;
type Queue = Receiver<(u32, Req, Instant, bool)>;

fn entry(id: &str, tag: u64, ready: bool) -> Entry {
    let mut e = test_set::entry(&test_set::set(id, tag, 400), ready);
    e.name_de = format!("Set {id}");
    e
}

fn refused(id: &str) -> Entry {
    Entry { id: id.into(), name_de: String::new(), name_en: String::new(), state: State::Refused("boot.frag (boot): 0:4: syntax error".into()) }
}

/// An app with the page's built-in keys, `entries` installed (folder read), `licht` chosen, and a settings page on
/// the tab Aussehen.
fn app(entries: Vec<Entry>) -> (Display<App>, App, Queue) {
    let d = Display::<App>::new().expect("display");
    let mut app = App::new(d.handle(), "as3-test".into(), (2560, 1440));
    let (w, rx) = Writer::for_test();
    app.settings_writer = Some(w);
    let mut specs = builtin();
    // settingsd's key (its cards come from the installed sets, not from its choices).
    let ty = Ty::Choice(vec!["licht".into(), "absicht".into()]);
    specs.push(Spec { key: KEY_ROW.into(), ty, default: Some("licht".into()), de: "Animations-Set: wie sich der Bildschirm bewegt".into(), ..specs[0].clone() });
    app.settings_live = true;
    app.setting_keys = specs.iter().map(|s| (s.key.clone(), String::new())).collect();
    app.page_model_set(model(&specs));
    app.sets.seen.scanned = true;
    app.sets.set_entries(entries, crate::pacer::now());
    app.anim_apply();
    app.pages.by_pid.insert(PID, PageState::new("einstellungen/aussehen"));
    app.page_view_refresh(PID);
    (d, app, rx)
}

const CONTENT: Rect = Rect { x: 0, y: 0, w: 2000, h: 1400 };

fn sent(rx: &Queue) -> Vec<Req> {
    rx.try_iter().map(|(_, r, _, _)| r).collect()
}

/// The row of the sets on the page now, and its cards.
fn row(app: &App) -> (usize, Sets) {
    let rows = &app.pages.by_pid[&PID].shown.model.rows;
    let r = rows.iter().position(|x| x.key == KEY_ROW).expect("the sets' row");
    match &rows[r].kind {
        Kind::Sets(s) => (r, s.clone()),
        other => panic!("{other:?}"),
    }
}

const KEY_ROW: &str = page_anim::KEY;

fn choices(r: &Req) -> Vec<String> {
    let Req::Choices(j) = r else { panic!("{r:?}") };
    j.get("choices").and_then(Json::as_array).unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

/// AS-3 page: red if the card Animationen loses the set row before Bewegung, or search cannot find it by name.
#[test]
fn the_sets_stand_in_their_card_beside_bewegung() {
    let (_d, app, _rx) = app(vec![entry("licht", 1, true), refused("neon")]);
    let v = &app.pages.by_pid[&PID].shown;
    let sections: Vec<(String, Vec<&str>)> = v
        .model
        .sections
        .iter()
        .filter_map(|s| match s {
            crate::page::Section::Rows(n, r) => Some((n.clone(), v.model.rows[r.clone()].iter().map(|x| x.key.as_str()).collect())),
            _ => None,
        })
        .collect();
    let anim = sections.iter().find(|(n, _)| n == "Animationen").expect("the card Animationen");
    assert_eq!(anim.1, [KEY_ROW, "theme.motion"], "the set first, then its tempo");
    let (r, s) = row(&app);
    assert_eq!(v.model.rows[r].label, "Animations-Set");
    assert!(v.model.rows[r].stack);
    assert_eq!(s.cards.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["licht", "neon"]);
    assert!(!s.still);
    // The search finds the row by a set's name.
    let mut a = app;
    a.pages.by_pid.get_mut(&PID).unwrap().query = "Set licht".into();
    a.page_view_refresh(PID);
    assert!(a.pages.by_pid[&PID].shown.model.rows.iter().any(|x| x.key == KEY_ROW));
}

/// A-2 on the page: red if the page at Bewegung aus does not say its previews show only end pictures.
#[test]
fn bewegung_aus_says_the_preview_shows_end_pictures() {
    let (_d, mut app, _rx) = app(vec![entry("licht", 1, true)]);
    app.settings_msg(crate::settings::Msg::Changed("theme.motion".into(), Some("off".into())));
    assert!(row(&app).1.still);
}

/// AS-3: red if Wählen does not send settingsd the set, or a refused or already chosen card can be chosen.
#[test]
fn the_choice_is_a_change_to_settingsd_and_a_refused_set_has_none() {
    let (_d, mut app, rx) = app(vec![entry("licht", 1, true), entry("absicht", 2, true), refused("neon")]);
    let (r, _) = row(&app);
    let lay = app.page_layout(PID, CONTENT).unwrap();
    let mine: Vec<Part> = lay.parts.iter().map(|(p, _)| *p).filter(|p| matches!(p, Part::SetPick(..) | Part::SetLoop(..) | Part::SetPlay(..))).collect();
    assert!(mine.contains(&Part::SetPick(r, 1)) && !mine.contains(&Part::SetPick(r, 0)), "{mine:?}");
    assert!(!mine.iter().any(|p| matches!(p, Part::SetPick(_, 2) | Part::SetLoop(_, 2) | Part::SetPlay(_, 2, _))), "the refused card offers nothing");
    app.page_act(PID, Part::SetPick(r, 1));
    assert_eq!(sent(&rx), [Req::set(KEY_ROW, Json::str("absicht"))]);
}

/// Spec 7.7: red if two previews play, the element leaves its card, or a preview runs on after its tab goes.
#[test]
fn one_preview_plays_and_it_ends_when_its_card_goes() {
    let (_d, mut app, _rx) = app(vec![entry("licht", 1, true), entry("absicht", 2, true)]);
    let (r, _) = row(&app);
    app.page_act(PID, Part::SetLoop(r, 0));
    assert_eq!(app.anim_page.playing, Some(Playing { pid: PID, id: "licht".into(), what: None, started: false }));
    assert_eq!(row(&app).1.cards[0].playing, Some(None));
    assert!(app.anim_preview_element([0, 0, 320, 180]).is_none(), "asked for: the runner starts it at the page's next frame");
    let e = app.page_anim_element(PID, CONTENT).expect("drawn in its card");
    assert!(app.anim_page.playing.as_ref().is_some_and(|p| p.started));
    let lay = app.page_layout(PID, CONTENT).unwrap();
    let pic = lay.part(Part::SetLoop(r, 0)).unwrap();
    let [x, y, w, h] = crate::animset::app::px(&app, pic);
    assert_eq!((e.rect.loc.x, e.rect.loc.y, e.rect.size.w, e.rect.size.h), (x, y, w, h), "the element is the card's picture");
    // A second preview replaces the first: one plays.
    app.page_act(PID, Part::SetPlay(r, 1, 8));
    let (_, s) = row(&app);
    assert_eq!((s.cards[0].playing, s.cards[1].playing), (None, Some(Some(8))));
    assert_eq!(app.anim_page.playing.as_ref().and_then(|p| p.what.clone()).as_deref(), Some("glitch"));
    assert!(app.page_anim_element(PID, CONTENT).is_some());
    // The same button again stops it.
    app.page_act(PID, Part::SetPlay(r, 1, 8));
    assert_eq!(app.anim_page.playing, None);
    assert!(app.anim_preview_element([0, 0, 320, 180]).is_none(), "the runner's preview ended");
    // Another tab: the card is not shown, so its preview ends at the page's next frame.
    app.page_act(PID, Part::SetLoop(r, 1));
    assert!(app.page_anim_element(PID, CONTENT).is_some());
    app.page_act(PID, Part::Tab(1));
    assert!(app.page_anim_element(PID, CONTENT).is_none());
    assert_eq!(app.anim_page.playing, None);
    assert!(app.anim_preview_element([0, 0, 320, 180]).is_none());
    // A dialog over the page ends it too.
    app.page_act(PID, Part::Tab(0));
    app.page_act(PID, Part::SetLoop(r, 0));
    assert!(app.page_anim_element(PID, CONTENT).is_some());
    app.pages.by_pid.get_mut(&PID).unwrap().confirm = Some(crate::page_confirm::plain("?".into(), vec![], "OK"));
    assert!(app.page_anim_element(PID, CONTENT).is_none());
    assert_eq!(app.anim_page.playing, None);
    // `ctl fx preview` takes the one preview: the page lets go of it.
    app.pages.by_pid.get_mut(&PID).unwrap().confirm = None;
    app.page_act(PID, Part::SetLoop(r, 0));
    assert!(app.page_anim_element(PID, CONTENT).is_some());
    app.anim_preview("absicht", None, Some([0, 0, 320, 180])).unwrap();
    assert!(app.page_anim_element(PID, CONTENT).is_none());
    assert_eq!(app.anim_page.playing, None);
    assert!(app.sets.preview_area().is_some(), "the desk's preview plays on");
}

/// Spec 7.7, §3: red if a closed settings page leaves its preview running and asking frames for nothing.
#[test]
fn a_page_that_closed_lets_go_of_its_preview() {
    let (_d, mut app, _rx) = app(vec![entry("licht", 1, true)]);
    let (r, _) = row(&app);
    app.page_act(PID, Part::SetLoop(r, 0));
    app.pages.by_pid.remove(&PID);
    app.anim_page_follow();
    assert_eq!(app.anim_page.playing, None);
}

/// AS-3: red if settingsd hears the list before every verdict, the same list twice, or none after it is back.
#[test]
fn settingsd_gets_the_list_once_per_state_and_again_after_it_was_lost() {
    let (_d, mut app, rx) = app(vec![entry("licht", 1, true), entry("absicht", 2, false)]);
    app.settings_live = false;
    app.anim_page_follow();
    assert!(sent(&rx).is_empty(), "settingsd has not answered yet");
    app.settings_live = true;
    app.anim_page_follow();
    assert!(sent(&rx).is_empty(), "absicht is still being checked");
    let now = crate::pacer::now();
    assert_eq!(app.sets.compiled(2, Ok(()), now), Ok(()));
    app.anim_page_follow();
    let s = sent(&rx);
    assert_eq!(s.len(), 1);
    assert_eq!(choices(&s[0]), ["licht", "absicht"]);
    app.anim_page_follow();
    assert!(sent(&rx).is_empty(), "unchanged: not sent again");
    // A set refused later (a new renderer could not compile it): the list follows.
    assert!(app.sets.compiled(2, Err("wipe.frag: 0:1: error".into()), now).is_err());
    app.anim_page_follow();
    let s = sent(&rx);
    assert_eq!(s.len(), 1);
    assert_eq!(choices(&s[0]), ["licht"]);
    // settingsd lost and back: it hears the list again.
    app.settings_msg(crate::settings::Msg::Lost);
    app.anim_page_follow();
    assert!(sent(&rx).is_empty());
    app.settings_live = true;
    app.anim_page_follow();
    assert_eq!(sent(&rx).len(), 1);
    // Its refusal is said once, in the journal, and not sent again every frame.
    let journal = crate::report::tests::capture();
    app.page_done(crate::settings_write::Done { pid: LIST_PID, ok: false, key: Some(KEY_ROW.into()), text: "Abgelehnt".into(), ask: None });
    app.anim_page_follow();
    assert!(sent(&rx).is_empty());
    let lines = crate::report::tests::lines(&journal);
    assert!(lines.iter().any(|l| l.starts_with("bitscomp animset.list_refused reason=") && l.contains("Abgelehnt")), "{lines:?}");
}

/// AS-3: red if the chosen set's loop does not start with its card, restarts after a stop, or plays at off.
#[test]
fn the_chosen_sets_loop_plays_on_its_own_while_its_card_is_shown() {
    let (_d, mut app, _rx) = app(vec![entry("licht", 1, true), entry("absicht", 2, true)]);
    let (r, _) = row(&app);
    assert!(app.page_anim_element(PID, CONTENT).is_none(), "asked for at this frame");
    assert_eq!(app.anim_page.playing, Some(Playing { pid: PID, id: "licht".into(), what: None, started: false }));
    assert!(app.needs_frame, "its start gets the next frame");
    assert!(app.page_anim_element(PID, CONTENT).is_some(), "and plays from the next one");
    assert_eq!(row(&app).1.cards[0].playing, Some(None));
    // A click on another card moves the one preview there.
    app.page_act(PID, Part::SetLoop(r, 1));
    assert!(app.page_anim_element(PID, CONTENT).is_some());
    assert_eq!(app.anim_page.playing.as_ref().map(|p| p.id.as_str()), Some("absicht"));
    // Stopped by Georg: the page stays still while the card is shown.
    app.page_act(PID, Part::SetLoop(r, 1));
    assert_eq!(app.anim_page.playing, None);
    assert!(app.page_anim_element(PID, CONTENT).is_none());
    assert_eq!(app.anim_page.playing, None, "no loop starts again on its own");
    // Out of view and back: the chosen set's loop comes again.
    app.page_act(PID, Part::Tab(1));
    assert!(app.page_anim_element(PID, CONTENT).is_none());
    app.page_act(PID, Part::Tab(0));
    assert!(app.page_anim_element(PID, CONTENT).is_none());
    assert_eq!(app.anim_page.playing.as_ref().map(|p| p.id.as_str()), Some("licht"));
    // Not at Bewegung aus, and not for a chosen set that is not usable.
    app.page_anim_stop();
    app.anim_page.quiet = None;
    app.settings_msg(crate::settings::Msg::Changed("theme.motion".into(), Some("off".into())));
    assert!(app.page_anim_element(PID, CONTENT).is_none());
    assert_eq!(app.anim_page.playing, None, "Bewegung aus: nothing plays on its own");
    let (_d2, mut neon, _rx2) = self::app(vec![entry("licht", 1, true), refused("neon")]);
    neon.settings_msg(crate::settings::Msg::Changed(KEY_ROW.into(), Some("neon".into())));
    assert_eq!(neon.sets.chosen(), "neon");
    assert!(neon.page_anim_element(PID, CONTENT).is_none());
    assert_eq!(neon.anim_page.playing, None, "a refused chosen set has no loop");
}

/// Spec 7.7: red if a card's preview takes the whole card as its window, or sizes by the screen, not the card.
#[test]
fn the_preview_in_its_card_is_the_set_small_with_the_window_box_as_its_window() {
    let (_d, mut app, _rx) = app(vec![entry("licht", 1, true), entry("absicht", 2, true)]);
    let (r, s) = row(&app);
    let o = s.cards[1].progs.iter().position(|(n, _)| n == "window-open").expect("its window-open");
    app.page_act(PID, Part::SetPlay(r, 1, o));
    let e = app.page_anim_element(PID, CONTENT).expect("drawn in its card");
    let crate::fx::Kind::Set(d) = &e.kind else { panic!("{:?}", e.kind) };
    let [x, y, w, h] = [e.rect.loc.x, e.rect.loc.y, e.rect.size.w, e.rect.size.h];
    let (_, out_h) = crate::chrome_render::wallpaper::output_px(&app);
    let small = h as f32 / out_h as f32;
    assert!((d.u.scale - app.theme.board as f32 * small).abs() < 1e-4, "board sizes scaled with the card: {}", d.u.scale);
    let win = |v: f32, o: i32| (o as f32 + v).round() as i32;
    let box_ = [win(0.22 * w as f32, x), win(0.22 * h as f32, y), (0.56 * w as f32).round() as i32, (0.56 * h as f32).round() as i32];
    match d.tex[0] {
        crate::animset::draw::Tex::Cut { rect, .. } => assert_eq!(rect, box_, "u_win is the window box, not the card"),
        other => panic!("u_win: {other:?}"),
    }
    assert!(row(&app).1.cards[1].window_out, "the card leaves its stand-in window out while the set draws it");
}

/// Agent desktop: red if an agent cannot see or press a card's choice, loop or programs, or sees a broken one usable.
#[test]
fn agents_see_each_card_with_what_it_offers() {
    let (_d, mut app, _rx) = app(vec![entry("licht", 1, true), entry("absicht", 2, true), refused("neon")]);
    let (r, _) = row(&app);
    app.page_act(PID, Part::SetLoop(r, 1));
    let lay = app.page_layout(PID, CONTENT).unwrap();
    let rows = app.pages.by_pid[&PID].shown.model.rows.clone();
    let e = app.ui_row(&lay, r, &rows[r], "licht", &|_| None, false);
    let ids: Vec<&str> = e.children.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["set:licht", "set:absicht", "set:neon"]);
    assert!(e.children.iter().all(|c| c.role == Role::Item));
    let kids = |c: &Element| c.children.iter().map(|k| k.id.clone()).collect::<Vec<_>>();
    let (licht, absicht, neon) = (&e.children[0], &e.children[1], &e.children[2]);
    assert!(licht.has(uilist::State::Selected) && !licht.has(uilist::State::Disabled));
    assert!(!kids(licht).contains(&"pick".to_string()), "the chosen set is not offered again");
    let (_, s) = row(&app);
    let mut want = vec!["pick".to_string(), "loop".to_string()];
    want.extend(s.cards[1].progs.iter().map(|(n, _)| format!("play:{n}")));
    assert_eq!(kids(absicht), want, "its choice, its loop, each program in order");
    assert!(absicht.children[0].actions.contains(&Action::Choose) && absicht.children[0].actions.contains(&Action::Press));
    assert!(absicht.children[1].has(uilist::State::Checked), "its loop plays");
    assert!(absicht.children[2..].iter().all(|k| k.actions == [Action::Press] && !k.has(uilist::State::Checked)));
    assert!(neon.has(uilist::State::Disabled) && neon.children.is_empty(), "a refused set offers nothing");
    assert_eq!(neon.value.as_deref(), Some("Kaputt und nicht benutzbar: boot.frag (boot): 0:4: syntax error"));
}
