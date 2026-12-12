//! The still pictures' stamp, freshness and file checks; drawing them is `cargo xtask animset-stills` itself (it
//! builds bitscomp and the console's example, which no unit test does).
use super::*;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xtask-animset-stills-{}-{name}", std::process::id()));
    crate::util::unstick(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A root with one set `x` and every drawer as a small file.
fn root_with_set(name: &str) -> PathBuf {
    let root = scratch(name);
    let set = root.join(SETS).join("x");
    std::fs::create_dir_all(&set).unwrap();
    std::fs::write(set.join("set.json"), "{}").unwrap();
    std::fs::write(set.join("boot.frag"), "void main() {}").unwrap();
    for d in DRAWERS {
        let p = root.join(d);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, d.as_bytes()).unwrap();
    }
    root
}

/// A still picture is drawn again when its set or its drawing code changed, not because of itself.
#[test]
fn the_stamp_follows_the_sets_files_and_the_drawers_but_not_the_picture() {
    let root = root_with_set("stamp");
    let set = root.join(SETS).join("x");
    let one = stamp(&root, &set).unwrap();
    assert_eq!(one.len(), 16);
    std::fs::write(set.join(bitspng::still::FILE), "a picture").unwrap();
    assert_eq!(stamp(&root, &set).unwrap(), one, "the picture is no input of itself");
    std::fs::write(set.join("boot.frag"), "void main() { }").unwrap();
    let two = stamp(&root, &set).unwrap();
    assert_ne!(two, one, "a shader of the set");
    std::fs::write(root.join(DRAWERS[0]), "changed").unwrap();
    assert_ne!(stamp(&root, &set).unwrap(), two, "the drawing code");
    std::fs::remove_file(root.join(DRAWERS[1])).unwrap();
    assert!(stamp(&root, &set).is_err(), "a drawer that is gone is an error, not a smaller stamp");
    crate::util::unstick(&root);
}

/// The stamp names paths relative to the tree: another worktree of the same content keeps the picture, a file moved
/// within the set draws it again; `mesa` names the host's Mesa build by its library, "none" without one.
#[test]
fn the_stamp_is_the_trees_content_not_its_place() {
    let (a, b) = (root_with_set("place-a"), root_with_set("place-b"));
    let one = stamp(&a, &a.join(SETS).join("x")).unwrap();
    assert_eq!(stamp(&b, &b.join(SETS).join("x")).unwrap(), one, "the same content in another worktree");
    let set = b.join(SETS).join("x");
    std::fs::create_dir_all(set.join("more")).unwrap();
    std::fs::rename(set.join("boot.frag"), set.join("more/boot.frag")).unwrap();
    assert_ne!(stamp(&b, &set).unwrap(), one, "a file of the set moved");
    let lib = scratch("mesa");
    assert_eq!(mesa(&lib).unwrap(), "none");
    std::fs::write(lib.join("libgallium-26.3.1-arch3.5.so"), "").unwrap();
    std::fs::write(lib.join("libGLX_mesa.so"), "").unwrap();
    assert_eq!(mesa(&lib).unwrap(), "libgallium-26.3.1-arch3.5.so");
    for d in [a, b, lib] {
        crate::util::unstick(&d);
    }
}

/// A picture is kept only when it is its set's, made from the same inputs, and passes the kernel's rule.
#[test]
fn a_picture_is_fresh_only_for_its_set_and_stamp() {
    let rgb = vec![7u8; 2560 * 1440 * 3];
    let png = png_of(&rgb, "absicht", true, "0123456789abcdef").unwrap();
    assert_eq!(fresh(&png, "absicht", "0123456789abcdef"), Ok(()));
    assert!(fresh(&png, "absicht", "fedcba9876543210").unwrap_err().contains("made from other inputs"));
    assert_eq!(fresh(&png, "licht", "0123456789abcdef").unwrap_err(), "the picture of another set");
    assert_eq!(fresh(b"not a png", "absicht", "0").unwrap_err(), "no PNG signature");
    assert!(png_of(&rgb[3..], "absicht", true, "0").is_err(), "a short picture is refused, never cut");
    let p = bitspng::still::check(&png, "absicht").unwrap().0;
    assert_eq!(p.rgb().unwrap(), rgb);
}

/// Only a whole 2560x1440 PPM from the drawers is taken.
#[test]
fn only_a_2560x1440_ppm_is_taken() {
    let mut ppm = b"P6\n2560 1440\n255\n".to_vec();
    ppm.resize(ppm.len() + 2560 * 1440 * 3, 5);
    assert_eq!(ppm_rgb(&ppm).unwrap().len(), 2560 * 1440 * 3);
    assert!(ppm_rgb(&ppm[..ppm.len() - 1]).is_err());
    assert!(ppm_rgb(b"P6\n1920 1080\n255\n").is_err());
    assert!(ppm_rgb(b"P5\n2560 1440\n255\n").is_err());
}

/// A tree without sets (a test's root) has nothing to draw; a fresh picture is kept without building anything.
#[test]
fn fresh_pictures_are_kept_and_no_sets_is_nothing() {
    let empty = scratch("empty");
    assert_eq!(ensure(&empty).unwrap(), Vec::<String>::new());
    crate::util::unstick(&empty);
    let root = root_with_set("kept");
    let set = root.join(SETS).join("x");
    let s = stamp(&root, &set).unwrap();
    let png = png_of(&vec![1u8; 2560 * 1440 * 3], "x", false, &s).unwrap();
    std::fs::write(set.join(bitspng::still::FILE), &png).unwrap();
    assert_eq!(ensure(&root).unwrap(), vec![format!("x: kept ({s})")]);
    assert_eq!(std::fs::read(set.join(bitspng::still::FILE)).unwrap(), png, "a kept picture is not written again");
    crate::util::unstick(&root);
}
