//! Wave 63 (Georg 28.11.): the library's index learns each program's MimeType, so "Öffnen mit" comes from it alone:
//! the type list, the desktop file ids mimeapps.list names it by (a package twin keeps the stick's), and how its
//! Exec opens a file behind what starts it (bitsrun's view, sh for a stick launcher, the terminal around it).

use std::path::Path;

use super::*;
use crate::library::tests::{desktop, exe, scratch, script, write};

/// A fake stick and /apps: a picture viewer package, Brave as package and stick twin, a stick launcher that opens
/// pictures, a terminal editor for text, a manifest program without a desktop file.
pub(crate) fn roots(root: &Path) -> Roots {
    let (bin, apps) = (root.join("bin"), root.join("apps"));
    let pkg = apps.join("bild/1/root");
    script(&pkg.join("usr/bin/viewer"));
    write(&pkg.join("usr/share/applications/org.x.Bild.desktop"), &desktop("Bildbetrachter", "viewer --neu %f", "MimeType=image/png;image/jpeg;\nIcon=bild\n"));
    std::os::unix::fs::symlink("1", apps.join("bild/current")).unwrap();
    let brave = apps.join("brave-bin/1/root");
    script(&brave.join("usr/bin/brave"));
    write(&brave.join("usr/share/applications/brave-browser.desktop"), &desktop("Brave", "brave %U", "MimeType=text/html;image/png;\n"));
    std::os::unix::fs::symlink("1", apps.join("brave-bin/current")).unwrap();
    script(&bin.join("brave"));
    write(&bin.join("brave.desktop"), &desktop("Brave", "brave", ""));
    script(&bin.join("libreoffice"));
    write(&bin.join("draw.desktop"), &desktop("LibreOffice Draw", "libreoffice draw %F", "MimeType=image/png;\n"));
    script(&bin.join("vim"));
    write(&bin.join("vim.desktop"), &desktop("Vim", "vim %F", "MimeType=text/plain;\nTerminal=true\n"));
    script(&apps.join("jq/1/usr/bin/jq"));
    write(&apps.join("jq/1/manifest.toml"), "format = 1\nname = \"jq\"\nprogram = \"usr/bin/jq\"\n");
    std::os::unix::fs::symlink("1", apps.join("jq/current")).unwrap();
    Roots { bin, apps, path: String::new(), steam: None, wine: None }
}

fn of<'a>(ix: &'a Index, id: &str) -> &'a Entry {
    ix.entries.iter().find(|e| e.id == id).unwrap_or_else(|| panic!("{id}"))
}

/// Every source's MimeType reaches its entry with the file it came from and how its Exec opens a file; the stick
/// twin's file id joins the package's Brave; a program without a desktop file opens none
#[test]
fn the_index_learns_mime_types_and_how_each_program_opens_a_file() {
    let d = scratch("mime");
    let r = roots(&d);
    let s = scan(&r, &exe);
    let bild = of(&s.index, "org.x.bild");
    assert_eq!(bild.mime_types, ["image/png", "image/jpeg"]);
    assert_eq!(bild.desktop_ids, ["org.x.Bild.desktop"], "the file's own name, its case kept");
    let x = bild.file_exec.as_ref().expect("its Exec opens files");
    assert_eq!(x.head, ["/bin/bitsrun", "--exec", "/usr/bin/viewer", "bild"]);
    assert_eq!((x.line.as_str(), x.icon.as_str()), ("viewer --neu %f", "bild"));
    assert!(x.location.ends_with("org.x.Bild.desktop"), "{}", x.location);
    assert_eq!(bild.exec, ["/bin/bitsrun", "--exec", "/usr/bin/viewer", "bild", "--neu"], "the start without a file as before");
    let brave = of(&s.index, "brave");
    assert_eq!(brave.source, Source::Package("brave-bin".into()));
    assert_eq!(brave.desktop_ids, ["brave-browser.desktop", "brave.desktop"], "the stick's file names the package's Brave too");
    let draw = of(&s.index, "draw");
    let launcher = r.bin.join("libreoffice").display().to_string();
    assert_eq!(draw.file_exec.as_ref().unwrap().head, ["/bin/sh".to_string(), launcher.clone()]);
    assert_eq!(draw.exec, ["/bin/sh".to_string(), launcher, "draw".into()]);
    let vim = of(&s.index, "vim");
    let foot: Vec<String> = crate::terminal::TERMINAL.iter().map(|s| s.to_string()).chain(["--app-id=vim".to_string(), "/bin/sh".into(), r.bin.join("vim").display().to_string()]).collect();
    assert_eq!(vim.file_exec.as_ref().unwrap().head, foot, "Terminal=true: the terminal around it, as its start");
    let jq = of(&s.index, "jq");
    assert!(jq.mime_types.is_empty() && jq.desktop_ids.is_empty() && jq.file_exec.is_none());
    for b in Index::builtin().entries {
        assert!(b.mime_types.is_empty() && b.file_exec.is_none(), "{}", b.id);
    }
    let _ = std::fs::remove_dir_all(&d);
}
