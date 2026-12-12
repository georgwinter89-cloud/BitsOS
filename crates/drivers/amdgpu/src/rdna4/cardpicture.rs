//! Wave 47 (RD): the round's test picture. The CPU draws a pattern into scanout B, the flip shows it, the console's
//! picture comes back by the flip to A0, so the first flip on the real card is seen before bitscomp draws (MCP
//! `gpu_picture`, console `gpu-bild`). The pattern needs no font: colour bars, four corner squares of four colours
//! (which way up and round the picture is), a white frame of 4 pixels and a diagonal.
//!
//! Generic over the engine's sequences (`flip::Seq`) as `flip_test::pace` is, so the fake card's pair
//! (`fakeflippair`) runs the very code the card runs. Each step that fails is one plain line and counted; the way
//! back is tried in every case once a flip was ordered (the console's picture through the flip, else drawn into the
//! buffer shown: `present_shown`, as `tools::dcn_flip` does), unless the card hung meanwhile: then its hang door
//! lets no step in and the hang's thread gives the firmware's picture back (`show`'s gate).

use crate::flip::{Rw, Seq};
use crate::scanout::{Clock, Scanout};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use devmodel::display::DisplayDevice;
use gopfb::fbdev::flip::FlipError;

/// The bars, left to right (XRGB8888).
pub const BARS: [u32; 8] = [0x00FF_FFFF, 0x00FF_FF00, 0x0000_FFFF, 0x0000_FF00, 0x00FF_00FF, 0x00FF_0000, 0x0000_00FF, 0x0000_0000];
/// The corners: top left red, top right green, bottom left blue, bottom right yellow.
pub const CORNERS: [u32; 4] = [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0x00FF_FF00];
pub const WHITE: u32 = 0x00FF_FFFF;
/// The frame's width and the corner squares' side, in pixels (the corners at most a quarter of the smaller side).
pub const FRAME: u32 = 4;
pub const CORNER: u32 = 96;

/// The corner squares' side on a `w` x `h` screen.
fn corner(w: u32, h: u32) -> u32 {
    CORNER.min(w / 4).min(h / 4).max(1)
}

/// The pattern's pixel at (x, y) on a `w` x `h` screen.
pub fn pixel(x: u32, y: u32, w: u32, h: u32) -> u32 {
    let c = corner(w, h);
    if x < FRAME || y < FRAME || x + FRAME >= w || y + FRAME >= h {
        return WHITE;
    }
    let (right, low) = (x + c >= w, y + c >= h);
    if (x < c || right) && (y < c || low) {
        return CORNERS[usize::from(right) + 2 * usize::from(low)];
    }
    // The diagonal from top left to bottom right, three pixels thick.
    if (u64::from(x) * u64::from(h)).abs_diff(u64::from(y) * u64::from(w)) < 2 * u64::from(w.max(h)) {
        return WHITE;
    }
    BARS[(x as usize * BARS.len() / w.max(1) as usize).min(BARS.len() - 1)]
}

/// The whole pattern; Err when the heap has no room for a frame (14.7 MB at 2560 x 1440).
pub fn pattern(w: u32, h: u32) -> Result<Vec<u32>, String> {
    let n = (w as usize).checked_mul(h as usize).ok_or("the screen's size overflows")?;
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| String::from("no memory for the test picture"))?;
    v.extend((0..n).map(|i| pixel((i % w as usize) as u32, (i / w as usize) as u32, w, h)));
    Ok(v)
}

/// The pair's state in the round's words (also the `flip` view's lines).
pub fn state_lines<R: Rw, C: Clock, S: Seq<R>>(s: &Scanout<R, C, S>) -> Vec<String> {
    let st = s.state();
    let t = s.timing();
    let pipes: Vec<String> = s.pipes().iter().map(|p| format!("HUBP{} at {:#x}", p.hubp, p.address)).collect();
    let vb = match s.vblank() {
        Some(v) => format!("vblank: frame {} polled, {} ns a frame, {} mHz", v.last.sequence, v.period_ns, v.refresh_mhz),
        None => String::from("vblank: the frame counter or the scanline did not read"),
    };
    alloc::vec![
        format!("shown A{}, ordered {}, landed {}, late {}, settled {}", st.shown, st.ordered, st.landed, st.late, st.settled),
        format!("OTG{}, pipes {}, size {:?}, {} ns a frame, {} mHz", s.otg(), pipes.join(", "), s.size(), t.period_ns(), t.refresh_mhz()),
        vb,
    ]
}

