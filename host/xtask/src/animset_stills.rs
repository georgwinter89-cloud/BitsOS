//! AS-4: each shipped animation set's still start picture, `boot.png` in its folder (plan/spec/animation-sets.md §5,
//! §7.12), made before the initramfs takes the folder in. The kernel's boot screen draws it before bitscomp; bitscomp's
//! first frame continues it with the set's boot event. A set whose boot is `still` (its start screen stands: absicht)
//! gets the kernel's own scene, bare of its live parts (crates/console/examples/boot_still.rs); every other set its
//! boot shader drawn once by bitscomp's renderer at the first frame's values (`bitscomp animset-still`), with Mesa's
//! software rasteriser under bwrap with a /dev of its own that has no GPU node and no disk: the build never opens a
//! GPU or a block device.
//!
//! The picture is made, not kept in git: its text names the set, whether the kernel draws the step list over it, and
//! a stamp of everything that made it (the set's files and the drawing code). A picture whose stamp still holds is
//! kept; one that is missing or wrong is drawn again, and a set whose picture cannot be made stops the build with the
//! reason (`bitspng::still::check` is the rule, the kernel's too): no image ships a set without its start screen.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::util::{Args, cargo, list_dir, lock_file, run_status, write_whole, xdir};

/// The shipped sets (user/packaging/manifest.txt's `data /bitsos/share/animsets`).
pub const SETS: &str = "user/services/bitscomp/animsets";
/// What draws the pictures: a change to any of it draws every picture again. bitscomp's part is what its first frame
/// of a set's boot event is made of: the set runner and its uniforms, the element and the GL path that draw it, the
/// built-in theme's colours and scale (`theme.rs` with `theme/`), the renderer's creation, and the crates it is built
/// with (Cargo.lock); the console's part is the kernel's scene that absicht's picture is.
const DRAWERS: &[&str] = &[
    "user/services/bitscomp/src/animset",
    "user/services/bitscomp/src/fx_gl",
    "user/services/bitscomp/src/fx/mod.rs",
    "user/services/bitscomp/src/fx/plan.rs",
    "user/services/bitscomp/src/chrome_render/boot_still.rs",
    "user/services/bitscomp/src/render_gl.rs",
    "user/services/bitscomp/src/render.rs",
    "user/services/bitscomp/src/mesa.rs",
    "user/services/bitscomp/src/theme.rs",
    "user/services/bitscomp/src/theme",
    "user/services/bitscomp/fonts",
    "user/services/bitscomp/Cargo.toml",
    "user/services/bitscomp/Cargo.lock",
    "crates/console/src/bootdraw.rs",
    "crates/console/src/bootart.rs",
    "crates/console/src/font.rs",
    "crates/console/build.rs",
    "crates/console/examples/boot_still.rs",
    "crates/bitspng/src",
];
/// The host's Mesa (its software rasteriser draws the shader sets' pictures): the library's name holds its version.
const MESA: &str = "/usr/lib";
const BWRAP: &str = "/usr/bin/bwrap";

/// The Mesa build on this host: the names of its gallium libraries (`libgallium-<version>.so`), "none" without one
/// (then no shader set's picture can be drawn here, which the drawing says).
fn mesa(lib: &Path) -> Result<String, String> {
    let mut names: Vec<String> = list_dir(lib)?
        .into_iter()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("libgallium-") && n.ends_with(".so"))
        .collect();
    names.sort();
    Ok(if names.is_empty() { "none".to_string() } else { names.join(" ") })
}

/// The stamp of what makes `set`'s picture: its folder's files but the picture, `DRAWERS` and the host's Mesa; paths
/// relative to `root`, so a tree's picture holds in another worktree of the same content.
pub fn stamp(root: &Path, set: &Path) -> Result<String, String> {
    let mut k = crate::image::cache::Inputs::below(root);
    let mut files = list_dir(set)?;
    files.sort_by_key(|e| e.file_name());
    for e in files {
        let p = e.path();
        if p.is_dir() {
            k.tree("set", &p)?;
        } else if e.file_name() != bitspng::still::FILE {
            k.file("set", &p);
        }
    }
    for d in DRAWERS {
        let p = root.join(d);
        if !p.exists() {
            return Err(format!("{}: gone, but it draws the still pictures (animset_stills::DRAWERS)", p.display()));
        }
        if p.is_dir() { k.tree("drawer", &p)? } else { k.file("drawer", &p) }
    }
    k.value("mesa", mesa(Path::new(MESA))?);
    Ok(k.key().hex[..16].to_string())
}

