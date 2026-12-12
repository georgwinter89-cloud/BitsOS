//! AS-4: the read-back picture becomes the PPM the build makes `boot.png` of only when it is whole and opaque.
use super::{H, W, gpu_nodes, ppm_of};

fn rgba() -> Vec<u8> {
    (0..W * H).flat_map(|i| [i as u8, (i >> 8) as u8, (i >> 16) as u8, 255]).collect()
}

/// An opaque picture is the PPM header and its RGB bytes in order, alpha left out.
#[test]
fn an_opaque_picture_is_its_rgb_bytes_in_order() {
    let px = rgba();
    let ppm = ppm_of(&px).unwrap();
    let head = b"P6\n2560 1440\n255\n";
    assert_eq!(&ppm[..head.len()], head);
    let rgb = &ppm[head.len()..];
    assert_eq!(rgb.len(), (W * H * 3) as usize);
    let want: Vec<u8> = px.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    assert!(rgb == want.as_slice(), "the RGB bytes in the read-back order");
}

/// One pixel that is not opaque refuses the picture and says where it is: the kernel's picture would not be the
/// boot event's first frame over the desktop.
#[test]
fn a_pixel_not_opaque_is_refused_where_it_is() {
    let mut px = rgba();
    px[((3 * W + 7) * 4 + 3) as usize] = 254;
    let e = ppm_of(&px).unwrap_err();
    assert!(e.contains("pixel 7,3 not opaque"), "{e}");
}

/// A read-back of another size is refused, never cut or padded.
#[test]
fn a_picture_of_another_size_is_refused() {
    let px = rgba();
    let e = ppm_of(&px[4..]).unwrap_err();
    assert!(e.contains("bytes read back"), "{e}");
    assert!(ppm_of(&[px.as_slice(), &[0, 0, 0, 255]].concat()).is_err());
}

/// The drawing refuses where a GPU node can be opened: a /dev with dri/card1 (or kfd, or accel) names them, bwrap's
/// own /dev without them names none (Mesa's EGL opens every DRM node even with LIBGL_ALWAYS_SOFTWARE set).
#[test]
fn a_dev_with_gpu_nodes_names_them_and_one_without_names_none() {
    let dev = crate::library::tests::scratch("boot-still-dev");
    std::fs::write(dev.join("null"), b"").unwrap();
    assert_eq!(gpu_nodes(&dev).unwrap(), Vec::<String>::new(), "bwrap's /dev: nothing to open");
    std::fs::create_dir(dev.join("dri")).unwrap();
    assert_eq!(gpu_nodes(&dev).unwrap(), Vec::<String>::new(), "an empty dri/");
    std::fs::write(dev.join("dri/card1"), b"").unwrap();
    std::fs::write(dev.join("kfd"), b"").unwrap();
    assert_eq!(gpu_nodes(&dev).unwrap(), ["dri/card1", "kfd"]);
    std::fs::create_dir(dev.join("accel")).unwrap();
    assert_eq!(gpu_nodes(&dev).unwrap(), ["accel", "dri/card1", "kfd"]);
}
