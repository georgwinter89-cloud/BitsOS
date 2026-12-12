//! AS-1: the animation sets on the GLES renderer: each set's programs compiled once (`compile`), the pictures a set
//! element samples made before the frame (`prepare`), and its draw with those pictures on texture units 1 to 3
//! (`draw`). Smithay's pixel programs know no textures, so the units are bound through GL here, and everything bound
//! is unbound again with unit 0 active, as Smithay's own draws leave it.

use smithay::backend::renderer::gles::{
    GlesError, GlesFrame, GlesPixelProgram, GlesRenderer, GlesTexture, Uniform, ffi,
};
use smithay::backend::renderer::Texture;
use smithay::utils::{Buffer, Physical, Rectangle, Scale, Size};

use super::prepare::{Last, draw_scene};
use super::{Shared, err, names, new_tex};
use crate::animset::draw::{SetDraw, Tex, Uniforms};
use crate::animset::load::Set;
use crate::animset::source::{SAMPLERS, UNIFORMS};
use crate::fx::FxElement;
use crate::render::{CompElement, Hidden};

/// The fragment stage alone through GL, for the compiler's own first line once Smithay's compile failed (it only says
/// that it failed; Ok here: the link failed, Smithay's word stands). The text gets `#version 100` first, as Smithay's
/// `compile_custom_pixel_shader` gives it.
fn check(r: &mut GlesRenderer, src: &str) -> Result<(), String> {
    let text = format!("#version 100\n{src}");
    let done = r.with_context(|gl| {
        // SAFETY: the context is current (`with_context`); the shader object is made and deleted here, and the
        // pointers live through the calls that read them.
        unsafe {
            let sh = gl.CreateShader(ffi::FRAGMENT_SHADER);
            if sh == 0 {
                return Err("no shader object".to_string());
            }
            let ptr = text.as_ptr() as *const ffi::types::GLchar;
            let len = text.len() as ffi::types::GLint;
            gl.ShaderSource(sh, 1, &ptr, &len);
            gl.CompileShader(sh);
            let mut ok = 0;
            gl.GetShaderiv(sh, ffi::COMPILE_STATUS, &mut ok);
            let result = if ok == ffi::FALSE as ffi::types::GLint {
                let mut n = 0;
                gl.GetShaderiv(sh, ffi::INFO_LOG_LENGTH, &mut n);
                let mut buf = vec![0u8; n.max(1) as usize];
                let mut got = 0;
                gl.GetShaderInfoLog(sh, n.max(1), &mut got, buf.as_mut_ptr() as *mut ffi::types::GLchar);
                buf.truncate(got.max(0) as usize);
                let log = String::from_utf8_lossy(&buf).into_owned();
                Err(log.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("does not compile").to_string())
            } else {
                Ok(())
            };
            gl.DeleteShader(sh);
            result
        }
    });
    done.map_err(err)?
}

/// Every program of `set`, compiled and linked once and kept under its `tag`. Err: the first program that fails, with
/// the compiler's first line: the whole set is refused.
pub fn compile(r: &mut GlesRenderer, set: &Set) -> Result<(), String> {
    super::ready(r)?;
    let have = r.egl_context().user_data().get::<Shared>().is_some_and(|s| s.0.borrow().sets.contains_key(&set.tag));
    if have {
        return Ok(());
    }
    let list = names(UNIFORMS);
    let mut progs = Vec::with_capacity(set.progs.len());
    for p in &set.progs {
        let what = |e: String| format!("{} ({}): {e}", p.def.shader, p.name);
        match r.compile_custom_pixel_shader(&p.source, &list) {
            Ok(prog) => progs.push(prog),
            // Smithay only says that it failed: the compiler's own first line comes from a second compile.
            Err(e) => return Err(what(check(r, &p.source).err().unwrap_or_else(|| e.to_string()))),
        }
    }
    if let Some(s) = r.egl_context().user_data().get::<Shared>() {
        s.0.borrow_mut().sets.insert(set.tag, progs);
    }
    Ok(())
}

