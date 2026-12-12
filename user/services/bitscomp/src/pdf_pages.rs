//! `bitscomp pdf-pages LONG_SIDE` (Georg 08.12.: "BitsOS wandelt um"): a PDF on stdin made into PNG pictures on
//! stdout, one per page, each `LONG_SIDE` pixels on its longer side. bitscomp starts it for a program's request
//! (pwin/pages.rs) as a process of its own, outside the program's view and outside the desktop's own memory: a PDF
//! is a program's data, and the parser that reads it must not take the desktop down when it breaks.
//!
//! The renderer is the one BitsOS has: PDFium as LibreOffice ships it (`libpdfiumlo.so` in the stick's LibreOffice
//! tree, the library LibreOffice inserts PDFs with), loaded at run time; nothing is downloaded or added. Its other
//! libraries are the tree's `lib/` and the system's (as the `libreoffice` launcher runs LibreOffice). No page limit
//! of its own (Georg 08.12.); the pages go out one by one as they are drawn, so the pipe holds back the next while
//! bitscomp has not passed on the last. It reads the PDF and loads PDFium only inside its walls
//! (pdf_confine.rs: its limits and a seccomp filter).
//!
//! Out: frames (progwin::frame) of one tag byte and its data: `n` the page count (u32 LE) first, `p` a page's PNG,
//! `e` a German sentence why it stopped (last).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use progwin::svc::{MAX_FILE, MAX_SIDE, MIN_SIDE};

/// The word after `bitscomp`.
pub const WORD: &str = "pdf-pages";
/// The stick's LibreOffice tree (the `libreoffice` launcher's `$MNT/BITSOS2/libreoffice`).
pub const TREE: &str = "/boot/BITSOS2/libreoffice";

/// PDFium in a LibreOffice tree.
pub fn library(tree: &Path) -> PathBuf {
    tree.join("program/libpdfiumlo.so")
}

/// The library path PDFium's own libraries are found on: the tree's, then the system's.
pub fn lib_path(tree: &Path) -> String {
    format!("{}:/usr/lib", tree.join("lib").display())
}

/// One message of the converter.
#[derive(Debug, PartialEq, Eq)]
pub enum Out {
    Count(u32),
    Page(Vec<u8>),
    Failed(String),
}

impl Out {
    pub fn frame(&self) -> Vec<u8> {
        let mut v = progwin::frame::open();
        match self {
            Out::Count(n) => {
                v.push(b'n');
                v.extend_from_slice(&n.to_le_bytes());
            }
            Out::Page(png) => {
                v.push(b'p');
                v.extend_from_slice(png);
            }
            Out::Failed(why) => {
                v.push(b'e');
                v.extend_from_slice(why.as_bytes());
            }
        }
        progwin::frame::seal(v)
    }

    pub fn of(body: &[u8]) -> Result<Out, String> {
        match body.split_first() {
            Some((b'n', n)) => n.try_into().map(|n| Out::Count(u32::from_le_bytes(n))).map_err(|_| "a count of the wrong length".to_string()),
            Some((b'p', png)) => Ok(Out::Page(png.to_vec())),
            Some((b'e', why)) => Ok(Out::Failed(String::from_utf8_lossy(why).into_owned())),
            _ => Err("a message of no known kind".into()),
        }
    }
}

/// The process: LONG_SIDE from `args`, the PDF from stdin, the pictures to stdout; 0 when it said all it had to.
pub fn run(args: &[String]) -> i32 {
    let side = match args.first().and_then(|a| a.parse::<u32>().ok()).filter(|s| (MIN_SIDE..=MAX_SIDE).contains(s)) {
        Some(s) => s,
        None => {
            eprintln!("bitscomp {WORD}: want LONG_SIDE ({MIN_SIDE}..={MAX_SIDE}), the PDF on stdin");
            return 2;
        }
    };
    let mut stdout = io::stdout().lock();
    let mut put = |o: Out| stdout.write_all(&o.frame()).and_then(|()| stdout.flush());
    // The walls before the PDF is read and PDFium loaded (pdf_confine.rs): nothing of the program's runs outside.
    if let Err(why) = crate::pdf_confine::confine() {
        return put(Out::Failed(why)).map_or(1, |()| 0);
    }
    let mut pdf = Vec::new();
    if let Err(e) = io::stdin().lock().take(MAX_FILE as u64 + 1).read_to_end(&mut pdf) {
        eprintln!("bitscomp {WORD}: reading the PDF: {e}");
        return 1;
    }
    let r = if pdf.len() > MAX_FILE { put(Out::Failed(format!("Das PDF ist größer als {MAX_FILE} Bytes."))) } else { render(&library(Path::new(TREE)), &pdf, side, &mut put) };
    match r {
        Ok(()) => 0,
        Err(e) => {
            // bitscomp stopped reading (the program's line ended): nothing more to say to anyone.
            eprintln!("bitscomp {WORD}: writing: {e}");
            1
        }
    }
}

