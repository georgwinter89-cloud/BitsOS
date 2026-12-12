//! AS-4: `bitscomp animset-still SETDIR OUT.ppm`, the build's drawing of a set's still start picture (plan/spec/
//! animation-sets.md §5): the set read as the runner reads it (`animset::load`), its `boot` program compiled and drawn
//! once by the renderer the desktop uses, at what bitscomp's first frame gives it (the whole 2560x1440 output, `T`,
//! `u_t`, `u_p` and `u_progress` 0, the built-in theme), into a picture that is read back and written as a PPM;
//! `cargo xtask animset-stills` makes the set's `boot.png` of it. A set whose start screen stands (`still`) has no
//! picture of its boot shader: the line `still` says so and the kernel's own scene is its picture.
//!
//! Only Mesa's software rasteriser draws here, and no GPU node may be opened: Mesa's EGL probes every DRM node even
//! with `LIBGL_ALWAYS_SOFTWARE` set, so what keeps the GPU out is a `/dev` without GPU nodes (bwrap's own, as
//! `cargo xtask animset-stills` runs it); the program refuses to draw where one is visible (`gpu_nodes`), and the
//! renderer's name only checks which rasteriser draws. Mesa's shader cache stays off so nothing is written outside
//! the build.

use std::path::Path;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture, ffi};
use smithay::backend::renderer::{Bind, Color32F, ExportMem, Frame, Offscreen, Renderer};
use smithay::utils::{Physical, Rectangle, Size, Transform};

use crate::animset::draw::{SetDraw, Tex};
use crate::animset::{Event, Part, load};
use crate::fx::{Fx, Kind};
use crate::render::CompRenderer;

/// The picture's size: the scene the kernel's boot screen shows (`bitspng::still`).
const W: i32 = 2560;
const H: i32 = 1440;

/// The subcommand; its exit code.
pub fn run(args: &[String]) -> i32 {
    let (Some(dir), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: bitscomp animset-still SETDIR OUT.ppm");
        return 2;
    };
    match still(Path::new(dir), Path::new(out)) {
        Ok(true) => {
            println!("still");
            0
        }
        Ok(false) => 0,
        Err(e) => {
            eprintln!("bitscomp animset-still {dir}: {e}");
            1
        }
    }
}