/// The uniforms by `UNIFORMS`' names: the values in its order, then the samplers' units.
fn uniforms(u: &Uniforms) -> Vec<Uniform<'static>> {
    let mut v: Vec<Uniform<'static>> = UNIFORMS.iter().zip(u.values()).map(|((n, _), val)| Uniform::new(*n, val)).collect();
    v.extend(SAMPLERS.iter().map(|(n, unit)| Uniform::new(*n, *unit as i32)));
    v
}

/// Binds `tex` to the samplers' units (filtered, clamped at their edges) and leaves unit 0 active.
fn bind(frame: &mut GlesFrame<'_, '_>, tex: &[GlesTexture; 3]) -> Result<(), GlesError> {
    frame.with_context(|gl| {
        // SAFETY: the frame's context is current; only units 1-3 change, and unit 0 is made active again.
        unsafe {
            for ((_, unit), t) in SAMPLERS.iter().zip(tex) {
                gl.ActiveTexture(ffi::TEXTURE0 + unit);
                gl.BindTexture(ffi::TEXTURE_2D, t.tex_id());
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as i32);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as i32);
            }
            gl.ActiveTexture(ffi::TEXTURE0);
        }
    })
}

fn unbind(frame: &mut GlesFrame<'_, '_>) -> Result<(), GlesError> {
    frame.with_context(|gl| {
        // SAFETY: as `bind`: units 1-3 back to no texture, unit 0 active.
        unsafe {
            for (_, unit) in SAMPLERS {
                gl.ActiveTexture(ffi::TEXTURE0 + unit);
                gl.BindTexture(ffi::TEXTURE_2D, 0);
            }
            gl.ActiveTexture(ffi::TEXTURE0);
        }
    })
}

/// Draws a set element into the frame under way with its program and pictures. A picture that failed (`prepare` said
/// so) is a transparent one. A program this context does not have draws nothing and is counted (`fails=`) and said
/// once per element: `animset::app::frame_begin` compiles every set in use before the frame, so it means a bug.
pub fn draw(
    frame: &mut GlesFrame<'_, '_>,
    f: &FxElement,
    d: &SetDraw,
    dst: Rectangle<i32, Physical>,
    damage: &[Rectangle<i32, Physical>],
) -> Result<(), GlesError> {
    // The effects of this context are made before any frame (`ready`): without them no effect element is drawn.
    let Some(shared) = frame.egl_context().user_data().get::<Shared>() else { return Ok(()) };
    let mut g = shared.0.borrow_mut();
    let Some(prog) = g.sets.get(&d.tag).and_then(|v| v.get(d.prog)).map(GlesPixelProgram::clone) else {
        g.fails += 1;
        if g.unprogrammed.insert(f.key) {
            eprintln!("bitscomp: effects: {:?}: set {} has no program {} in this renderer; drawn as nothing (said once)", f.key, d.tag, d.prog);
        }
        return Ok(());
    };
    let pic = |i: usize| match d.tex[i] {
        Tex::None => g.none.clone(),
        _ => g.pics.get(&(f.key, i)).map_or_else(|| g.none.clone(), |(_, t)| t.clone()),
    };
    let tex = [pic(0), pic(1), pic(2)];
    drop(g);
    let size: Size<i32, Buffer> = (f.rect.size.w, f.rect.size.h).into();
    let src = Rectangle::from_size((size.w as f64, size.h as f64).into());
    bind(frame, &tex)?;
    let done = frame.render_pixel_shader_to(&prog, src, dst, size, Some(damage), 1.0, &uniforms(&d.u));
    unbind(frame)?;
    done
}

fn rect(r: [i32; 4]) -> Rectangle<i32, Physical> {
    Rectangle::new((r[0], r[1]).into(), (r[2], r[3]).into())
}

/// The kept picture of sampler `i` of `f` and the serial it was taken for, or a new texture when none fits `size`.
fn reuse(r: &mut GlesRenderer, f: &FxElement, i: usize, size: Size<i32, Buffer>) -> Result<(Option<u64>, GlesTexture), String> {
    let kept = r.egl_context().user_data().get::<Shared>().and_then(|s| {
        let g = s.0.borrow();
        g.pics.get(&(f.key, i)).filter(|(_, t)| t.size() == size).map(|(n, t)| (*n, t.clone()))
    });
    match kept {
        Some((n, t)) => Ok((Some(n), t)),
        None => Ok((None, new_tex(r, size.w, size.h)?)),
    }
}

