//! AS-4: the set absicht's still start picture (its `boot` is `still`: the start screen stands, the design v2 scene
//! the kernel drew before the sets). Today's scene computed by the kernel's own code (`bootdraw`, integer only), bare
//! of its live parts (step rows, status line, progress block, header label): the kernel draws those over the picture
//! as before, so the screen is today's to the pixel. Written as a PPM (P6) to the path given; `cargo xtask
//! animset-stills` makes the PNG of it.

use console::bootdraw::{Ground, SCENE_H, SCENE_W, Scene, View};
use console::bootsteps::Steps;

fn main() {
    let Some(out) = std::env::args().nth(1) else {
        eprintln!("usage: boot_still OUT.ppm");
        std::process::exit(2);
    };
    let Some(scene) = Scene::with(SCENE_W, SCENE_H, Ground::Scene, false) else {
        eprintln!("boot_still: no scene: the boot screen's pictures were not made (the fonts were missing at build time)");
        std::process::exit(1);
    };
    let mut f = display::RamFrame::new(SCENE_W, SCENE_H);
    scene.draw_all(&mut f, &View::of(&Steps::new()));
    let mut ppm = format!("P6\n{SCENE_W} {SCENE_H}\n255\n").into_bytes();
    ppm.extend(f.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
    if let Err(e) = std::fs::write(&out, ppm) {
        eprintln!("boot_still: {out}: {e}");
        std::process::exit(1);
    }
}