/// PDFium's functions (`Fns`, one field per symbol) as its public header fpdfview.h declares them.
macro_rules! pdfium {
    ($($field:ident = $sym:literal: ($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Fns {
            // SAFETY: each field is called only with what fpdfview.h asks of that function (see `render`).
            $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        /// The functions of the PDFium behind `h` (a live dlopen handle); `gone` words a missing one.
        fn symbols(h: *mut c_void, gone: &dyn Fn(String) -> String) -> Result<Fns, String> {
            Ok(Fns { $($field: {
                let p = symbol(h, $sym).ok_or_else(|| gone(format!("{} fehlt", $sym)))?;
                // SAFETY: the symbol is PDFium's function of that name, whose C signature (fpdfview.h) the field's
                // type is; a function pointer has the size of a data pointer on x86-64.
                unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p) }
            },)* })
        }
    };
}

pdfium! {
    init = "FPDF_InitLibrary": ();
    destroy = "FPDF_DestroyLibrary": ();
    load = "FPDF_LoadMemDocument64": (*const c_void, usize, *const c_char) -> *mut c_void;
    last_error = "FPDF_GetLastError": () -> std::ffi::c_ulong;
    count = "FPDF_GetPageCount": (*mut c_void) -> c_int;
    page = "FPDF_LoadPage": (*mut c_void, c_int) -> *mut c_void;
    width = "FPDF_GetPageWidthF": (*mut c_void) -> f32;
    height = "FPDF_GetPageHeightF": (*mut c_void) -> f32;
    bitmap = "FPDFBitmap_Create": (c_int, c_int, c_int) -> *mut c_void;
    fill = "FPDFBitmap_FillRect": (*mut c_void, c_int, c_int, c_int, c_int, u32) -> c_int;
    draw = "FPDF_RenderPageBitmap": (*mut c_void, *mut c_void, c_int, c_int, c_int, c_int, c_int, c_int);
    buffer = "FPDFBitmap_GetBuffer": (*mut c_void) -> *mut c_void;
    stride = "FPDFBitmap_GetStride": (*mut c_void) -> c_int;
    bitmap_gone = "FPDFBitmap_Destroy": (*mut c_void);
    page_gone = "FPDF_ClosePage": (*mut c_void);
    doc_gone = "FPDF_CloseDocument": (*mut c_void);
}

fn symbol(h: *mut c_void, name: &str) -> Option<*mut c_void> {
    let n = CString::new(name).expect("a symbol name has no NUL");
    // SAFETY: `h` is a live handle from dlopen and `n` a NUL-terminated name.
    let p = unsafe { libc::dlsym(h, n.as_ptr()) };
    (!p.is_null()).then_some(p)
}

/// FPDF_ANNOT: forms and annotations are drawn as a viewer shows them.
const ANNOT: c_int = 0x01;
/// FPDF_ERR_FORMAT, FPDF_ERR_PASSWORD, FPDF_ERR_SECURITY (fpdfview.h).
const ERR_FORMAT: std::ffi::c_ulong = 3;
const ERR_PASSWORD: std::ffi::c_ulong = 4;
const ERR_SECURITY: std::ffi::c_ulong = 5;

fn dl_error() -> String {
    // SAFETY: dlerror returns NULL or a NUL-terminated string that stays valid until the next dl* call on this
    // thread, and it is copied at once.
    unsafe {
        let e = libc::dlerror();
        if e.is_null() { "unbekannt".into() } else { CStr::from_ptr(e).to_string_lossy().into_owned() }
    }
}

/// Loads PDFium from `lib`; the German sentence when it cannot be.
fn open(lib: &Path) -> Result<Fns, String> {
    let gone = |why: String| format!("BitsOS kann gerade keine PDFs umwandeln: {} lässt sich nicht laden ({why}).", lib.display());
    let c = CString::new(lib.as_os_str().as_encoded_bytes()).map_err(|_| gone("ein Nullbyte im Pfad".into()))?;
    // SAFETY: a NUL-terminated path; the handle is never closed, the library stays for the process's life.
    let h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if h.is_null() {
        return Err(gone(dl_error()));
    }
    symbols(h, &gone)
}

/// The pixel size of a page of `w` x `h` points with its longer side `side` (each side at least 1).
pub fn size_of(w: f32, h: f32, side: u32) -> Option<(u32, u32)> {
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let k = side as f32 / w.max(h);
    let px = |v: f32| ((v * k).round() as u32).clamp(1, side);
    Some((px(w), px(h)))
}

/// Why PDFium did not open a document, in Georg's words.
fn load_error(code: std::ffi::c_ulong) -> String {
    match code {
        ERR_FORMAT => "Das PDF ist beschädigt oder kein PDF.".into(),
        ERR_PASSWORD => "Das PDF ist mit einem Kennwort geschützt.".into(),
        ERR_SECURITY => "Das PDF ist mit einer Sicherheitsfunktion gesperrt, die BitsOS nicht öffnet.".into(),
        n => format!("Das PDF ließ sich nicht lesen (PDFium meldet Fehler {n})."),
    }
}

/// `pdf` drawn with PDFium from `lib`, page by page into `out` (the count first; a failure as the last message).
/// Err only when `out` failed.
pub fn render(lib: &Path, pdf: &[u8], side: u32, out: &mut impl FnMut(Out) -> io::Result<()>) -> io::Result<()> {
    let f = match open(lib) {
        Ok(f) => f,
        Err(why) => return out(Out::Failed(why)),
    };
    // SAFETY: PDFium is used from this one thread; every handle is checked for NULL before use and given back
    // once (page, bitmap, document, library) on every path, and the buffer is read only within the bitmap's
    // stride x height while the bitmap lives. `pdf` outlives the document (FPDF_LoadMemDocument64 does not copy).
    unsafe {
        (f.init)();
        let doc = (f.load)(pdf.as_ptr().cast(), pdf.len(), std::ptr::null());
        let r = if doc.is_null() {
            out(Out::Failed(load_error((f.last_error)())))
        } else {
            let r = pages(&f, doc, side, out);
            (f.doc_gone)(doc);
            r
        };
        (f.destroy)();
        r
    }
}

/// SAFETY (the caller's): `doc` is a live document of `f`'s PDFium on this thread.
unsafe fn pages(f: &Fns, doc: *mut c_void, side: u32, out: &mut impl FnMut(Out) -> io::Result<()>) -> io::Result<()> {
    // SAFETY: as the caller promises; see `render`.
    unsafe {
        let n = (f.count)(doc).max(0);
        out(Out::Count(n as u32))?;
        for i in 0..n {
            let page = (f.page)(doc, i);
            if page.is_null() {
                return out(Out::Failed(format!("Seite {} des PDFs ließ sich nicht lesen.", i + 1)));
            }
            let png = draw(f, page, side);
            (f.page_gone)(page);
            match png {
                Ok(png) => out(Out::Page(png))?,
                Err(why) => return out(Out::Failed(format!("Seite {}: {why}", i + 1))),
            }
        }
        Ok(())
    }
}

/// SAFETY (the caller's): `page` is a live page of `f`'s PDFium on this thread.
unsafe fn draw(f: &Fns, page: *mut c_void, side: u32) -> Result<Vec<u8>, String> {
    // SAFETY: as the caller promises; the bitmap is BGRx (alpha 0), `stride` bytes a row, `h` rows.
    unsafe {
        let (w, h) = size_of((f.width)(page), (f.height)(page), side).ok_or("Die Seite hat keine Größe.")?;
        let bm = (f.bitmap)(w as c_int, h as c_int, 0);
        if bm.is_null() {
            return Err(format!("Für ein Bild von {w}x{h} Pixeln fehlt der Speicher."));
        }
        // White paper under the page (a page draws only what it has; BGRx starts black).
        if (f.fill)(bm, 0, 0, w as c_int, h as c_int, 0xffff_ffff) == 0 {
            (f.bitmap_gone)(bm);
            return Err("PDFium malte das Papier nicht.".into());
        }
        (f.draw)(bm, page, 0, 0, w as c_int, h as c_int, 0, ANNOT);
        let (buf, stride) = ((f.buffer)(bm).cast::<u8>(), (f.stride)(bm) as usize);
        let mut px = Vec::with_capacity(w as usize * h as usize);
        if !buf.is_null() && stride >= w as usize * 4 {
            let rows = std::slice::from_raw_parts(buf, stride * h as usize);
            for row in rows.chunks_exact(stride) {
                px.extend(row[..w as usize * 4].chunks_exact(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]])));
            }
        }
        (f.bitmap_gone)(bm);
        if px.len() != w as usize * h as usize {
            return Err("PDFium gab kein Bild zurück.".into());
        }
        Ok(crate::db_shot::png(&px, w as i32, h as i32))
    }
}
