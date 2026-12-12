//! The prepared pairing goes only into an image that asks for it, and every release path refuses a tree with it.
use super::*;
use crate::image::{Artefacts, BuildOpts, ImageOpts, make_image_from};

fn lines(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// A prepared image's CONFIG adds mcp=service (refusing kernel and both) and a data volume of a valid size.
#[test]
fn the_config_of_a_prepared_image_is_the_services_with_a_data_volume() {
    assert_eq!(config(&lines(&["token=t", "mcp_port=8765"])).unwrap(), (lines(&["token=t", "mcp_port=8765", "mcp=service"]), Some(64)));
    assert_eq!(config(&lines(&["mcp=service", "data_img_mb=256"])).unwrap(), (lines(&["mcp=service", "data_img_mb=256"]), Some(256)));
    assert_eq!(config(&lines(&["data_img_mb=0"])).unwrap().1, None, "/data on a window: the pairing only");
    assert!(config(&lines(&["mcp=kernel"])).unwrap_err().contains("mcp=service"));
    assert!(config(&lines(&["mcp=both"])).unwrap_err().contains("mcp=service"));
    assert!(config(&lines(&["data_img_mb=8"])).unwrap_err().contains("32 to 4095"));
    assert!(config(&lines(&["data_img_mb=x"])).unwrap_err().contains("32 to 4095"));
}

/// A release tree with a prepared key folder or data volume is refused, a plain one taken.
#[test]
fn a_tree_with_a_key_folder_or_a_data_volume_is_refused() {
    let d = std::env::temp_dir().join(format!("xt-refuse-prepared-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("BITSOS2/SYS/1")).unwrap();
    assert_eq!(refuse_prepared(&d), Ok(()), "a release's tree");
    std::fs::create_dir_all(d.join("BITSOS2/mcp/paired")).unwrap();
    std::fs::write(d.join("BITSOS2/mcp/paired/first.der"), b"x").unwrap();
    let e = refuse_prepared(&d).unwrap_err();
    assert!(e.contains("BITSOS2/mcp is there") && !e.contains("QEMU test image"), "{e}");
    std::fs::write(d.join("BITSOS2/mcp").join(MARKER), MARKER_TEXT).unwrap();
    assert!(refuse_prepared(&d).unwrap_err().contains("QEMU test image"), "the marker is named");
    std::fs::remove_dir_all(d.join("BITSOS2/mcp")).unwrap();
    std::fs::write(d.join("BITSOS2/data.img"), b"").unwrap();
    assert!(refuse_prepared(&d).unwrap_err().contains("BITSOS2/data.img is there"));
    std::fs::remove_file(d.join("BITSOS2/data.img")).unwrap();
    std::os::unix::fs::symlink("/nowhere", d.join("BITSOS2/data.img")).unwrap();
    assert!(refuse_prepared(&d).is_err(), "a dangling link counts too");
    let _ = std::fs::remove_dir_all(&d);
}

/// Made with the real test keys, the real data-volume maker and mtools, in this tree's target/xtask: the prepared
/// image carries the pairing and the data volume, the same image without the flag carries none of it.
#[test]
fn only_an_image_that_asks_for_it_carries_the_pairing() {
    crate::util::need_tools("only_an_image_that_asks_for_it_carries_the_pairing", &[("node", "nodejs"), ("mkfs.fat", "dosfstools"), ("mcopy", "mtools"), ("mtype", "mtools"), ("sha256sum", "coreutils")]);
    let root = crate::util::root();
    let tmp = std::env::temp_dir().join(format!("xt-pair-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    for (f, b) in [("k", &b"KERNEL-BYTES"[..]), ("b.efi", b"MZ"), ("prog", b"\x7fELFxx")] {
        std::fs::write(tmp.join(f), b).unwrap();
    }
    let art = Artefacts { kernel: tmp.join("k"), bitsboot: tmp.join("b.efi"), programs: vec![("prog".into(), tmp.join("prog"))], stick: vec![] };
    let name = format!("xt-pair-{}", std::process::id());
    let mut o = ImageOpts { name: name.clone(), generation: 1, config_extra: lines(&["token=t", "mcp_port=8765"]), build: BuildOpts::default(), test_pairing: true };
    let img = make_image_from(&root, &o, &art).unwrap();
    let esp = xdir(&root).join(format!("esp-{name}"));
    let store = store(&root);
    for f in ["server.key", "server.crt", "paired/first.der", "confirmed"] {
        assert_eq!(std::fs::read(esp.join("BITSOS2/mcp").join(f)).unwrap(), std::fs::read(store.join("stick").join(f)).unwrap(), "{f}");
    }
    assert_eq!(std::fs::read(store.join("pins/127.0.0.1.der")).unwrap(), std::fs::read(store.join("stick/server.crt")).unwrap(), "the store pins the image's key");
    // W65-1: the second key is paired, pinned like the first, and neither confirmed nor granted.
    let second = esp.join("BITSOS2/mcp/paired/second.der");
    assert_eq!(std::fs::read(&second).unwrap(), std::fs::read(store.join("stick/paired/second.der")).unwrap());
    assert_eq!(std::fs::read(store.join("ungranted/pins/127.0.0.1.der")).unwrap(), std::fs::read(store.join("stick/server.crt")).unwrap());
    let sha = |f: &Path| String::from_utf8_lossy(&Command::new("sha256sum").arg(f).output().unwrap().stdout).split(' ').next().unwrap().to_string();
    let confirmed = std::fs::read_to_string(esp.join("BITSOS2/mcp/confirmed")).unwrap();
    assert_eq!(confirmed, format!("{}\n", sha(&esp.join("BITSOS2/mcp/paired/first.der"))), "only the first key is confirmed");
    assert_ne!(sha(&second), sha(&esp.join("BITSOS2/mcp/paired/first.der")));
    // The grant names the confirmed key only (testdata reads it back and refuses any other list).
    assert_eq!(client(&esp.join("BITSOS2/mcp")).unwrap(), confirmed.trim());
    assert_eq!(std::fs::metadata(esp.join("BITSOS2/data.img")).unwrap().len(), 64 << 20);
    let mtype = |f: &str| String::from_utf8_lossy(&Command::new("mtype").arg("-i").arg(&img).arg(f).output().unwrap().stdout).into_owned();
    assert!(mtype("::/BITSOS2/CONFIG.TXT").contains("\nmcp=service\n"));
    assert_eq!(mtype("::/BITSOS2/mcp/confirmed"), std::fs::read_to_string(store.join("stick/confirmed")).unwrap());
    assert!(refuse_prepared(&esp).unwrap_err().contains("QEMU test image"));
    // The same name without the flag: the tree is made anew, nothing of the pairing stays (host/desk/build.sh's case).
    o.test_pairing = false;
    let img = make_image_from(&root, &o, &art).unwrap();
    assert_eq!(refuse_prepared(&esp), Ok(()));
    let top = String::from_utf8_lossy(&Command::new("mdir").args(["-b", "-i"]).arg(&img).arg("::/BITSOS2").output().unwrap().stdout).to_lowercase();
    assert!(!top.contains("mcp") && !top.contains("data.img"), "{top}");
    assert!(!mtype("::/BITSOS2/CONFIG.TXT").contains("mcp="));
    let _ = std::fs::remove_dir_all(&esp);
    let _ = std::fs::remove_file(&img);
    let _ = std::fs::remove_dir_all(&tmp);
}