/// What one show did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub lines: Vec<String>,
    /// The flip to scanout B landed, and B held the pattern where it was read back.
    pub landed: bool,
    /// The console's picture is shown again from A0 by the flip (not drawn into B by the fallback).
    pub back: bool,
    /// Steps that failed (each has its line).
    pub failed: u32,
}

impl Shown {
    /// The answer: every line, then the round's row line (Georg says what he saw).
    pub fn text(&self, hold_s: u64) -> String {
        let mut out = String::new();
        for l in &self.lines {
            out.push_str(l);
            out.push('\n');
        }
        let shown = if self.landed { "was shown from scanout B" } else { "was NOT shown as ordered" };
        let back = if self.back { "back from A0" } else { "NOT back through the flip" };
        out.push_str(&format!("row round-picture: the pattern {shown} for {hold_s} s, the console's picture {back}, {} steps failed; Georg says what he saw\n", self.failed));
        out
    }

    fn fail(&mut self, line: String) {
        self.failed += 1;
        self.lines.push(line);
    }
}

/// Points read back from scanout B: the four corners' squares and the middle.
fn probes(w: u32, h: u32) -> [(u32, u32); 5] {
    let c = FRAME + corner(w, h).saturating_sub(FRAME) / 2;
    [(c, c), (w - 1 - c, c), (c, h - 1 - c), (w - 1 - c, h - 1 - c), (w / 2 + 1, h / 2 + h / 8)]
}

/// The pattern `pat` in scanout B, flipped in, `hold` (Georg looks), the console's picture `base` back through the
/// flip to A0. Both are whole frames of the size shown. Every step that reaches the pair goes through `gate` (on the
/// card the hang's door, `flipoff::ENGINE.enter`, so the hang's thread waits for a step inside before it gives the
/// firmware's picture back, and no step begins after it); the hold is outside it. A step the gate refuses is not
/// taken and nothing after it: the hang's thread shows the firmware's picture instead.
pub fn show<R: Rw, C: Clock, S: Seq<R>, G>(s: &Scanout<R, C, S>, base: &[u32], pat: &[u32], hold: &dyn Fn(), gate: &dyn Fn() -> Option<G>) -> Shown {
    let (w, h) = s.size();
    let mut out = Shown::default();
    let n = w as usize * h as usize;
    if base.len() != n || pat.len() != n {
        out.fail(format!("picture: the frames hold {} and {} pixels, the screen {w}x{h}: nothing flipped", base.len(), pat.len()));
        return out;
    }
    if through(gate, &mut out, "the flip to scanout B", |out| into_b(s, base, pat, out)) != Some(true) {
        return out;
    }
    if through(gate, &mut out, "the read-back of scanout B", |out| read_back(s, out)).is_none() {
        return out;
    }
    hold();
    if through(gate, &mut out, "the flip back to A0", |out| back(s, base, out)).is_none() {
        return out;
    }
    through(gate, &mut out, "the look after", |out| out.lines.extend(state_lines(s).into_iter().map(|l| format!("picture: after: {l}"))));
    out
}

/// `step` while `gate` lets it in (its pass held for the step), else its line and None.
fn through<G, T>(gate: &dyn Fn() -> Option<G>, out: &mut Shown, what: &str, step: impl FnOnce(&mut Shown) -> T) -> Option<T> {
    let Some(pass) = gate() else {
        out.fail(format!("picture: the card hung: {what} was not taken; the hang's thread shows the firmware's picture"));
        return None;
    };
    let r = step(out);
    drop(pass);
    Some(r)
}

