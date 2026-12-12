//! The named curves a set's `curve` may say: how a one-shot event's `u_p` follows its time. The CSS ones keep their CSS
//! names; `rise` is the design's entry curve, `sweep` the circle wipe's (Wechsel.dc.html).

/// CSS cubic-bezier(x1, y1, x2, y2) at `x` (Newton on x(s), then y(s)).
pub fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let curve = |a: f32, b: f32, s: f32| {
        let r = 1.0 - s;
        3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
    };
    let slope = |a: f32, b: f32, s: f32| {
        let r = 1.0 - s;
        3.0 * r * r * a + 6.0 * r * s * (b - a) + 3.0 * s * s * (1.0 - b)
    };
    let mut s = x;
    for _ in 0..8 {
        let d = slope(x1, x2, s);
        if d.abs() < 1e-4 {
            break;
        }
        s = (s - (curve(x1, x2, s) - x) / d).clamp(0.0, 1.0);
    }
    curve(y1, y2, s)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Curve {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    OutCubic,
    InOutCubic,
    /// cubic-bezier(.2, .8, .2, 1): the design's entry curve.
    Rise,
    /// cubic-bezier(.7, 0, .2, 1): the circle wipe's.
    Sweep,
}

impl Curve {
    pub const ALL: [Curve; 9] = [
        Curve::Linear,
        Curve::Ease,
        Curve::EaseIn,
        Curve::EaseOut,
        Curve::EaseInOut,
        Curve::OutCubic,
        Curve::InOutCubic,
        Curve::Rise,
        Curve::Sweep,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Curve::Linear => "linear",
            Curve::Ease => "ease",
            Curve::EaseIn => "ease-in",
            Curve::EaseOut => "ease-out",
            Curve::EaseInOut => "ease-in-out",
            Curve::OutCubic => "out-cubic",
            Curve::InOutCubic => "in-out-cubic",
            Curve::Rise => "rise",
            Curve::Sweep => "sweep",
        }
    }

    pub fn from_name(s: &str) -> Option<Curve> {
        Curve::ALL.into_iter().find(|c| c.name() == s)
    }

    /// The curve at `x` (0..1): 0 at 0, 1 at 1.
    pub fn at(self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        match self {
            Curve::Linear => x,
            Curve::Ease => bezier(0.25, 0.1, 0.25, 1.0, x),
            Curve::EaseIn => bezier(0.42, 0.0, 1.0, 1.0, x),
            Curve::EaseOut => bezier(0.0, 0.0, 0.58, 1.0, x),
            Curve::EaseInOut => bezier(0.42, 0.0, 0.58, 1.0, x),
            Curve::OutCubic => 1.0 - (1.0 - x).powi(3),
            Curve::InOutCubic => {
                if x < 0.5 {
                    4.0 * x * x * x
                } else {
                    1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
                }
            }
            Curve::Rise => bezier(0.2, 0.8, 0.2, 1.0, x),
            Curve::Sweep => bezier(0.7, 0.0, 0.2, 1.0, x),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// set.json `curve`: red if a curve misses 0 at its start or 1 at its end (a jump), or loses its name.
    #[test]
    fn every_curve_starts_at_0_ends_at_1_and_has_its_name() {
        for c in Curve::ALL {
            assert!(c.at(0.0).abs() < 1e-3, "{}", c.name());
            assert!((c.at(1.0) - 1.0).abs() < 1e-3, "{}", c.name());
            assert_eq!(Curve::from_name(c.name()), Some(c));
        }
        assert!((Curve::EaseInOut.at(0.5) - 0.5).abs() < 1e-3, "ease-in-out is symmetric");
        assert!(Curve::Rise.at(0.5) > 0.9, "the entry curve is nearly there halfway");
        assert!(Curve::Sweep.at(0.3) < 0.2, "the wipe starts slowly");
        assert_eq!(Curve::from_name("bounce"), None);
    }
}