/// Draws the set in `dir`'s still picture into `out`; Ok(true): the set's start screen stands, no picture is drawn.
fn still(dir: &Path, out: &Path) -> Result<bool, String> {
    let parent = dir.parent().ok_or("no set folder")?;
    let folder = dir.file_name().ok_or("no set folder")?.to_string_lossy().into_owned();
    let set = load::read(parent, &folder, 1).map_err(|e| format!("refused: {e}"))?;
    let prog = set.event(Event::Boot).ok_or("no boot event")?;
    if set.progs[prog].def.still {
        return Ok(true);
    }
    let gpu = gpu_nodes(Path::new("/dev"))?;
    if !gpu.is_empty() {
        return Err(format!(
            "GPU nodes are visible ({}): run under bwrap --dev /dev, as cargo xtask animset-stills does; no still picture is drawn where a GPU can be opened",
            gpu.join(", ")
        ));
    }
    // SAFETY: the subcommand runs before any other thread exists (main dispatches it first), so nothing reads the
    // environment concurrently.
    unsafe {
        std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
        std::env::set_var("EGL_PLATFORM", "surfaceless");
        std::env::set_var("MESA_SHADER_CACHE_DISABLE", "true");
    }
    crate::mesa::set_env();
    let mut r = <GlesRenderer as CompRenderer>::create()?;
    let name = renderer_name(&mut r)?;
    if !name.contains("llvmpipe") && !name.contains("softpipe") {
        return Err(format!("the renderer is {name}, not Mesa's software rasteriser: no still picture is drawn on a GPU"));
    }
    r.set_compile(&set)?;
    let mut u = crate::animset::app::base_of(&crate::theme::Theme::default(), [0.0; 2], [W as f32, H as f32], [0, 0, W, H], 0.0);
    (u.rect, u.look, u.part) = ([0.0, 0.0, W as f32, H as f32], [0.0, 0.0, W as f32, H as f32], Part::Whole as u8 as f32);
    let draw = SetDraw { tag: set.tag, prog, u, tex: [Tex::None; 3] };
    let el = Fx::default().element(("set-boot", 0), [0, 0, W, H], Kind::Set(Box::new(draw)));
    let size: Size<i32, Physical> = (W, H).into();
    let all = Rectangle::from_size(size);
    let mut tex: GlesTexture = Offscreen::<GlesTexture>::create_buffer(&mut r, Fourcc::Abgr8888, (W, H).into()).map_err(|e| e.to_string())?;
    let rgba = {
        let mut fb = r.bind(&mut tex).map_err(|e| format!("bind: {e}"))?;
        let mut frame = r.render(&mut fb, size, Transform::Normal).map_err(|e| format!("frame: {e}"))?;
        frame.clear(Color32F::from([0.0, 0.0, 0.0, 0.0]), &[all]).map_err(|e| format!("clear: {e}"))?;
        crate::fx_gl::draw(&mut frame, &el, all, &[all]).map_err(|e| format!("draw: {e}"))?;
        frame.finish().map_err(|e| format!("finish: {e}"))?.wait().map_err(|e| format!("wait: {e:?}"))?;
        let mapping = r.copy_framebuffer(&fb, Rectangle::from_size((W, H).into()), Fourcc::Abgr8888).map_err(|e| format!("read: {e}"))?;
        r.map_texture(&mapping).map_err(|e| format!("map: {e}"))?.to_vec()
    };
    let ppm = ppm_of(&rgba)?;
    std::fs::write(out, ppm).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(false)
}

/// The GPU nodes under `dev` (a `/dev`) a program could open: every entry of `dri/`, and `kfd` and `accel` when they
/// exist. Err: `dev` cannot be read.
fn gpu_nodes(dev: &Path) -> Result<Vec<String>, String> {
    let mut v: Vec<String> = ["kfd", "accel"].iter().filter(|n| dev.join(n).exists()).map(|n| n.to_string()).collect();
    match std::fs::read_dir(dev.join("dri")) {
        Ok(rd) => {
            for e in rd {
                let e = e.map_err(|e| format!("{}/dri: {e}", dev.display()))?;
                v.push(format!("dri/{}", e.file_name().to_string_lossy()));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}/dri: {e}", dev.display())),
    }
    v.sort();
    Ok(v)
}

/// GL's RENDERER string.
fn renderer_name(r: &mut GlesRenderer) -> Result<String, String> {
    r.with_context(|gl| crate::render_gl::gl_string(gl, ffi::RENDERER)).map_err(|e| format!("GL strings: {e}"))
}

/// The read-back RGBA rows (top row first, as `readback` says of Smithay's targets) as a PPM; Err when a pixel is
/// not opaque: the kernel's picture would then differ from bitscomp's first frame, which the boot shader draws over the
/// desktop.
fn ppm_of(rgba: &[u8]) -> Result<Vec<u8>, String> {
    if rgba.len() != (W * H * 4) as usize {
        return Err(format!("{} bytes read back, want {}", rgba.len(), W * H * 4));
    }
    if let Some(i) = rgba.chunks_exact(4).position(|p| p[3] != 255) {
        let (x, y) = (i as i32 % W, i as i32 / W);
        return Err(format!("the boot shader leaves pixel {x},{y} not opaque at progress 0: its still picture would not be its first frame"));
    }
    let mut ppm = format!("P6\n{W} {H}\n255\n").into_bytes();
    ppm.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
    Ok(ppm)
}

#[cfg(test)]
#[path = "boot_still_tests.rs"]
mod tests;