/// The state before, the pattern into B and the flip to it: false when nothing was flipped.
fn into_b<R: Rw, C: Clock, S: Seq<R>>(s: &Scanout<R, C, S>, base: &[u32], pat: &[u32], out: &mut Shown) -> bool {
    let before = s.state();
    out.lines.push(format!("picture: before: shown A{}, ordered {}, landed {}, late {}", before.shown, before.ordered, before.landed, before.late));
    match order(s, base, pat, out, "the pattern did not reach scanout B", "flipped anyway, the way back follows") {
        Err(e) => {
            out.fail(format!("picture: scanout B could not be prepared ({e:?}): nothing flipped"));
            false
        }
        Ok(Err(e)) => {
            out.fail(format!("picture: the flip to scanout B could not be ordered ({e:?}): nothing was flipped, the console stays on A0"));
            false
        }
        Ok(Ok(seq)) => {
            match s.wait(seq) {
                Ok(()) => out.lines.push(format!("picture: the flip to scanout B (order {seq}) landed: shown A{}", s.shown())),
                Err(e) => out.fail(format!("picture: the flip to scanout B (order {seq}) did not land ({e:?})")),
            }
            true
        }
    }
}

/// Five points of B against the pattern, and the pair's state while it shows.
fn read_back<R: Rw, C: Clock, S: Seq<R>>(s: &Scanout<R, C, S>, out: &mut Shown) {
    let (w, h) = s.size();
    let mut px = [0u32; 1];
    let mut same = 0;
    for (x, y) in probes(w, h) {
        if !s.read_window(1, (x, y, 1, 1), &mut px) {
            out.fail(format!("picture: scanout B did not read at ({x}, {y})"));
        } else if px[0] == pixel(x, y, w, h) {
            same += 1;
        } else {
            out.fail(format!("picture: scanout B holds {:#08x} at ({x}, {y}), the pattern {:#08x}", px[0], pixel(x, y, w, h)));
        }
    }
    out.landed = out.failed == 0 && s.shown() == 1;
    out.lines.push(format!("picture: scanout B read back at {same} of 5 points equal to the pattern"));
    out.lines.extend(state_lines(s).into_iter().map(|l| format!("picture: in: {l}")));
}

/// The console's picture through the flip to A0; if the last flip cannot be waited for, drawn into the buffer
/// shown instead.
fn back<R: Rw, C: Clock, S: Seq<R>>(s: &Scanout<R, C, S>, base: &[u32], out: &mut Shown) {
    let (w, h) = s.size();
    let ordered = match order(s, base, base, out, "the console's picture did not reach A0", "flipped anyway") {
        Ok(o) => o,
        Err(e) => {
            out.fail(format!("picture: the way back could not be prepared ({e:?}): the console's picture drawn into the buffer shown"));
            if let Err(e) = s.present_shown(base, w, (0, 0, w, h)) {
                out.fail(format!("picture: drawing into the buffer shown failed too ({e:?})"));
            }
            return;
        }
    };
    match ordered.map(|q| (q, s.wait(q))) {
        Ok((q, Ok(()))) if s.shown() == 0 => {
            out.back = true;
            out.lines.push(format!("picture: the flip back to A0 (order {q}) landed: the console's picture is shown"));
        }
        Ok((q, Ok(()))) => out.fail(format!("picture: the flip back (order {q}) landed on A{}", s.shown())),
        Ok((q, Err(e))) => out.fail(format!("picture: the flip back to A0 (order {q}) did not land ({e:?})")),
        Err(e) => out.fail(format!("picture: the flip back to A0 could not be ordered ({e:?})")),
    }
}

/// The next buffer prepared from `base`, `frame` drawn into it, the flip ordered: Err when the buffer could not be
/// prepared (nothing ordered), else the commit's answer. A draw that failed is one line (`what`, then `then`) and
/// the flip is ordered anyway, so the way back always follows.
fn order<R: Rw, C: Clock, S: Seq<R>>(s: &Scanout<R, C, S>, base: &[u32], frame: &[u32], out: &mut Shown, what: &str, then: &str) -> Result<Result<u64, FlipError>, FlipError> {
    let (w, h) = s.size();
    let b = s.begin(base, w)?;
    if let Err(e) = b.present(frame, w, (0, 0, w, h)) {
        out.fail(format!("picture: {what} ({e:?}): {then}"));
    }
    Ok(s.commit())
}
