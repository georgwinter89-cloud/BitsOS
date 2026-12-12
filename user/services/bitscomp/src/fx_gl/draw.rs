//! WY-19: one effect into the frame under way (also inside `prepare`, for what lies under a glass).

use smithay::backend::renderer::gles::{GlesError, GlesFrame, GlesPixelProgram, Uniform};
use smithay::utils::{Buffer, Physical, Rectangle, Size, Transform};

use super::{Shared, whole};
use crate::fx::{FxElement, Kind};

/// Draws one effect into the frame under way.
pub fn draw(frame: &mut GlesFrame<'_, '_>, f: &FxElement, dst: Rectangle<i32, Physical>, damage: &[Rectangle<i32, Physical>]) -> Result<(), GlesError> {
    let Some(shared) = frame.egl_context().user_data().get::<Shared>() else { return Ok(()) };
    let size: Size<i32, Buffer> = (f.rect.size.w, f.rect.size.h).into();
    let src = Rectangle::from_size((size.w as f64, size.h as f64).into());
    // Only clones go on from here: no borrow is held over a draw.
    let g = shared.0.borrow();
    let p = &g.prog;
    let pixel = |prog: GlesPixelProgram, frame: &mut GlesFrame<'_, '_>, u: &[Uniform<'_>]| frame.render_pixel_shader_to(&prog, src, dst, size, Some(damage), 1.0, u);
    match &f.kind {
        Kind::Shadow { bx, radius, sigma, color, hole, hole_radius } => {
            let prog = p.shadow.clone();
            drop(g);
            let u = [
                Uniform::new("bx", *bx),
                Uniform::new("hole", *hole),
                Uniform::new("radius", *radius),
                Uniform::new("hole_radius", *hole_radius),
                Uniform::new("sigma", *sigma),
                Uniform::new("color", *color),
            ];
            pixel(prog, frame, &u)
        }
        Kind::Scan { period, color } => {
            let prog = p.scan.clone();
            drop(g);
            pixel(prog, frame, &[Uniform::new("period", *period), Uniform::new("color", *color)])
        }
        Kind::Disc { accent, ground, sweep } => {
            let prog = p.disc.clone();
            drop(g);
            let u = [Uniform::new("accent", *accent), Uniform::new("ground", *ground), Uniform::new("sweep", *sweep)];
            pixel(prog, frame, &u)
        }
        Kind::Ring { r, width, on, off, color, glow } => {
            let prog = p.ring.clone();
            drop(g);
            let u = [
                Uniform::new("r", *r),
                Uniform::new("width", *width),
                Uniform::new("on", *on),
                Uniform::new("off", *off),
                Uniform::new("glow", *glow),
                Uniform::new("color", *color),
            ];
            pixel(prog, frame, &u)
        }
        Kind::Dot { r, stroke, color, glow } => {
            let prog = p.dot.clone();
            drop(g);
            pixel(prog, frame, &[Uniform::new("r", *r), Uniform::new("stroke", *stroke), Uniform::new("glow", *glow), Uniform::new("color", *color)])
        }
        Kind::Set(d) => {
            drop(g);
            super::sets::draw(frame, f, d, dst, damage)
        }
        Kind::Glass { radius, saturate, .. } => {
            let Some(tex) = g.blurred.get(&f.key).map(|b| b.tex.clone()) else { return Ok(()) };
            let prog = p.glass.clone();
            drop(g);
            let u = [
                Uniform::new("uv", [0.0f32, 0.0, 1.0, 1.0]),
                Uniform::new("size_px", (f.rect.size.w as f32, f.rect.size.h as f32)),
                Uniform::new("radius", *radius),
                Uniform::new("saturate", *saturate),
            ];
            frame.render_texture_from_to(&tex, whole(&tex), dst, damage, &[], Transform::Normal, 1.0, Some(&prog), &u)
        }
        Kind::Halo { gain, .. } => {
            let Some(tex) = g.blurred.get(&f.key).map(|b| b.tex.clone()) else { return Ok(()) };
            drop(g);
            frame.render_texture_from_to(&tex, whole(&tex), dst, damage, &[], Transform::Normal, *gain, None, &[])
        }
    }
}
