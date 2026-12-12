//! The runner's clock as pure functions of the time (A-2: `theme.motion` is one tempo for every set): how long a
//! one-shot part lasts, where it is, what the continuous clock says, and how soon the motion wants its next frame.
//! Nothing here draws, waits or touches the desktop's state: input never waits for an animation (spec §3).

use std::time::Duration;

use crate::theme::Motion;

/// At `calm` no one-shot part is longer (A-2).
pub const CALM_MOST: Duration = Duration::from_millis(600);
/// At `calm` the continuous motion steps this often (as before the sets: about 15 frames a second).
pub const CALM_STEP: Duration = Duration::from_millis(66);

/// A one-shot part of `ms` under the tempo: as it is at `medium`, capped at `calm`, none at `off` (its end picture
/// at once).
pub fn length(ms: u32, m: Motion) -> Duration {
    let d = Duration::from_millis(u64::from(ms));
    match m {
        Motion::Medium => d,
        Motion::Calm => d.min(CALM_MOST),
        Motion::Off => Duration::ZERO,
    }
}

/// The continuous clock `since` its start, in seconds under the tempo: real at `medium`, half at `calm`, standing at
/// 0 at `off` (every continuous shader's still picture is its picture at 0).
pub fn running(since: Duration, m: Motion) -> f32 {
    let s = since.as_secs_f64();
    (match m {
        Motion::Medium => s,
        Motion::Calm => s * 0.5,
        Motion::Off => 0.0,
    }) as f32
}

/// How far (0..1) a part of length `len` that began at `start` is at `now`; None once it is over (at once for none).
pub fn progress(start: Duration, len: Duration, now: Duration) -> Option<f32> {
    if len.is_zero() {
        return None;
    }
    let k = now.saturating_sub(start).as_secs_f64() / len.as_secs_f64();
    (k < 1.0).then_some(k as f32)
}

/// How soon the motion wants the next frame: every refresh while a one-shot part plays; while continuous motion is
/// on the screen, every refresh at `medium` and every `CALM_STEP` at `calm`; never at `off`, and never when nothing
/// moves (an idle desktop whose ambient is covered draws no frames).
pub fn step(playing: bool, continuous: bool, m: Motion, refresh: Duration) -> Option<Duration> {
    match () {
        _ if playing => Some(refresh),
        _ if !continuous => None,
        _ => match m {
            Motion::Medium => Some(refresh),
            Motion::Calm => Some(CALM_STEP.max(refresh)),
            Motion::Off => None,
        },
    }
}
