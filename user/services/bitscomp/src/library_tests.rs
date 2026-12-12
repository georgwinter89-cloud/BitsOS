use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;
use crate::icon_png;

/// A fresh scratch folder under the target dir (never outside the worktree).
pub(crate) fn scratch(name: &str) -> PathBuf {
    let target = option_env!("CARGO_TARGET_DIR").map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target"), PathBuf::from);
    let d = target.join("pk-l1a-tests").join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub(crate) fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

pub(crate) fn script(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    write(p, "#!/bin/sh\nexit 0\n");
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub(crate) fn desktop(name: &str, exec: &str, extra: &str) -> String {
    format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n{extra}")
}

#[test]
fn german_order_puts_umlauts_with_their_letter() {
    let mut v = vec!["Birne", "Ärger", "Apfel", "Opa", "Öl", "Obst", "zebra", "Straße", "Strasse2", "über"];
    v.sort_by(|a, b| order(a, b));
    assert_eq!(v, ["Apfel", "Ärger", "Birne", "Obst", "Öl", "Opa", "Straße", "Strasse2", "über", "zebra"]);
    assert_eq!(fold("Straße"), "strasse");
    assert_eq!(fold("ÄÖÜ"), "aou");
    assert_eq!(letter("äpfel"), 'Ä');
    assert_eq!(letter("ßtest"), 'ß');
    assert_eq!(letter(""), '?');
}

pub(crate) fn png(w: u32, h: u32, colour: u8, depth: u8, rows: &[u8], extra: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let chunk = |out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&icon_png::crc32(&c).to_be_bytes());
    };
    let mut out = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    let mut ih = Vec::new();
    ih.extend_from_slice(&w.to_be_bytes());
    ih.extend_from_slice(&h.to_be_bytes());
    ih.extend_from_slice(&[depth, colour, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ih);
    for (k, d) in extra {
        chunk(&mut out, k, d);
    }
    chunk(&mut out, b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(rows, 6));
    chunk(&mut out, b"IEND", &[]);
    out
}

#[test]
fn png_colour_types_filters_and_refusals() {
    // 2x2 RGBA, the rows with filters Sub and Paeth.
    let rows = [1, 10, 20, 30, 255, 5, 5, 5, 0, 4, 1, 2, 3, 129, 0, 0, 0, 0];
    let img = icon_png::decode(&png(2, 2, 6, 8, &rows, &[])).unwrap();
    assert_eq!(img.px, [10, 20, 30, 255, 15, 25, 35, 255, 11, 22, 33, 128, 15, 25, 35, 128]);
    // Palette 2 bits with tRNS; grey 1 bit; grey+alpha; RGB 16 bits with a transparent colour.
    let pal = icon_png::decode(&png(3, 1, 3, 2, &[0, 0b0001_1000], &[(b"PLTE", vec![1, 2, 3, 4, 5, 6, 7, 8, 9]), (b"tRNS", vec![0, 99])])).unwrap();
    assert_eq!(pal.px, [1, 2, 3, 0, 4, 5, 6, 99, 7, 8, 9, 255]);
    let grey = icon_png::decode(&png(3, 1, 0, 1, &[0, 0b1010_0000], &[])).unwrap();
    assert_eq!(grey.px, [255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255]);
    let ga = icon_png::decode(&png(1, 1, 4, 8, &[0, 7, 9], &[])).unwrap();
    assert_eq!(ga.px, [7, 7, 7, 9]);
    let rgb16 = icon_png::decode(&png(2, 1, 2, 16, &[0, 1, 2, 3, 4, 5, 6, 9, 9, 9, 9, 9, 9], &[(b"tRNS", vec![1, 2, 3, 4, 5, 6])])).unwrap();
    assert_eq!(rgb16.px, [1, 3, 5, 0, 9, 9, 9, 255]);
    // Refused with a reason.
    let good = png(2, 2, 6, 8, &rows, &[]);
    assert!(icon_png::decode(&good[..good.len() - 20]).is_err(), "truncated");
    let mut crc = good.clone();
    crc[40] ^= 1;
    assert!(icon_png::decode(&crc).unwrap_err().contains("CRC"));
    let mut inter = png(1, 1, 6, 8, &[0, 1, 2, 3, 4], &[]);
    inter[28] = 1;
    let c = icon_png::crc32(&inter[12..29]).to_be_bytes();
    inter[29..33].copy_from_slice(&c);
    assert!(icon_png::decode(&inter).unwrap_err().contains("Adam7"));
    assert!(icon_png::decode(&png(1025, 1, 6, 8, &[], &[])).unwrap_err().contains("larger"));
    assert!(icon_png::decode(&png(1, 1, 6, 8, &[9, 0, 0, 0, 0], &[])).unwrap_err().contains("filter"));
    assert!(icon_png::decode(&png(2, 1, 6, 8, &[0, 1, 2, 3, 4], &[])).is_err(), "too little data");
    assert!(icon_png::decode(&png(1, 1, 3, 8, &[0, 0], &[])).unwrap_err().contains("PLTE"));
    assert!(icon_png::decode(b"GIF89a").is_err());
    // Hostile sizes: more image data than the header allows (the inflate is bounded), an unknown critical chunk.
    let mut long = rows.to_vec();
    long.extend_from_slice(&[0; 4096]);
    assert!(icon_png::decode(&png(2, 2, 6, 8, &long, &[])).is_err(), "more data than 2x2");
    assert!(icon_png::decode(&png(2, 2, 6, 8, &rows, &[(b"ABCD", vec![1])])).unwrap_err().contains("critical"));
    assert!(icon_png::decode(&png(2, 2, 6, 8, &rows, &[(b"abCD", vec![1])])).is_ok(), "an ancillary chunk is skipped");
}

#[test]
fn icons_scale_to_the_tile_premultiplied() {
    // 2x2: white opaque, black opaque, transparent, half-transparent red -> 1x1.
    let img = icon_png::Rgba { w: 2, h: 2, px: vec![255, 255, 255, 255, 0, 0, 0, 255, 9, 9, 9, 0, 255, 0, 0, 128] };
    let t = icon_png::to_tile(&img, 1);
    let px = t.px[0];
    assert_eq!((px >> 24, (px >> 16) & 255, (px >> 8) & 255, px & 255), (160, 96, 64, 64));
    let wide = icon_png::Rgba { w: 4, h: 2, px: vec![255; 32] };
    let t = icon_png::to_tile(&wide, 4);
    assert_eq!((t.w, t.h), (4, 4));
    assert_eq!(t.px[0], 0, "letterboxed above");
    assert_eq!(t.px[4], 0xffff_ffff);
    let up = icon_png::to_tile(&icon_png::Rgba { w: 1, h: 1, px: vec![0, 0, 255, 255] }, 128);
    assert!(up.px.iter().all(|&p| p == 0xff00_00ff) && up.px.len() == 128 * 128);
}

/// Every PNG of the build host's hicolor 128x128 against Python's zlib reference (tools/png_ref.py in this crate).
#[test]
fn png_corpus_matches_the_python_reference() {
    let dir = scratch("png-corpus");
    for e in std::fs::read_dir("/usr/share/icons/hicolor/128x128/apps").expect("the build host has hicolor 128x128").flatten() {
        if e.path().extension().is_some_and(|x| x == "png") {
            let _ = std::fs::copy(e.path(), dir.join(e.file_name()));
        }
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/png_ref.py");
    let out = std::process::Command::new("python3").arg("-I").arg(&script).arg(&dir).output().expect("python3 runs the reference");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let copied = super::files_with(&dir, "png").len();
    let (mut same, mut not_counted) = (0, 0);
    for l in String::from_utf8(out.stdout).unwrap().lines() {
        let f: Vec<&str> = l.split('\t').collect();
        let bytes = std::fs::read(dir.join(f[0])).unwrap();
        let mine = icon_png::decode(&bytes);
        if f[1] == "-" {
            not_counted += 1;
            assert!(mine.is_err(), "{}: the reference refuses it ({}), the decoder read it", f[0], f[2]);
            continue;
        }
        let img = mine.unwrap_or_else(|e| panic!("{}: {e}", f[0]));
        assert_eq!((img.w.to_string(), img.h.to_string(), checksum(&img.px).to_string()), (f[1].into(), f[2].into(), f[3].into()), "{}", f[0]);
        same += 1;
    }
    println!("png corpus: {copied} files, {same} equal to the reference, {not_counted} not read by the reference (not counted)");
    assert!(same > 0);
    assert_eq!(same + not_counted, copied, "every file is either compared or refused by both");
    let _ = std::fs::remove_dir_all(&dir);
}

/// FNV-1a 64 over the RGBA bytes (png_ref.py computes the same).
fn checksum(px: &[u8]) -> u64 {
    px.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

pub(crate) fn exe(p: &Path) -> bool {
    crate::spawn::executable(p)
}

/// A fake stick bin with two launchers (one without its launcher file), a fake /apps with two programs.
fn fake(root: &Path) -> Roots {
    let (bin, apps) = (root.join("bin"), root.join("apps"));
    script(&bin.join("writerl"));
    write(&bin.join("writer.desktop"), &desktop("Writer", "writerl writer", "Icon=writer\nStartupWMClass=libreoffice-writer\n"));
    write(&bin.join("ghost.desktop"), &desktop("Ghost", "ghost", ""));
    write(&bin.join("terminal.desktop"), &desktop("Stick-Terminal", "writerl", ""));
    write(&bin.join("broken.desktop"), "\u{0}binary");
    // TryExec: one that names nothing is left out, one that is found stays.
    script(&bin.join("tryl"));
    write(&bin.join("tryno.desktop"), &desktop("TryNo", "tryl", "TryExec=does-not-exist\n"));
    write(&bin.join("tryyes.desktop"), &desktop("TryYes", "tryl", "TryExec=tryl\n"));
    // The icon is a symlink loop: refused by metadata, the fallback shows.
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink("writer.png", bin.join("writer.png")).unwrap();
    // Package "jq": a manifest program only (a view-layout tree, usr/ at the top); package "foot": a .desktop file
    // and hicolor icons in its root tree.
    script(&apps.join("jq/1.0/usr/bin/jq"));
    write(&apps.join("jq/1.0/manifest.toml"), "format = 1\nname = \"jq\"\nprogram = \"usr/bin/jq\"\n[[file]]\npath = \"x\"\n");
    std::os::unix::fs::symlink("1.0", apps.join("jq/current")).unwrap();
    // Package "flat": its program in the tree's own bin/, which bitsrun's view does not show (its /bin is usr/bin).
    script(&apps.join("flat/1/bin/flat"));
    write(&apps.join("flat/1/manifest.toml"), "format = 1\nname = \"flat\"\nprogram = \"bin/flat\"\n");
    std::os::unix::fs::symlink("1", apps.join("flat/current")).unwrap();
    let r = apps.join("foot/2/root");
    script(&r.join("usr/bin/foot"));
    write(&r.join("usr/share/applications/terminal.desktop"), &desktop("Fuß-Terminal", "foot %U", "Icon=foot\nKeywords=shell;\n"));
    write(&r.join("usr/share/applications/hidden.desktop"), &desktop("Server", "foot --server", "NoDisplay=true\n"));
    write(&r.join("usr/share/applications/pkgtry.desktop"), &desktop("PkgTry", "foot", "TryExec=nothere\n"));
    let png = std::fs::read(std::fs::read_dir("/usr/share/icons/hicolor/128x128/apps").unwrap().flatten().map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "png") && std::fs::read(p).ok().and_then(|b| icon_png::decode(&b).ok()).is_some()).unwrap()).unwrap();
    for s in ["48x48", "256x256", "512x512"] {
        std::fs::create_dir_all(r.join(format!("usr/share/icons/hicolor/{s}/apps"))).unwrap();
        std::fs::write(r.join(format!("usr/share/icons/hicolor/{s}/apps/foot.png")), &png).unwrap();
    }
    std::os::unix::fs::symlink("2", apps.join("foot/current")).unwrap();
    Roots { bin, apps, path: String::new(), steam: None, wine: None }
}

#[test]
fn sources_duplicates_icons_and_search() {
    let root = scratch("sources");
    let roots = fake(&root);
    let mut s = scan(&roots, &exe);
    let ids: Vec<(&str, String)> = s.index.entries.iter().map(|e| (e.id.as_str(), e.source.word())).collect();
    // Wave 60: the built-in "Datei-Explorer" is first by name (every room has it in the index; the library shows
    // it in a Windows room only, library_view::rows).
    assert_eq!(ids, [("datei-explorer", "builtin".into()), ("einstellungen", "builtin".into()), ("terminal", "package:foot".into()), ("jq", "package:jq".into()),
        ("sofa-modus", "builtin".into()), ("system", "builtin".into()), ("tryyes", "stick".into()), ("writer", "stick".into())], "A-Z by name: Datei-Explorer, Einstellungen, Fuß-Terminal, Jq, Sofa-Modus, System, TryYes, Writer; {:?}", s.notes);
    let notes = s.notes.join("\n");
    assert!(notes.contains("terminal from package:foot wins over stick") && notes.contains("wins over builtin"), "{notes}");
    assert!(notes.contains("ghost") && notes.contains("broken.desktop: refused") && notes.contains("NoDisplay"), "{notes}");
    assert!(notes.contains("tryno.desktop: left out: TryExec does-not-exist not found"), "{notes}");
    assert!(notes.contains("left out: program bin/flat is not in the package"), "a program the view does not show: {notes}");
    assert!(notes.contains("pkgtry.desktop: left out: TryExec nothere is not in the package"), "{notes}");
    // By id, not by place: wave 60's built-in "Datei-Explorer" comes first.
    let foot = s.index.entries.iter().find(|e| e.id == "terminal").unwrap();
    // Started in its own view (bitsrun), the program's path as the view shows it (Georg 16.11.: Brave from the
    // repository ended at once when the desktop started its script outside the view).
    assert_eq!(foot.exec, ["/bin/bitsrun", "--exec", "/usr/bin/foot", "foot"]);
    assert_eq!(foot.program_name(), "", "foot is a terminal: its name says nothing about the window, as before");
    assert_eq!(foot.address, "programm/terminal");
    assert!(matches!(&foot.icon, Icon::Pending(p) if p.ends_with("256x256/apps/foot.png")), "the smallest size >= 128: {:?}", foot.icon);
    let writer = s.index.by_address("programm/writer").unwrap();
    assert_eq!(writer.exec, ["/bin/sh".to_string(), roots.bin.join("writerl").to_string_lossy().into_owned(), "writer".into()]);
    assert!(writer.owns("libreoffice-writer") && !writer.owns("foot"));
    assert_eq!(s.index.by_address("writer").map(|e| e.id.as_str()), Some("writer"));
    assert_eq!(s.index.by_address("einstellungen").map(|e| e.id.as_str()), Some("einstellungen"));
    assert!(s.index.by_address("einstellungen/aussehen").is_none());
    let jq = s.index.by_address("programm/jq").unwrap();
    assert_eq!(jq.exec, ["/bin/bitsrun", "jq"]);
    assert_eq!(jq.program_name(), "jq");
    assert_eq!(jq.icon_state(), "fallback:J (no .desktop file)");
    let mut cache = IconCache::default();
    decode_icons(&mut s.index, &mut cache, &mut s.notes);
    assert!(matches!(&s.index.entries.iter().find(|e| e.id == "terminal").unwrap().icon, Icon::Image(_, a) if a.w == TILE && a.h == TILE));
    let w = s.index.by_address("programm/writer").unwrap();
    assert!(w.icon_state().starts_with("fallback:W ("), "the symlink loop: {}", w.icon_state());
    // Search: name word prefix before inside, GenericName and keywords after, ties A-Z.
    let names = |q: &str| s.index.matches(q).iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    assert_eq!(names("ter"), ["terminal", "writer"], "a word start before inside a word");
    assert_eq!(names("fuss"), ["terminal"]);
    assert_eq!(names("SHELL"), ["terminal"]);
    assert_eq!(names("in"), ["einstellungen", "terminal"]);
    assert_eq!(names("writerl"), ["writer"], "the launcher's file name");
    assert_eq!(names("").len(), 8, "the index's all, wave 60's built-in Datei-Explorer with them");
    assert!(names("zzz").is_empty());
    let lines = Index::lines(&s.index.matches(""));
    assert!(lines.lines().all(|l| l.split('\t').count() == 5), "{lines}");
    // A removed program's icon leaves the cache.
    assert_eq!(cache.map.len(), 1, "foot's PNG (writer's link loop fails before the cache)");
    cache.keep_used(&s.index);
    assert_eq!(cache.map.len(), 1, "foot's icon is still used");
    s.index.entries.retain(|e| e.id != "terminal");
    cache.keep_used(&s.index);
    assert_eq!(cache.map.len(), 0, "foot's program is gone, so is its icon");
    let _ = std::fs::remove_dir_all(&root);
}

/// `Hidden=true` deletes the id (spec): a lower source's entry of that id goes as well; Terminal=true runs in foot.
#[test]
fn hidden_masks_lower_sources_and_terminal_programs_run_in_foot() {
    let root = scratch("hidden");
    let (bin, apps) = (root.join("bin"), root.join("apps"));
    script(&bin.join("edl"));
    write(&bin.join("ed.desktop"), &desktop("Ed", "edl", "Terminal=true\n"));
    write(&bin.join("vi.desktop"), &desktop("Vi", "edl", "Terminal=true\n"));
    write(&apps.join("p/1/usr/share/applications/vi.desktop"), &desktop("Vi", "vi", "Hidden=true\n"));
    std::os::unix::fs::symlink("1", apps.join("p/current")).unwrap();
    write(&bin.join("einstellungen.desktop"), &desktop("X", "edl", "Hidden=true\n"));
    let s = scan(&Roots { bin: bin.clone(), apps, path: String::new(), steam: None, wine: None }, &exe);
    let ids: Vec<&str> = s.index.entries.iter().map(|e| e.id.as_str()).collect();
    // Wave 60: the built-in "Datei-Explorer" is in the index too.
    assert_eq!(ids, ["datei-explorer", "ed", "sofa-modus", "system", "terminal"], "{:?}", s.notes);
    let notes = s.notes.join("\n");
    assert!(notes.contains("vi from stick left out: Hidden=true in package:p"), "{notes}");
    assert!(notes.contains("einstellungen from builtin left out: Hidden=true in stick"), "{notes}");
    let ed = s.index.entries.iter().find(|e| e.id == "ed").unwrap();
    let mut want: Vec<String> = crate::terminal::TERMINAL.iter().map(|s| s.to_string()).collect();
    want.extend(["--app-id=ed".to_string(), "/bin/sh".to_string(), bin.join("edl").to_string_lossy().into_owned()]);
    assert_eq!(ed.argv(), want);
    assert!(ed.owns("ed") && !ed.owns("foot"), "its own foot window is ed's, another terminal is not");
    let sofa = s.index.entries.iter().find(|e| e.id == "sofa-modus").unwrap();
    assert_eq!(sofa.argv(), sofa.exec, "a program that is no terminal program starts as it is");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn icon_names_with_an_extension_and_xpm() {
    let root = scratch("iconext");
    write(&root.join("pix/app.png"), "x");
    write(&root.join("pix/old.xpm"), "x");
    let pix = [root.join("pix")];
    assert_eq!(find_icon("app.png", None, &[], &pix), Ok(root.join("pix/app.png")));
    assert_eq!(find_icon("old.xpm", None, &[], &pix), Err("XPM only (not read)".into()));
    assert_eq!(find_icon("/x/y.xpm", None, &[], &pix), Err("XPM only (not read)".into()));
    let _ = std::fs::remove_dir_all(&root);
}

/// The watch: a program added to the fake /apps shows up, a removed one goes, without a restart.
#[test]
fn programs_added_and_removed_while_watched() {
    use smithay::reexports::calloop::EventLoop;
    let root = scratch("watch");
    let roots = fake(&root);
    let mut ev: EventLoop<'static, Option<Arc<Index>>> = EventLoop::try_new().unwrap();
    start(&ev.handle(), roots.clone(), |d: &mut Option<Arc<Index>>, ix| *d = Some(ix)).unwrap();
    let mut data: Option<Arc<Index>> = None;
    let mut until = |data: &mut Option<Arc<Index>>, what: &str, ok: &dyn Fn(&Index) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while !data.as_ref().is_some_and(|i| ok(i)) {
            assert!(Instant::now() < end, "no index with {what} in 10 s: {:?}", data.as_ref().map(|i| i.entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>()));
            ev.dispatch(Duration::from_millis(50), data).unwrap();
        }
    };
    // Wave 60: eight with the built-in "Datei-Explorer".
    until(&mut data, "the eight entries", &|i| i.entries.len() == 8);
    // A view-layout tree (usr/ at the top), as bitsrun starts it.
    script(&roots.apps.join("htop/3/usr/bin/htop"));
    write(&roots.apps.join("htop/3/manifest.toml"), "program = \"usr/bin/htop\"\n");
    std::os::unix::fs::symlink("3", roots.apps.join("htop/current")).unwrap();
    until(&mut data, "htop added", &|i| i.by_address("programm/htop").is_some());
    std::fs::remove_file(roots.apps.join("jq/current")).unwrap();
    until(&mut data, "jq removed", &|i| i.by_address("programm/jq").is_none());
    // A program folder deleted and made again is watched again (the folders go to the main loop after every scan).
    std::fs::remove_dir_all(roots.apps.join("htop")).unwrap();
    until(&mut data, "htop removed", &|i| i.by_address("programm/htop").is_none());
    std::fs::create_dir_all(roots.apps.join("htop")).unwrap();
    script(&roots.apps.join("htop/4/usr/bin/htop"));
    write(&roots.apps.join("htop/4/manifest.toml"), "program = \"usr/bin/htop\"\n");
    std::os::unix::fs::symlink("4", roots.apps.join("htop/current")).unwrap();
    until(&mut data, "htop back through its new folder's watch", &|i| i.by_address("programm/htop").is_some());
    std::fs::remove_file(roots.bin.join("writerl")).unwrap();
    until(&mut data, "writer's launcher gone", &|i| i.by_address("programm/writer").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn program_name_sees_through_wrappers() {
    let mut e = Index::builtin().entries.into_iter().find(|e| e.id == "terminal").unwrap();
    let name = |e: &mut Entry, exec: &[&str]| {
        e.exec = exec.iter().map(|s| s.to_string()).collect();
        e.program_name().to_string()
    };
    assert_eq!(name(&mut e, &["env", "GDK_BACKEND=wayland", "-u", "X", "/usr/bin/gimp", "%U"]), "gimp");
    assert_eq!(name(&mut e, &["/usr/bin/flatpak", "run", "--branch=stable", "org.gnome.Maps"]), "org.gnome.Maps");
    assert_eq!(name(&mut e, &["/bin/sh", "/stick/brave"]), "brave");
    assert_eq!(name(&mut e, &["sh", "-c", "exec x"]), "", "a shell line says nothing about its program");
    for generic in [&["java", "-jar", "a.jar"][..], &["python3", "x.py"], &["electron25", "app"], &["env", "node", "a.js"], &[]] {
        assert_eq!(name(&mut e, generic), "", "{generic:?}");
    }
    e.address = "programm/tool".into();
    e.wm_class.clear();
    e.exec = vec!["java".into(), "-jar".into(), "tool.jar".into()];
    assert!(!e.owns("java"), "a minimised window of another java program is not this one's");
    e.exec = vec!["env".into(), "A=1".into(), "gimp".into()];
    assert!(e.owns("gimp") && e.owns("tool"));
}

/// GM-6b: Steam's installed games as the index's fourth source (sofa-mode.md 3.1, 3.3), from a fixture root.
#[test]
fn steam_games_are_the_fourth_source() {
    let d = crate::sofa_model::tests::scratch("steam-source");
    let roots = crate::sofa_model::tests::roots(&d);
    let s = scan(&roots, &|p: &Path| p.is_file());
    let steam: Vec<&Entry> = s.index.entries.iter().filter(|e| matches!(e.source, Source::Steam(_))).collect();
    let ids: Vec<&str> = steam.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["steam-900001", "steam-1044720", "steam-900002", "steam-900003", "steam-32360"], "A-Z among all; no tool, not the one being removed");
    assert!(s.notes.iter().any(|n| n.contains("steam-900004") && n.contains("not installed")), "{:?}", s.notes);
    let ff = steam.iter().find(|e| e.id == "steam-1044720").unwrap();
    assert_eq!((ff.address.as_str(), ff.categories.clone(), ff.wm_class.as_str()), ("programm/steam-1044720", vec!["Game".to_string()], "steam_app_1044720"));
    assert_eq!(ff.source, Source::Steam(crate::library_steam::Steam { appid: 1044720, proton: true, last_played: (crate::sofa_model::tests::NOW - 7200) as u64, size: 12_500_000_000, loading: false }));
    assert_eq!(ff.source.word(), "steam:proton");
    assert_eq!(ff.exec, vec!["/bin/sh".to_string(), roots.bin.join("steam").display().to_string(), "steam://rungameid/1044720".into()]);
    // Its windows are its X11 class's, never Steam's own.
    assert!(ff.owns("steam_app_1044720"));
    assert!(!ff.owns("steam") && !ff.owns("steamwebhelper"));
    assert!(s.index.entries.iter().find(|e| e.id == "steam").is_some_and(|e| e.owns("steam")));
    assert!(s.dirs.contains(&roots.steam.as_ref().unwrap().join("steamapps")), "steamapps/ is watched: {:?}", s.dirs);
    // No Steam: no games, and the nearest folder that is there is watched for it to come.
    let none = Roots { steam: Some(d.join("kein/Steam")), ..roots.clone() };
    let s = scan(&none, &|p: &Path| p.is_file());
    assert!(!s.index.entries.iter().any(|e| matches!(e.source, Source::Steam(_))));
    assert!(s.dirs.contains(&d), "{:?}", s.dirs);
    assert!(!s.notes.iter().any(|n| n.starts_with("steam:")), "a missing Steam is no problem: {:?}", s.notes);
    // Without the stick's launcher the games start `steam` from PATH.
    std::fs::remove_file(roots.bin.join("steam.desktop")).unwrap();
    let s = scan(&roots, &|p: &Path| p.is_file());
    let mi = s.index.entries.iter().find(|e| e.id == "steam-32360").unwrap();
    assert_eq!(mi.exec, vec!["steam".to_string(), "steam://rungameid/32360".into()]);
}

#[test]
fn brave_from_the_repositories_is_the_sticks_one_tile() {
    // BR-9: the stick's `brave` launcher and brave-bin's brave-browser.desktop are one program: one tile "Brave",
    // id brave (the sofa's tiles and pinned programm/brave name it), started through bitsrun.
    let root = scratch("twin");
    let (bin, apps) = (root.join("bin"), root.join("apps"));
    script(&bin.join("brave"));
    write(&bin.join("brave.desktop"), &desktop("Brave", "brave", "StartupWMClass=brave-browser\n"));
    let roots = Roots { bin: bin.clone(), apps: apps.clone(), path: String::new(), steam: None, wine: None };
    let only_stick = scan(&roots, &exe);
    let e = only_stick.index.by_address("programm/brave").unwrap();
    assert_eq!((e.source.word(), e.exec[0].as_str()), ("stick".into(), "/bin/sh"), "without the package: the stick's Brave");
    let r = apps.join("brave-bin/e0_1.98.1-1+1/root");
    script(&r.join("usr/bin/brave"));
    script(&r.join("opt/brave-bin/brave"));
    write(&r.join("usr/share/applications/brave-browser.desktop"), &desktop("Brave", "brave %U", "StartupWMClass=brave-browser\nCategories=Network;WebBrowser;\n"));
    std::os::unix::fs::symlink("e0_1.98.1-1+1", apps.join("brave-bin/current")).unwrap();
    let s = scan(&roots, &exe);
    let braves: Vec<_> = s.index.entries.iter().filter(|e| e.name == "Brave").collect();
    assert_eq!(braves.len(), 1, "one Brave tile: {:?}", s.index.entries.iter().map(|e| (&e.id, &e.name)).collect::<Vec<_>>());
    let b = braves[0];
    assert_eq!((b.id.as_str(), b.address.as_str(), b.source.word()), ("brave", "programm/brave", "package:brave-bin".into()));
    assert_eq!(b.exec, ["/bin/bitsrun", "--exec", "/usr/bin/brave", "brave-bin"]);
    assert!(b.owns("brave-browser"), "its windows are this tile's");
    assert!(s.notes.iter().any(|n| n == "brave from package:brave-bin wins over stick"), "{:?}", s.notes);
    assert!(s.index.by_address("programm/brave-browser").is_none());
    std::fs::remove_dir_all(&root).unwrap();
}

/// An installed Discord has a tile: links inside a package are followed from its root as bitsrun's view will, the
/// start keeps the link's path, and a link out of the root, a loop or a dangling link leaves the entry out with a note
#[test]
fn links_inside_a_package_are_followed_as_bitsruns_view_does() {
    let symlink = |to: &str, at: PathBuf| {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(to, at)
    };
    let root = scratch("links");
    let (bin, apps) = (root.join("bin"), root.join("apps"));
    std::fs::create_dir_all(&bin).unwrap();
    let pkg = |name: &str, exec: &str, extra: &str| {
        let r = apps.join(format!("{name}/1/root"));
        write(&r.join(format!("usr/share/applications/{name}.desktop")), &desktop(name, exec, extra));
        if !apps.join(format!("{name}/current")).exists() {
            symlink("1", apps.join(format!("{name}/current"))).unwrap();
        }
        r
    };
    // Discord as Arch ships it: usr/bin/discord -> /usr/share/discord/discord, absolute.
    let r = pkg("discord", "/usr/bin/discord", "Icon=discord\n");
    script(&r.join("usr/share/discord/discord"));
    symlink("/usr/share/discord/discord", r.join("usr/bin/discord")).unwrap();
    // A relative link, a chain through a linked folder, TryExec through a link.
    let r = pkg("rel", "rel", "TryExec=/usr/bin/rel\n");
    script(&r.join("usr/share/rel/rel"));
    symlink("../share/rel/rel", r.join("usr/bin/rel")).unwrap();
    let r = pkg("chain", "chain", "");
    script(&r.join("opt/chain-3/run"));
    symlink("chain-3", r.join("opt/chain")).unwrap();
    symlink("/opt/chain/run", r.join("usr/bin/chain-real")).unwrap();
    symlink("chain-real", r.join("usr/bin/chain")).unwrap();
    // Refused: out of the root (absolute to the host's /etc does not exist in the root; climbing does not count).
    let r = pkg("out", "out", "");
    symlink("../../../../../bin/sh", r.join("usr/bin/out")).unwrap();
    let r = pkg("hostsh", "/usr/bin/hostsh", "");
    symlink("/bin/sh", r.join("usr/bin/hostsh")).unwrap();
    let r = pkg("loop", "loop", "");
    symlink("loop2", r.join("usr/bin/loop")).unwrap();
    symlink("/usr/bin/loop", r.join("usr/bin/loop2")).unwrap();
    let r = pkg("dangling", "dangling", "");
    symlink("/usr/lib/dangling/none", r.join("usr/bin/dangling")).unwrap();
    let r = pkg("plain", "plain", "");
    write(&r.join("usr/share/plain/plain"), "not executable");
    symlink("/usr/share/plain/plain", r.join("usr/bin/plain")).unwrap();
    let r = pkg("trylink", "/usr/share/rel/x", "TryExec=trylink\n");
    script(&r.join("usr/share/rel/x"));
    symlink("/etc/passwd", r.join("usr/bin/trylink")).unwrap();
    // A manifest-only package (format 2) whose program is a link inside its root.
    let m = apps.join("mono/1");
    write(&m.join("manifest.toml"), "format = 2\nname = \"mono\"\nprogram = \"root/usr/bin/mono\"\n");
    script(&m.join("root/usr/lib/mono/mono"));
    symlink("/usr/lib/mono/mono", m.join("root/usr/bin/mono")).unwrap();
    symlink("1", apps.join("mono/current")).unwrap();
    let m = apps.join("monout/1");
    write(&m.join("manifest.toml"), "format = 2\nname = \"monout\"\nprogram = \"root/usr/bin/monout\"\n");
    symlink("../../..", m.join("root/usr/bin/up")).unwrap();
    symlink("up/manifest.toml", m.join("root/usr/bin/monout")).unwrap();
    symlink("1", apps.join("monout/current")).unwrap();

    let roots = Roots { bin, apps: apps.clone(), path: String::new(), steam: None, wine: None };
    let s = scan(&roots, &exe);
    let exec = |id: &str| s.index.by_address(&format!("programm/{id}")).map(|e| e.exec.clone());
    assert_eq!(exec("discord").unwrap(), ["/bin/bitsrun", "--exec", "/usr/bin/discord", "discord"], "the link's path, the view follows it: {:?}", s.notes);
    assert_eq!(s.index.by_address("programm/discord").unwrap().name, "discord");
    assert_eq!(exec("rel").unwrap(), ["/bin/bitsrun", "--exec", "/usr/bin/rel", "rel"], "{:?}", s.notes);
    assert_eq!(exec("chain").unwrap(), ["/bin/bitsrun", "--exec", "/usr/bin/chain", "chain"], "{:?}", s.notes);
    assert_eq!(exec("mono").unwrap(), ["/bin/bitsrun", "mono"], "{:?}", s.notes);
    for id in ["out", "hostsh", "loop", "dangling", "plain", "trylink", "monout"] {
        assert!(exec(id).is_none(), "{id} is left out: {:?}", s.notes);
    }
    let notes = s.notes.join("\n");
    let note = |file: &str, says: &str| assert!(s.notes.iter().any(|n| n.contains(file) && n.contains(says)), "{file}: {says}\n{notes}");
    note("out.desktop", "left out: out links out of the package (to ../../../../../bin/sh)");
    note("hostsh.desktop", "left out: /usr/bin/hostsh is not in the package");
    note("loop.desktop", "left out: loop is a link loop (more than 40 links)");
    note("dangling.desktop", "left out: dangling is not in the package");
    note("plain.desktop", "left out: plain is no executable file in the package");
    note("trylink.desktop", "left out: TryExec trylink is not in the package");
    note("monout/current", "left out: program root/usr/bin/monout links out of the package (to ../../..)");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_manifest_that_is_no_text_names_no_program_and_is_reported() {
    let c = crate::report::tests::capture();
    let d = scratch("manifest-bytes");
    let m = d.join("manifest.toml");
    std::fs::write(&m, [b'p', 0xff, 0xfe]).unwrap();
    assert_eq!(manifest_program(&m), None, "as before: no program");
    assert_eq!(manifest_program(&d.join("none.toml")), None);
    let said = crate::report::tests::lines(&c);
    assert_eq!(said.len(), 1, "only the unreadable one: {said:?}");
    assert!(said[0].starts_with("bitscomp file.read_failed path=") && said[0].contains("manifest.toml"), "{said:?}");
    let _ = std::fs::remove_dir_all(&d);
}
