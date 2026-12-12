//! WY-19: the effects on the GLES renderer: the still shaders of `shaders.rs`, compiled once per EGL context when the
//! renderer is made (`ready`) and kept in its user data with every animation set's programs (`sets`, compiled once per
//! set), the work before a frame (`prepare`: blurs, the pictures of the set's plays) and each element's draw. Smithay's
//! renderer calls, and raw GL only where Smithay has none: a set program's extra texture units and the compiler's
//! message (`sets`), each restoring what it changed. Blurs run at half resolution in two passes and only when what
//! lies under a glass changed (`fx::seal`'s stamp), so a still desktop costs one texture draw per damaged glass. All
//! of it is GPU work inside the frame's bounded wait (`GPU_WAIT`).

mod draw;
mod prepare;
mod sets;
mod shaders;

pub use draw::draw;
pub use prepare::prepare;
pub use sets::compile as set_compile;

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::gles::{GlesError, GlesPixelProgram, GlesRenderer, GlesTexProgram, GlesTexture, UniformName, UniformType};
use smithay::backend::renderer::{ImportMem, Offscreen, Texture};
use smithay::utils::{Buffer, Rectangle, Size};

use crate::fx::Key;

struct Programs {
    shadow: GlesPixelProgram,
    scan: GlesPixelProgram,
    disc: GlesPixelProgram,
    ring: GlesPixelProgram,
    dot: GlesPixelProgram,
    blur: GlesTexProgram,
    glass: GlesTexProgram,
}

/// A blur kept for its element while the stamp stays.
struct Blurred {
    under: u64,
    tex: GlesTexture,
}

/// An element whose work failed: when it may try again.
struct Retry {
    wait: Duration,
    not_before: Instant,
}

/// Everything the level holds per EGL context.
struct FxGl {
    prog: Programs,
    blurred: HashMap<Key, Blurred>,
    scratch: Option<GlesTexture>,
    /// Each animation set's programs, by `load::Set::tag`, in the set's order.
    sets: HashMap<u64, Vec<GlesPixelProgram>>,
    /// The pictures of the set elements, per element and sampler: (the `Tex::Cut` serial they were taken for, or 0).
    pics: HashMap<(Key, usize), (u64, GlesTexture)>,
    /// A transparent pixel for a sampler without a picture.
    none: GlesTexture,
    /// The elements whose work failed and did not work since.
    retry: HashMap<Key, Retry>,
    /// How often an element's work failed (or a set element had no program, `sets::draw`).
    fails: u64,
    /// The set elements drawn without a program since they came (said once each).
    unprogrammed: std::collections::HashSet<Key>,
    blurs: u64,
    /// Pictures cut from the last frame on the screen, scenes drawn under a set element, opening windows drawn.
    cuts: u64,
    lives: u64,
    hidden: u64,
}

struct Shared(RefCell<FxGl>);
/// The shaders of this context did not compile: why (asked once, not every frame).
struct Failed(String);

fn names(list: &[(&'static str, UniformType)]) -> Vec<UniformName<'static>> {
    list.iter().map(|(n, t)| UniformName::new(*n, *t)).collect()
}

fn compile(r: &mut GlesRenderer) -> Result<Programs, String> {
    use UniformType::{_1f as F, _2f as V2, _3f as V3, _4f as V4};
    let mut pixel = |what: &str, src: &str, list: &[(&'static str, UniformType)]| {
        r.compile_custom_pixel_shader(src, &names(list)).map_err(|e| format!("shader {what}: {e}"))
    };
    let shadow = pixel(
        "shadow",
        shaders::SHADOW,
        &[("bx", V4), ("hole", V4), ("radius", F), ("hole_radius", F), ("sigma", F), ("color", V4)],
    )?;
    let scan = pixel("scan", shaders::SCAN, &[("period", F), ("color", V4)])?;
    let disc = pixel("disc", shaders::DISC, &[("accent", V3), ("ground", V4), ("sweep", F)])?;
    let ring = pixel(
        "ring",
        shaders::RING,
        &[("r", F), ("width", F), ("on", F), ("off", F), ("glow", F), ("color", V4)],
    )?;
    let dot = pixel("dot", shaders::DOT, &[("r", F), ("stroke", F), ("glow", F), ("color", V4)])?;
    let mut tex = |what: &str, src: &str, list: &[(&'static str, UniformType)]| {
        r.compile_custom_texture_shader(src, &names(list)).map_err(|e| format!("shader {what}: {e}"))
    };
    let blur = tex("blur", shaders::BLUR, &[("step_uv", V2)])?;
    let glass = tex("glass", shaders::GLASS, &[("uv", V4), ("size_px", V2), ("radius", F), ("saturate", F)])?;
    Ok(Programs { shadow, scan, disc, ring, dot, blur, glass })
}

/// The shaders of this context, compiled at the first call; why not, every later call without trying again.
pub fn ready(r: &mut GlesRenderer) -> Result<(), String> {
    let data = r.egl_context().user_data();
    if data.get::<Shared>().is_some() {
        return Ok(());
    }
    if let Some(f) = data.get::<Failed>() {
        return Err(f.0.clone());
    }
    let t0 = std::time::Instant::now();
    let made = compile(r).and_then(|prog| Ok((prog, r.import_memory(&[0u8; 4], Fourcc::Argb8888, (1, 1).into(), false).map_err(err)?)));
    match made {
        Ok((prog, none)) => {
            eprintln!("bitscomp: effects: shaders compiled in {} ms", t0.elapsed().as_millis());
            let gl = FxGl {
                prog,
                blurred: HashMap::new(),
                scratch: None,
                sets: HashMap::new(),
                pics: HashMap::new(),
                none,
                retry: HashMap::new(),
                fails: 0,
                unprogrammed: Default::default(),
                blurs: 0,
                cuts: 0,
                lives: 0,
                hidden: 0,
            };
            r.egl_context().user_data().insert_if_missing(|| Shared(RefCell::new(gl)));
            Ok(())
        }
        Err(e) => {
            let why = e.clone();
            r.egl_context().user_data().insert_if_missing(|| Failed(why));
            Err(e)
        }
    }
}

/// For `ctl fx`: how much GPU work the level asked for so far.
pub fn report(r: &GlesRenderer) -> String {
    match r.egl_context().user_data().get::<Shared>() {
        Some(s) => {
            let g = s.0.borrow();
            let held = g.blurred.len() + g.pics.len() + usize::from(g.scratch.is_some());
            format!(
                "blurs={} cuts={} lives={} hidden={} kept={} textures={held} compiled={} fails={} retrying={}",
                g.blurs,
                g.cuts,
                g.lives,
                g.hidden,
                g.blurred.len(),
                g.sets.len(),
                g.fails,
                g.retry.len()
            )
        }
        None => "blurs=0 cuts=0 lives=0 hidden=0 kept=0 textures=0 compiled=0 fails=0 retrying=0".to_string(),
    }
}

fn err(e: GlesError) -> String {
    e.to_string()
}

fn new_tex(r: &mut GlesRenderer, w: i32, h: i32) -> Result<GlesTexture, String> {
    Offscreen::<GlesTexture>::create_buffer(r, Fourcc::Abgr8888, (w.max(1), h.max(1)).into()).map_err(err)
}

fn whole(tex: &GlesTexture) -> Rectangle<f64, Buffer> {
    let s: Size<i32, Buffer> = tex.size();
    Rectangle::from_size((s.w as f64, s.h as f64).into())
}