/// Whether `png` is a good still picture of `set` made from `stamp`.
pub fn fresh(png: &[u8], set: &str, stamp: &str) -> Result<(), String> {
    let (_, facts) = bitspng::still::check(png, set)?;
    if facts.stamp != stamp {
        return Err(format!("made from other inputs (stamp {}, now {stamp})", facts.stamp));
    }
    Ok(())
}

/// The RGB bytes of a 2560x1440 PPM (P6, 255).
pub fn ppm_rgb(data: &[u8]) -> Result<Vec<u8>, String> {
    let want = format!("P6\n{} {}\n255\n", bitspng::still::WIDTH, bitspng::still::HEIGHT);
    let rgb = data.strip_prefix(want.as_bytes()).ok_or("not a 2560x1440 PPM (P6, 255)")?;
    if rgb.len() != (bitspng::still::WIDTH * bitspng::still::HEIGHT * 3) as usize {
        return Err(format!("{} picture bytes, want 2560 x 1440 x 3", rgb.len()));
    }
    Ok(rgb.to_vec())
}

/// The PNG of a set's picture with its facts, checked by the rule it is read with.
pub fn png_of(rgb: &[u8], set: &str, list: bool, stamp: &str) -> Result<Vec<u8>, String> {
    let w = bitspng::still::WIDTH as usize * 3;
    if rgb.len() != w * bitspng::still::HEIGHT as usize {
        return Err(format!("{} picture bytes, want 2560 x 1440 x 3", rgb.len()));
    }
    let text = bitspng::still::text(set, list, stamp);
    let png = bitspng::encode_rgb_text(bitspng::still::WIDTH, bitspng::still::HEIGHT, bitspng::still::MOST_BYTES, &[(bitspng::still::KEY, &text)], |y, row| {
        row.copy_from_slice(&rgb[y as usize * w..(y as usize + 1) * w]);
    })
    .map_err(|e| format!("PNG: {e:?}"))?;
    fresh(&png, set, stamp)?;
    Ok(png)
}

/// The drawing programs, built once per run when a picture is drawn.
struct Drawers {
    bitscomp: PathBuf,
    console: PathBuf,
}

fn build(root: &Path) -> Result<Drawers, String> {
    let mut b = cargo(root);
    b.current_dir(root.join("user/services/bitscomp"))
        .args(["build", "--release", "--offline", "--locked", "-q", "--bin", "bitscomp"])
        .env("BITSCOMP_GPU_ROOT", "/usr")
        .env("CARGO_TARGET_DIR", root.join("target/bitscomp"));
    run_status(&mut b, "building bitscomp for this host (animation sets' still pictures)")?;
    let mut c = cargo(root);
    c.args(["build", "-q", "-p", "console", "--example", "boot_still"]);
    run_status(&mut c, "building the boot screen's scene for this host (console example boot_still)")?;
    Ok(Drawers { bitscomp: root.join("target/bitscomp/release/bitscomp"), console: root.join("target/debug/examples/boot_still") })
}