fn keep(r: &GlesRenderer, f: &FxElement, i: usize, serial: u64, tex: GlesTexture, count: fn(&mut super::FxGl)) {
    if let Some(s) = r.egl_context().user_data().get::<Shared>() {
        let mut g = s.0.borrow_mut();
        g.pics.insert((f.key, i), (serial, tex));
        count(&mut g);
    }
}

/// The pictures of set element `f` before the frame: what is held out of the frame for it (`hidden`: an opening
/// window, the notice card coming) each frame, a cut of the last frame on the screen once per serial (the part of it
/// off the screen transparent), the scene under it (`below`) each frame.
pub fn prepare(
    r: &mut GlesRenderer,
    f: &FxElement,
    d: &SetDraw,
    below: &[CompElement<GlesRenderer>],
    hidden: &[Hidden<GlesRenderer>],
    scale: Scale<f64>,
    output: (i32, i32),
    last: &mut impl Last,
) -> Result<(), String> {
    let size_of = |at: Rectangle<i32, Physical>| -> Size<i32, Buffer> { (at.size.w.max(1), at.size.h.max(1)).into() };
    for (i, t) in d.tex.iter().enumerate() {
        match *t {
            Tex::None => {}
            Tex::Hidden(at) => {
                let at = rect(at);
                let (_, mut tex) = reuse(r, f, i, size_of(at))?;
                let els = hidden.iter().find(|h| h.key == f.key).map_or(&[][..], |h| &h.elements[..]);
                draw_scene(r, &mut tex, at, els, scale, 1)?;
                keep(r, f, i, 0, tex, |g| g.hidden += 1);
            }
            Tex::Cut { serial, rect: at } => {
                let at = rect(at);
                let (have, mut tex) = reuse(r, f, i, size_of(at))?;
                if have == Some(serial) {
                    continue;
                }
                let screen = Rectangle::from_size(output.into());
                let Some(seen) = at.intersection(screen) else { continue };
                if seen != at {
                    // The part off the screen stays transparent: an empty scene clears the whole picture.
                    draw_scene(r, &mut tex, at, &[], scale, 1)?;
                }
                last(r, &mut tex, seen, seen.loc - at.loc)?;
                keep(r, f, i, serial, tex, |g| g.cuts += 1);
            }
            Tex::Live => {
                let (_, mut tex) = reuse(r, f, i, size_of(f.rect))?;
                draw_scene(r, &mut tex, f.rect, below, scale, 1)?;
                keep(r, f, i, 0, tex, |g| g.lives += 1);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use smithay::backend::renderer::gles::{UniformType, UniformValue};

    use super::*;

    /// One table names the uniforms (`UNIFORMS`): the values the renderer sets go by its names and have its types, and
    /// the prelude declares each of them as that type.
    #[test]
    fn every_uniform_is_set_by_the_table_s_name_with_its_type() {
        let u = uniforms(&Uniforms::default());
        assert_eq!(u.len(), UNIFORMS.len(), "every uniform, the samplers too");
        let prelude = crate::animset::source::assemble(crate::animset::Event::Ambient, "");
        for (got, (name, ty)) in u.iter().zip(UNIFORMS) {
            assert_eq!(got.name, *name);
            let (kind, glsl) = match got.value {
                UniformValue::_1f(..) => (UniformType::_1f, "float"),
                UniformValue::_2f(..) => (UniformType::_2f, "vec2"),
                UniformValue::_3f(..) => (UniformType::_3f, "vec3"),
                UniformValue::_4f(..) => (UniformType::_4f, "vec4"),
                UniformValue::_1i(..) => (UniformType::_1i, "sampler2D"),
                ref other => panic!("{name}: {other:?}"),
            };
            assert_eq!(kind, *ty, "{name}");
            assert!(prelude.contains(&format!("\nuniform {glsl} {name};\n")), "the prelude declares {name} as {glsl}");
        }
    }
}
