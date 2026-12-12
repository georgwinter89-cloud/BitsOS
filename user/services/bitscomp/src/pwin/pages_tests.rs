//! Georg 08.12. ("BitsOS wandelt um"): a program's PDF as pictures. The converter itself with the PDFium BitsOS has
//! (LibreOffice's libpdfiumlo.so; the build host's is the very file the stick's tree is staged from), and the relay
//! of its pages to the program: one at a time, each after the line took the last, a sentence when it fails, and a
//! line that ends kills it.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use progwin::msg::encode;
use progwin::{Event, ToDesk, ToProg};
use smithay::reexports::calloop::EventLoop;

use crate::pdf_pages::{Out, render, size_of};
use crate::pwin::svc_tests::{s, until_answer};
use crate::pwin::tests::{WINDOW, judged, read_prog};
use crate::state::App;

/// LibreOffice's PDFium on the build host (CachyOS's libreoffice-fresh, which stage-v2.sh copies onto the stick).
const HOST_PDFIUM: &str = "/usr/lib/libreoffice/program/libpdfiumlo.so";

/// A PDF of pages `w x h` points, each with a black rectangle over its middle half.
fn pdf(pages: &[(u32, u32)]) -> Vec<u8> {
    let mut objs = vec![s("<< /Type /Catalog /Pages 2 0 R >>")];
    let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", 3 + 2 * i)).collect();
    objs.push(format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()));
    for (i, (w, h)) in pages.iter().enumerate() {
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {} 0 R >>", 4 + 2 * i));
        let c = format!("0 0 0 rg {} {} {} {} re f", w / 4, h / 4, w / 2, h / 2);
        objs.push(format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len()));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut at = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
    for o in at {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).bytes());
    out
}

fn rendered(lib: &Path, pdf: &[u8], side: u32) -> Vec<Out> {
    let mut v = Vec::new();
    render(lib, pdf, side, &mut |o| {
        v.push(o);
        Ok(())
    })
    .unwrap();
    v
}

/// PDFium draws every page at the long side asked for, upright or across, with what is on it (black in the middle,
/// white paper at the edge); a broken PDF and a missing PDFium end with a German sentence; a page's size keeps its
/// shape and at least a pixel a side.
#[test]
fn pdfium_draws_each_page_at_its_long_side() {
    let lib = Path::new(HOST_PDFIUM);
    assert!(lib.is_file(), "{HOST_PDFIUM} is missing: this test needs the build host's LibreOffice (libreoffice-fresh), whose PDFium the stick's tree carries");
    let out = rendered(lib, &pdf(&[(595, 842), (842, 595)]), 400);
    assert_eq!(out.len(), 3, "{:?}", out.iter().map(|o| match o { Out::Page(p) => format!("page {}", p.len()), o => format!("{o:?}") }).collect::<Vec<_>>());
    assert_eq!(out[0], Out::Count(2));
    for (o, (w, h)) in out[1..].iter().zip([(283, 400), (400, 283)]) {
        let Out::Page(png) = o else { panic!("a page, not {o:?}") };
        let img = crate::icon_png::decode(png).unwrap();
        assert_eq!((img.w, img.h), (w, h));
        let px = |x: u32, y: u32| img.px[((y * img.w + x) * 4) as usize];
        assert!(px(w / 2, h / 2) < 40, "black in the middle: {}", px(w / 2, h / 2));
        assert!(px(2, 2) > 240, "white paper at the edge: {}", px(2, 2));
    }
    assert_eq!(rendered(lib, b"%PDF-1.4\n1 0 obj\nkaputt", 400), [Out::Failed(s("Das PDF ist beschädigt oder kein PDF."))]);
    let none = rendered(Path::new("/nirgends/libpdfiumlo.so"), &pdf(&[(100, 100)]), 400);
    assert!(matches!(&none[..], [Out::Failed(w)] if w.starts_with("BitsOS kann gerade keine PDFs umwandeln: /nirgends/libpdfiumlo.so")), "{none:?}");
    assert_eq!(size_of(595.0, 842.0, 400), Some((283, 400)));
    assert_eq!(size_of(1.0, 10_000.0, 2000), Some((1, 2000)));
    assert_eq!((size_of(0.0, 10.0, 400), size_of(f32::NAN, 10.0, 400), size_of(-5.0, 10.0, 400)), (None, None, None));
    for o in [Out::Count(7), Out::Page(vec![1, 2, 3]), Out::Failed(s("Das PDF ist beschädigt."))] {
        let f = o.frame();
        assert_eq!(Out::of(&f[4..]), Ok(o));
    }
    assert!(Out::of(b"x").is_err() && Out::of(b"n12").is_err());
}

