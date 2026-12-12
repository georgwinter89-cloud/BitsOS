//! Claude's ring (plan/spec/desktop.md §3, Details.dc.html "CLAUDE-RING · ZUSTÄNDE"): a dashed ring, a faint
//! outer ring and a core, per state. AS-1: what moves (the dash turning, listening's core breathing) is the animation
//! set's assistant event; the sprite here is the outer ring and, where no set draws the ring, the core at rest.

use crate::canvas::Canvas;
use crate::desk::Ring;
use crate::theme::{Theme, alpha};

/// Design v2's still ring per state in the mock-up's 48 px box (ring radius 17, outer 22): the dash's on and off
/// along the arc and the core's radius. The still look draws them where no animation set draws the ring
/// (`animset::parts::ring`); absicht's assistant.frag holds the same table, because a set is data and draws its own.
pub fn spec(r: Ring) -> (f32, f32, f32) {
    match r {
        Ring::Idle => (70.0, 37.0, 4.0),
        Ring::Listening => (106.0, 1.0, 7.0),
        Ring::Thinking => (20.0, 10.0, 4.0),
        Ring::Working => (50.0, 8.0, 6.0),
        Ring::Waiting => (106.0, 1.0, 5.0),
    }
}

/// The German line under the state (the mock-up's hints).
pub fn hint(r: Ring) -> &'static str {
    match r {
        Ring::Idle => "ruhig",
        Ring::Listening => "pulsiert mit der Stimme",
        Ring::Thinking => "dreht schnell",
        Ring::Working => "steuert ein Programm",
        Ring::Waiting => "leuchtet warm",
    }
}

/// Draws the ring's sprite centred at (cx, cy), `size` pixels across (the mock-up's box): the faint outer ring, and
/// the core at rest when `core` (where an animation set draws the ring, the dash and the core are the set's, and so
/// is listening's breath; elsewhere the dash is the still element `fx::plan::ring`).
pub fn draw(c: &mut Canvas, cx: f32, cy: f32, size: f32, r: Ring, core: bool, t: &Theme) {
    let k = size / 48.0;
    let colour = if r == Ring::Waiting { t.warm } else { t.claude };
    c.ring(cx, cy, 22.0 * k, k.max(1.0), alpha(colour, 0.3));
    if core {
        c.disc(cx, cy, spec(r).2 * k, alpha(colour, 0.8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A-4: red if the ring sprite still draws the moving dash, or drops its core where no set draws the ring.
    #[test]
    fn the_sprite_has_no_dash_and_its_core_only_where_no_set_draws_the_ring() {
        let t = crate::theme::test_theme();
        let mut c = Canvas::new(60, 60);
        draw(&mut c, 30.0, 30.0, 48.0, Ring::Idle, true, t);
        // On the dash's radius straight up the sprite has no ink: only the outer ring and the core.
        assert_eq!(c.pixel(30, 13) >> 24, 0, "no dash in the sprite");
        assert!(c.pixel(30, 30) >> 24 > 150, "the core stays");
        let mut c = Canvas::new(60, 60);
        draw(&mut c, 30.0, 30.0, 48.0, Ring::Idle, false, t);
        assert_eq!(c.pixel(30, 30) >> 24, 0, "a set that draws the ring draws its core");
        assert!(c.pixel(30, 8) >> 24 > 0, "the faint outer ring stays");
    }

    #[test]
    fn every_state_draws_ink_and_waiting_is_warm() {
        let t = crate::theme::test_theme();
        for r in Ring::ALL {
            let mut c = Canvas::new(60, 60);
            draw(&mut c, 30.0, 30.0, 48.0, r, true, t);
            assert!(c.pixel(30, 30) >> 24 > 150, "{r:?} has its core");
            assert!(!hint(r).is_empty() && !r.word().is_empty());
        }
        let mut c = Canvas::new(60, 60);
        draw(&mut c, 30.0, 30.0, 48.0, Ring::Waiting, true, t);
        let p = c.pixel(30, 30);
        assert!((p >> 16) & 255 > (p & 255), "warm: more red than blue");
    }
}