/// Draws `set`'s picture: (RGB bytes, whether the kernel draws the step list over it).
fn draw(d: &Drawers, dir: &Path, tmp: &Path) -> Result<(Vec<u8>, bool), String> {
    if !Path::new(BWRAP).is_file() {
        return Err(format!("{BWRAP} is not on this host: the boot shader is drawn only where no GPU can be opened"));
    }
    let mut c = Command::new(BWRAP);
    // A fresh /dev of bwrap's own (null, zero, full, random, urandom, tty, pts, shm): no GPU node (/dev/dri, /dev/kfd,
    // /dev/accel) and no disk is there for the drawing program, whatever Mesa or a library would try to open. It ends
    // with xtask (a build stopped by its PID leaves no drawer behind).
    c.args(["--die-with-parent", "--bind", "/", "/", "--dev", "/dev", "--"]).arg(&d.bitscomp).arg("animset-still").arg(dir).arg(tmp);
    c.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
    // Its words go to files: a pipe nobody reads while it runs could fill and stop it.
    let (out_f, err_f) = (tmp.with_extension("out"), tmp.with_extension("err"));
    let file = |p: &Path| std::fs::File::create(p).map_err(|e| format!("{}: {e}", p.display()));
    c.stdout(file(&out_f)?).stderr(file(&err_f)?);
    let status = wait_drawn(&mut c)?;
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    let (stdout, stderr) = (read(&out_f)?, read(&err_f)?);
    crate::util::clear_file(&out_f)?;
    crate::util::clear_file(&err_f)?;
    if !status.success() {
        return Err(format!("bitscomp animset-still: {status} {}", stderr.trim()));
    }
    let list = stdout.trim() == "still";
    if list {
        let st = Command::new(&d.console).arg(tmp).status().map_err(|e| format!("boot_still: cannot start: {e}"))?;
        if !st.success() {
            return Err(format!("boot_still: {st}"));
        }
    }
    let data = std::fs::read(tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    Ok((ppm_rgb(&data)?, list))
}

/// How long one still picture may take. Drawing one 2560x1440 frame with llvmpipe takes seconds (bitscomp is built
/// before); a boot shader that never finishes (GLSL ES 1.00 lets Mesa run a `while` loop) would otherwise hang every
/// image build of the worktree and the others waiting on its lock. A drawer shows no progress to watch until its one
/// frame is done, so its end is this limit, with the reason.
const DRAW_LIMIT: Duration = Duration::from_secs(300);

/// Runs the drawing program to its end, or stops it at `DRAW_LIMIT`.
fn wait_drawn(c: &mut Command) -> Result<std::process::ExitStatus, String> {
    let mut child = c.spawn().map_err(|e| format!("bitscomp animset-still: cannot start: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Ok(st),
            Ok(None) => {}
            Err(e) => {
                crate::util::stop_child(&mut child, "bitscomp animset-still");
                return Err(format!("bitscomp animset-still: cannot wait: {e}"));
            }
        }
        if start.elapsed() >= DRAW_LIMIT {
            crate::util::stop_child(&mut child, "bitscomp animset-still");
            return Err(format!("the boot shader did not finish within {} s", DRAW_LIMIT.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Every shipped set's picture made or kept; one line per set. Nothing when the tree has no sets (a test's root).
pub fn ensure(root: &Path) -> Result<Vec<String>, String> {
    let dir = root.join(SETS);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    std::fs::create_dir_all(xdir(root)).map_err(|e| format!("{}: {e}", xdir(root).display()))?;
    // Parallel image builds of a worktree: one draws, the others find the pictures fresh.
    let _lock = lock_file(&xdir(root).join("animset-stills.lock"))?;
    let mut sets: Vec<PathBuf> = list_dir(&dir)?.into_iter().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    sets.sort();
    let mut drawers = None;
    let mut lines = Vec::new();
    for set_dir in sets {
        let set = set_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stamp = stamp(root, &set_dir)?;
        let at = set_dir.join(bitspng::still::FILE);
        let why = match std::fs::read(&at) {
            Ok(png) => match fresh(&png, &set, &stamp) {
                Ok(()) => {
                    lines.push(format!("{set}: kept ({stamp})"));
                    continue;
                }
                Err(e) => e,
            },
            Err(e) => e.to_string(),
        };
        let d = match drawers.take() {
            Some(d) => d,
            None => build(root)?,
        };
        let tmp = xdir(root).join(format!("animset-still-{set}.ppm"));
        let (rgb, list) = draw(&d, &set_dir, &tmp).map_err(|e| format!("set {set}: no still start picture, the image would ship it without one: {e}"))?;
        crate::util::clear_file(&tmp)?;
        write_whole(&at, &png_of(&rgb, &set, list, &stamp)?)?;
        lines.push(format!("{set}: drawn ({why}; {}, stamp {stamp})", if list { "the kernel's scene with its list" } else { "its boot shader" }));
        drawers = Some(d);
    }
    Ok(lines)
}

pub fn cmd_animset_stills(root: &Path, a: Args) -> Result<(), String> {
    if !a.positionals()?.is_empty() || !a.extra.is_empty() {
        return Err("animset-stills takes no arguments".into());
    }
    for l in ensure(root)? {
        println!("animset-stills: {l}");
    }
    Ok(())
}

#[cfg(test)]
#[path = "animset_stills_tests.rs"]
mod tests;