/// A line of the service, linked on a loop (its socket read and written there): (loop, line, the program's end).
fn served(app: &mut App) -> (EventLoop<'static, App>, u64, UnixStream) {
    let mut ev: EventLoop<App> = EventLoop::try_new().unwrap();
    app.pwin_work_start(&ev.handle());
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let no = app.pwin_link(&ev.handle(), ours, Ok(judged())).unwrap();
    theirs.write_all(&encode(&ToDesk::Serve { version: progwin::VERSION, window: s(WINDOW) })).unwrap();
    assert_eq!(until_answer(app, &mut ev, &mut theirs), ToProg::Hello { version: progwin::VERSION });
    (ev, no, theirs)
}

/// A converter that says `outs` (and then what `then` runs) as the command `pwin_convert` starts.
fn converter(name: &str, outs: &[Out], then: &str) -> (Vec<String>, PathBuf) {
    let dir = crate::library::tests::scratch(name);
    let file = dir.join("out");
    std::fs::write(&file, outs.iter().flat_map(Out::frame).collect::<Vec<u8>>()).unwrap();
    let pid = dir.join("pid");
    let script = format!("echo $$ > {}; cat {}; {then}", pid.display(), file.display());
    (vec![s("sh"), s("-c"), script], pid)
}

fn turn(app: &mut App, ev: &mut EventLoop<'static, App>, for_: Duration) {
    let end = Instant::now() + for_;
    while Instant::now() < end {
        ev.dispatch(Some(Duration::from_millis(10)), app).unwrap();
    }
}

/// The pages reach the program in order with their count, and the next is made only after the line took the last:
/// while the program reads nothing, one page waits in bitscomp and the converter holds the rest.
#[test]
fn pages_reach_the_program_one_at_a_time() {
    let (_d, mut app) = crate::pwin::tests::new_app();
    let (mut ev, no, mut theirs) = served(&mut app);
    // 1 MiB of base64 is more than the socket holds: the program must read before the first page is taken.
    let big: Vec<u8> = (0..1u32 << 20).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let pages = [big, vec![2; 10], vec![3; 10]];
    let outs: Vec<Out> = std::iter::once(Out::Count(3)).chain(pages.iter().cloned().map(Out::Page)).collect();
    let (argv, _) = converter("pwin-pages", &outs, "");
    app.pwin_convert(no, s("brief"), b"%PDF-1.4".to_vec(), argv, vec![]);
    let end = Instant::now() + Duration::from_secs(20);
    while !app.pwin.link(no).unwrap().pages.as_ref().is_some_and(|j| j.owed) {
        assert!(Instant::now() < end, "the first page did not come within 20 s");
        ev.dispatch(Some(Duration::from_millis(10)), &mut app).unwrap();
    }
    turn(&mut app, &mut ev, Duration::from_millis(300));
    assert!(app.pwin.link(no).unwrap().pages.as_ref().is_some_and(|j| j.owed), "the converter waits while the program reads nothing");
    let reader = std::thread::spawn(move || {
        let got: Vec<_> = (0..3).map(|_| read_prog(&mut theirs)).collect();
        (got, theirs)
    });
    let end = Instant::now() + Duration::from_secs(20);
    while !reader.is_finished() {
        assert!(Instant::now() < end, "the pages did not all come within 20 s");
        ev.dispatch(Some(Duration::from_millis(10)), &mut app).unwrap();
    }
    let (got, _theirs) = reader.join().unwrap();
    for (i, (m, png)) in got.iter().zip(&pages).enumerate() {
        assert_eq!(*m, ToProg::Event(Event::Page { id: s("brief"), index: i as u32, count: 3, png: progwin::svc::base64(png) }));
    }
    assert!(app.pwin.link(no).unwrap().pages.is_none(), "done with its last page");
}

