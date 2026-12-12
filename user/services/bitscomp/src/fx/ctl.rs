//! `ctl fx`: what the effects and the animation set do, and the hooks the desk's measuring round drives.
//!
//! fx                         one line: renderer, tempo, the set, its plays, what the renderer did so far
//! fx sets                    the installed sets, one per line: id, verdict, name, the reason of a refused one
//! fx freeze SECONDS|off      the continuous clock (ambient, assistant) stands at this time, no frame is asked for it
//! fx wait MS|off             cuts the renderer's wait for a frame's GPU work (a test's late frames; never longer)
//! fx play NAME [K]           a program of the set that plays (an event's or a variant's, e.g. workspace-switch,
//!                            glitch) on the focused window and the whole screen; with K (0..1) it stands there
//! fx hold K|off              every play stands at this progress, or goes on
//! fx stop                    ends every play
//! fx preview ID [NAME] X Y W H   the settings page's preview of a set (or one of its programs) in a card over
//!                            everything, the card the set's whole output; fx preview stop ends it
//!
//! Words come from the control socket: `parse` refuses what would not be a number on the clocks or a name a set may
//! have, before any of it reaches the runner.

use std::sync::atomic::Ordering;

use super::GPU_WAIT_CUT_MS;
use crate::animset::manifest::id_ok;
use crate::animset::runner::State;
use crate::render::Composer;
use crate::state::App;
use crate::theme::Motion;

/// The latest time `fx freeze` takes: past it the clocks' f32 arithmetic has no seconds left.
const FREEZE_MOST: f64 = 1e6;

/// A command of `ctl fx`, checked.
#[derive(Debug, PartialEq)]
enum Cmd {
    Report,
    Sets,
    Freeze(Option<f64>),
    Wait(Option<u64>),
    Play { name: String, hold: Option<f32> },
    Hold(Option<f32>),
    Stop,
    Preview { id: String, what: Option<String>, area: [i32; 4] },
    PreviewStop,
}

/// A progress: a finite number, 0..1 at most (NaN and the infinities are no progress).
fn progress(word: &str) -> Option<f32> {
    word.parse::<f32>().ok().filter(|k| k.is_finite()).map(|k| k.clamp(0.0, 1.0))
}

/// Four words as a rectangle with a size, all of it on a screen `sw` x `sh`.
fn rect(words: &[&str], (sw, sh): (i32, i32)) -> Option<[i32; 4]> {
    let v: Vec<i32> = words.iter().map(|w| w.parse().ok()).collect::<Option<_>>()?;
    let &[x, y, w, h] = v.as_slice() else { return None };
    let fits =
        x >= 0 && y >= 0 && w >= 1 && h >= 1 && x as i64 + w as i64 <= sw as i64 && y as i64 + h as i64 <= sh as i64;
    fits.then_some([x, y, w, h])
}

fn preview(words: &[&str], screen: (i32, i32)) -> Result<Cmd, String> {
    let usage = "fx preview ID [NAME] X Y W H (the card on the screen) | fx preview stop";
    match words.get(2..).unwrap_or_default() {
        ["stop"] => Ok(Cmd::PreviewStop),
        [id, r @ ..] if id_ok(id) && r.len() == 4 => {
            Ok(Cmd::Preview { id: id.to_string(), what: None, area: rect(r, screen).ok_or(usage)? })
        }
        [id, what, r @ ..] if id_ok(id) && id_ok(what) && r.len() == 4 => {
            Ok(Cmd::Preview { id: id.to_string(), what: Some(what.to_string()), area: rect(r, screen).ok_or(usage)? })
        }
        _ => Err(usage.into()),
    }
}

