//! The runner's clock under the three tempos of Bewegung (A-2) and its frame pacing (spec §3).

use std::time::Duration;

use super::clock::{CALM_MOST, CALM_STEP, length, progress, running, step};
use crate::theme::Motion;

fn ms(v: u64) -> Duration {
    Duration::from_millis(v)
}

/// A-2: red if calm lets a one-shot run past 600 ms, shortens a short one, or off plays one at all.
#[test]
fn medium_plays_as_it_is_calm_caps_a_one_shot_at_600_ms_off_has_none() {
    assert_eq!(length(450, Motion::Medium), ms(450));
    assert_eq!(length(1000, Motion::Medium), ms(1000));
    assert_eq!(length(450, Motion::Calm), ms(450), "short ones keep their length");
    assert_eq!(length(1000, Motion::Calm), CALM_MOST);
    assert_eq!(CALM_MOST, ms(600));
    assert_eq!(length(1000, Motion::Off), Duration::ZERO, "the end picture at once");
}

/// A-2: red if calm's continuous clock is not half speed, or off's does not stand at its picture at 0.
#[test]
fn the_continuous_clock_runs_at_half_speed_at_calm_and_stands_at_off() {
    let t = Duration::from_secs(10);
    assert_eq!(running(t, Motion::Medium), 10.0);
    assert_eq!(running(t, Motion::Calm), 5.0);
    assert_eq!(running(t, Motion::Off), 0.0);
}

/// Spec §3 (nothing waits for an event): red if a part outlives its length or a zero-length part plays a frame.
#[test]
fn a_part_runs_from_0_to_its_end_and_is_over_then() {
    assert_eq!(progress(ms(100), ms(400), ms(100)), Some(0.0));
    assert_eq!(progress(ms(100), ms(400), ms(300)), Some(0.5));
    assert_eq!(progress(ms(100), ms(400), ms(500)), None, "over at its length");
    assert_eq!(progress(ms(100), ms(400), ms(50)), Some(0.0), "a clock before its start stands at 0");
    assert_eq!(progress(ms(100), Duration::ZERO, ms(100)), None, "none at once");
}

/// Spec §3: red if motion asks frames faster than the output refreshes, at off, or with nothing moving.
#[test]
fn frames_come_at_most_at_the_refresh_and_never_for_nothing() {
    let refresh = ms(7);
    for m in [Motion::Medium, Motion::Calm, Motion::Off] {
        assert_eq!(step(false, false, m, refresh), None, "{m:?}: nothing moves, no frame");
        assert_eq!(step(true, false, m, refresh), Some(refresh), "{m:?}: a one-shot part gets every refresh");
    }
    assert_eq!(step(false, true, Motion::Medium, refresh), Some(refresh), "ambient at the refresh");
    assert_eq!(step(false, true, Motion::Calm, refresh), Some(CALM_STEP), "calm steps slower");
    assert_eq!(step(false, true, Motion::Off, refresh), None, "off holds it still");
    assert_eq!(step(false, true, Motion::Calm, ms(100)), Some(ms(100)), "never faster than the output shows");
}