/// What goes wrong reaches the program as a sentence: the converter's own (a broken PDF), a PDF without pages, a
/// converter that stops before its last page or never says a word, one that does not start.
#[test]
fn a_conversion_that_fails_answers_with_a_sentence() {
    let cases: [(&[Out], &str); 4] = [
        (&[Out::Failed(s("Das PDF ist beschädigt oder kein PDF."))], "Das PDF ist beschädigt oder kein PDF."),
        (&[Out::Count(0)], "Das PDF hat keine Seiten."),
        (&[Out::Count(2), Out::Page(vec![1])], "Die Umwandlung endete nach 1 von 2 Seiten."),
        (&[], "Die Umwandlung endete ohne ein Wort."),
    ];
    for (outs, why) in cases {
        let (_d, mut app) = crate::pwin::tests::new_app();
        let (mut ev, no, mut theirs) = served(&mut app);
        let (argv, _) = converter("pwin-pages-fail", outs, "");
        app.pwin_convert(no, s("brief"), b"%PDF-".to_vec(), argv, vec![]);
        let mut m = until_answer(&mut app, &mut ev, &mut theirs);
        if matches!(m, ToProg::Event(Event::Page { .. })) {
            m = until_answer(&mut app, &mut ev, &mut theirs);
        }
        assert_eq!(m, ToProg::Event(Event::Refused { id: s("brief"), why: s(why) }));
    }
    let (_d, mut app) = crate::pwin::tests::new_app();
    let (mut ev, no, mut theirs) = served(&mut app);
    app.pwin_convert(no, s("brief"), b"%PDF-".to_vec(), vec![s("/nirgends/umwandler")], vec![]);
    assert!(matches!(until_answer(&mut app, &mut ev, &mut theirs), ToProg::Event(Event::Refused { why, .. }) if why.contains("ließ sich nicht starten")));
}

/// A line that ends while its PDF is being made kills the converter (no process of a gone program stays).
#[test]
fn a_line_that_ends_kills_its_converter() {
    let (_d, mut app) = crate::pwin::tests::new_app();
    let (mut ev, no, mut theirs) = served(&mut app);
    let (argv, pidfile) = converter("pwin-pages-kill", &[Out::Count(2), Out::Page(vec![1])], "exec sleep 30");
    app.pwin_convert(no, s("brief"), b"%PDF-".to_vec(), argv, vec![]);
    assert!(matches!(until_answer(&mut app, &mut ev, &mut theirs), ToProg::Event(Event::Page { index: 0, .. })));
    let pid: u32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
    assert!(Path::new(&format!("/proc/{pid}")).exists());
    app.pwin_end(no, crate::pwin::link::End::Clean);
    let end = Instant::now() + Duration::from_secs(10);
    while Path::new(&format!("/proc/{pid}")).exists() {
        assert!(Instant::now() < end, "converter {pid} still runs 10 s after its line ended");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// This test thread's children (the pids in /proc/thread-self/children).
fn children() -> Vec<u32> {
    let t = std::fs::read_to_string("/proc/thread-self/children").expect("/proc/thread-self/children (CONFIG_PROC_CHILDREN)");
    t.split_whitespace().map(|p| p.parse().unwrap()).collect()
}

/// A line that ends right after its request, before the converter's thread ran, still kills the converter: it is
/// started with the request and kept with it. Without that the thread starts it after the line is gone, nothing
/// kills it, and it runs on for no one.
#[test]
fn a_line_that_ends_at_once_kills_its_converter() {
    let (_d, mut app) = crate::pwin::tests::new_app();
    let (_ev, no, _theirs) = served(&mut app);
    let before = children();
    app.pwin_convert(no, s("brief"), b"%PDF-".to_vec(), vec![s("sleep"), s("30")], vec![]);
    let started: Vec<u32> = children().into_iter().filter(|p| !before.contains(p)).collect();
    assert_eq!(started.len(), 1, "the converter runs once its request is taken: {started:?}");
    app.pwin_end(no, crate::pwin::link::End::Clean);
    let end = Instant::now() + Duration::from_secs(10);
    while Path::new(&format!("/proc/{}", started[0])).exists() {
        assert!(Instant::now() < end, "converter {} still there 10 s after its line ended", started[0]);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The worst page crosses the line: a page of the largest side made of noise (which deflate cannot shrink), written
/// by the PNG writer the converter uses, is at most `MAX_FILE`, and the `page` message that carries it, with the
/// longest id, fits one frame. The bound in progwin is reckoned for stored deflate blocks; this is the real encoder.
#[test]
fn the_largest_page_of_noise_fits_one_frame() {
    let side = progwin::svc::MAX_SIDE;
    let mut x: u32 = 0x9e37_79b9;
    let px: Vec<u32> = (0..side * side)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        })
        .collect();
    let png = crate::db_shot::png(&px, side as i32, side as i32);
    assert!(png.len() <= progwin::svc::MAX_FILE, "a page of noise is {} bytes, more than MAX_FILE {}", png.len(), progwin::svc::MAX_FILE);
    let id = "x".repeat(progwin::check::MAX_ID);
    let f = crate::pwin::work::frame(Event::Page { id, index: u32::MAX - 1, count: u32::MAX, png: progwin::svc::base64(&png) });
    assert!(f.len() - 4 <= progwin::frame::MAX_FRAME, "the page's message is {} bytes, more than a frame", f.len() - 4);
}