fn parse(words: &[&str], screen: (i32, i32)) -> Result<Cmd, String> {
    match words.get(1).copied() {
        None => Ok(Cmd::Report),
        Some("sets") if words.len() == 2 => Ok(Cmd::Sets),
        Some("freeze") => match words.get(2).copied() {
            Some("off") => Ok(Cmd::Freeze(None)),
            Some(v) => {
                let t = v.parse::<f64>().ok().filter(|t| (0.0..=FREEZE_MOST).contains(t));
                Ok(Cmd::Freeze(Some(t.ok_or("fx freeze SECONDS|off")?)))
            }
            None => Err("fx freeze SECONDS|off".into()),
        },
        Some("wait") => match words.get(2).copied() {
            Some("off") => Ok(Cmd::Wait(None)),
            Some(v) => Ok(Cmd::Wait(Some(v.parse().map_err(|_| "fx wait MS|off")?))),
            None => Err("fx wait MS|off".into()),
        },
        Some("play") => {
            let usage = "fx play NAME [K]: an event's or a variant's name, K a number 0..1";
            let name = words.get(2).copied().filter(|n| id_ok(n)).ok_or(usage)?;
            let hold = match words.get(3..) {
                Some([]) | None => None,
                Some([k]) => Some(progress(k).ok_or(usage)?),
                Some(_) => return Err(usage.into()),
            };
            Ok(Cmd::Play { name: name.to_string(), hold })
        }
        Some("hold") => match words.get(2).copied() {
            Some("off") => Ok(Cmd::Hold(None)),
            Some(v) => Ok(Cmd::Hold(Some(progress(v).ok_or("fx hold K|off")?))),
            None => Err("fx hold K|off".into()),
        },
        Some("stop") => Ok(Cmd::Stop),
        Some("preview") => preview(words, screen),
        Some(o) => Err(format!("fx {o}: see the list at the top of fx/ctl.rs")),
    }
}

pub fn execute(app: &mut App, comp: &dyn Composer, words: &[&str]) -> Result<String, String> {
    match parse(words, crate::chrome_render::wallpaper::output_px(app))? {
        Cmd::Report => return Ok(report(app, comp)),
        Cmd::Sets => return Ok(sets(app)),
        Cmd::Freeze(t) => app.sets.frozen = t,
        Cmd::Wait(ms) => GPU_WAIT_CUT_MS.store(ms.unwrap_or(u64::MAX), Ordering::Relaxed),
        Cmd::Play { name, hold } => return app.anim_play(&name, hold),
        Cmd::Hold(k) => app.sets.hold(k),
        Cmd::Stop => app.sets.stop(),
        Cmd::Preview { id, what, area } => app.anim_preview(&id, what.as_deref(), Some(area))?,
        Cmd::PreviewStop => app.anim_preview_stop(),
    }
    app.needs_frame = true;
    Ok("ok".to_string())
}

fn sets(app: &App) -> String {
    let mut out = String::new();
    for e in app.sets.entries() {
        let why = match &e.state {
            State::Refused(r) => format!(" reason={}", svcevents::q(crate::animset::first_line(r))),
            _ => String::new(),
        };
        out.push_str(&format!(
            "set {} {} name={} name_en={}{why}\n",
            e.id,
            e.state.word(),
            svcevents::q(&e.name_de),
            svcevents::q(&e.name_en)
        ));
    }
    if out.is_empty() {
        out.push_str(&format!("no sets in {}\n", crate::animset::DIR));
    }
    out
}

fn report(app: &App, comp: &dyn Composer) -> String {
    format!(
        "fx renderer={} motion={} moving={} elements={} {} frozen={} {}",
        comp.renderer(),
        match app.theme.motion {
            Motion::Medium => "medium",
            Motion::Calm => "calm",
            Motion::Off => "off",
        },
        // A step that came due waits as `needs_frame` for its grid point (a frame longer than a refresh).
        u8::from(app.fx.due().is_some() || app.needs_frame),
        app.fx.elements,
        app.anim_report(),
        app.sets.frozen.map_or("off".to_string(), |v| v.to_string()),
        comp.fx_report(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (i32, i32) = (2560, 1440);

    fn cmd(line: &str) -> Result<Cmd, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        parse(&words, SCREEN)
    }

    #[test]
    fn what_the_tests_and_the_measuring_round_send_is_understood() {
        assert_eq!(cmd("fx"), Ok(Cmd::Report));
        assert_eq!(cmd("fx sets"), Ok(Cmd::Sets));
        assert_eq!(cmd("fx freeze 4.5"), Ok(Cmd::Freeze(Some(4.5))));
        assert_eq!(cmd("fx freeze 0"), Ok(Cmd::Freeze(Some(0.0))));
        assert_eq!(cmd("fx freeze off"), Ok(Cmd::Freeze(None)));
        assert_eq!(cmd("fx wait 0"), Ok(Cmd::Wait(Some(0))));
        assert_eq!(cmd("fx wait off"), Ok(Cmd::Wait(None)));
        assert_eq!(cmd("fx hold 0.35"), Ok(Cmd::Hold(Some(0.35))));
        assert_eq!(cmd("fx hold 7"), Ok(Cmd::Hold(Some(1.0))));
        assert_eq!(cmd("fx play workspace-switch"), Ok(Cmd::Play { name: "workspace-switch".into(), hold: None }));
        assert_eq!(cmd("fx play glitch 0.3"), Ok(Cmd::Play { name: "glitch".into(), hold: Some(0.3) }));
        assert_eq!(cmd("fx stop"), Ok(Cmd::Stop));
        assert_eq!(
            cmd("fx preview absicht 100 100 640 360"),
            Ok(Cmd::Preview { id: "absicht".into(), what: None, area: [100, 100, 640, 360] })
        );
        let one = Cmd::Preview { id: "licht".into(), what: Some("boot".into()), area: [0, 0, 2560, 1440] };
        assert_eq!(cmd("fx preview licht boot 0 0 2560 1440"), Ok(one));
        assert_eq!(cmd("fx preview stop"), Ok(Cmd::PreviewStop));
    }

    /// `ctl fx` input: red if a rect that fits the screen is dropped, or one with a word too few or many is taken.
    #[test]
    fn every_rectangle_the_parser_lets_through_stays_on_the_screen() {
        let (sw, sh) = SCREEN;
        for r in [[0, 0, 1, 1], [0, 0, sw, sh], [sw - 1, sh - 1, 1, 1]] {
            let words: Vec<String> = r.iter().map(|v| v.to_string()).collect();
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            assert_eq!(rect(&words, SCREEN), Some(r));
        }
        assert_eq!(rect(&["0", "0", "1"], SCREEN), None);
        assert_eq!(rect(&["0", "0", "1", "1", "1"], SCREEN), None);
    }

    #[test]
    fn no_word_from_the_socket_gets_past_the_parser_unchecked() {
        for line in [
            "fx nonsense",
            "fx software on",
            "fx sets now",
            "fx freeze",
            "fx freeze NaN",
            "fx freeze inf",
            "fx freeze -inf",
            "fx freeze -1",
            "fx freeze 1e308",
            "fx freeze soon",
            "fx wait",
            "fx wait -1",
            "fx wait NaN",
            "fx wait 1.5",
            "fx hold",
            "fx hold NaN",
            "fx hold inf",
            "fx hold -inf",
            "fx hold 1e999",
            "fx hold x",
            "fx play",
            "fx play Glitch",
            "fx play ../wipe",
            "fx play wipe.frag",
            "fx play a-name-that-is-longer-than-thirty-two",
            "fx play wipe NaN",
            "fx play wipe inf",
            "fx play wipe x",
            "fx play wipe 0.5 0.5",
            "fx preview",
            "fx preview absicht",
            "fx preview absicht 0 0 10",
            "fx preview absicht 0 0 0 10",
            "fx preview absicht -1 0 10 10",
            "fx preview absicht 0 0 2561 10",
            "fx preview absicht 2147483647 0 2147483647 10",
            "fx preview ../x 0 0 10 10",
            "fx preview absicht Boot 0 0 10 10",
            "fx preview absicht boot 0 0 10 10 10",
            "fx preview stop now",
        ] {
            let got = cmd(line);
            assert!(got.is_err(), "{line:?} should be refused, got {got:?}");
        }
    }
}
