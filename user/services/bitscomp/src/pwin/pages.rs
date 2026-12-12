//! A PDF made into pictures for a program (Georg 08.12.: "BitsOS wandelt um"): a judged program sends the PDF's
//! bytes and the long side it wants (progwin::svc::Pages, bounded before any work); bitscomp runs its own converter
//! (`bitscomp pdf-pages`, pdf_pages.rs: PDFium from the stick's LibreOffice tree) as a process outside the program's
//! view and outside the desktop, and passes each page on as a PNG (`Event::Page`) as it comes. No page limit of its
//! own (Georg): the next page is made only after the line took the last (`work::pwin_drained`), so a slow program
//! holds the converter, never the desktop's memory. One conversion per line at a time; a line that ends kills its
//! converter, also right after its request. A PDF that cannot be read answers with the converter's German sentence.

use std::io::Write;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};

use progwin::Event;
use progwin::frame::Frames;
use progwin::svc::{self, Pages};
use smithay::reexports::calloop::channel::Sender;

use crate::pdf_pages::Out;
use crate::pwin::work::{Back, frame};
use crate::state::App;

/// A conversion of a line's: its request id, the go for its next page, whether that go is owed once the line took
/// the last one, and the converter, started before the job is kept (the loop kills it when the line ends, however
/// soon; its thread reaps it).
pub struct Job {
    pub id: String,
    pub credit: mpsc::Sender<()>,
    pub owed: bool,
    child: Arc<Mutex<Option<Child>>>,
}

impl Job {
    /// The line ended: the converter is killed (its thread reaps it and ends, the go's sender dropped with this).
    pub fn end(self) {
        let mut slot = self.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(c) = slot.as_mut()
            && let Err(e) = c.kill()
            && e.kind() != std::io::ErrorKind::InvalidInput
        {
            crate::report::warn("prog.pages_unkilled", &format!("pid={} err={}", c.id(), svcevents::q(&e.to_string())));
        }
    }
}

/// The converter's command: this bitscomp's `pdf-pages` with PDFium's libraries on its path (its only
/// environment); Err when bitscomp does not know its own program (`spawn.no_trampoline` said why).
pub fn converter(long_side: u32) -> Result<(Vec<String>, Vec<(String, String)>), String> {
    let exe = crate::spawn::trampoline().ok_or("Der Umwandler für PDFs ließ sich nicht starten: BitsOS kennt sein eigenes Programm nicht.")?;
    let tree = std::path::Path::new(crate::pdf_pages::TREE);
    Ok((vec![exe.display().to_string(), crate::pdf_pages::WORD.into(), long_side.to_string()], vec![("LD_LIBRARY_PATH".into(), crate::pdf_pages::lib_path(tree))]))
}

/// What the converter's thread passes on.
struct Run {
    link: u64,
    id: String,
    back: Sender<Back>,
}

impl Run {
    fn send(&self, e: Event, last: bool) {
        crate::report::receiver_may_be_gone(self.back.send(Back { link: self.link, id: self.id.clone(), frame: frame(e), last }));
    }

    fn refuse(&self, why: String) {
        self.send(Event::Refused { id: self.id.clone(), why }, true);
    }

    /// Reads the converter's messages and passes them on, a page at a time: the next is read only on the go.
    fn relay(&self, out: &mut impl std::io::Read, go: &mpsc::Receiver<()>) {
        let mut frames = Frames::default();
        let (mut count, mut sent) = (None::<u32>, 0u32);
        loop {
            let Some(body) = frames.next_body() else {
                match frames.fill(out) {
                    Ok(true) => continue,
                    Ok(false) => break,
                    Err(e) => return self.refuse(format!("Die Umwandlung brach ab ({e}).")),
                }
            };
            match (body.and_then(|b| Out::of(&b)), count) {
                (Ok(Out::Count(0)), None) => return self.refuse("Das PDF hat keine Seiten.".into()),
                (Ok(Out::Count(n)), None) => count = Some(n),
                (Ok(Out::Page(png)), Some(n)) if sent < n => {
                    let last = sent + 1 == n;
                    self.send(Event::Page { id: self.id.clone(), index: sent, count: n, png: progwin::svc::base64(&png) }, last);
                    sent += 1;
                    if last {
                        return;
                    }
                    if go.recv().is_err() {
                        return;
                    }
                }
                (Ok(Out::Failed(why)), _) => return self.refuse(why),
                (Ok(o), _) => return self.refuse(format!("Der Umwandler sagte etwas Unerwartetes ({}).", short(&o))),
                (Err(e), _) => return self.refuse(format!("Der Umwandler sagte etwas Unlesbares ({e}).")),
            }
        }
        self.refuse(match count {
            None => "Die Umwandlung endete ohne ein Wort.".into(),
            Some(n) => format!("Die Umwandlung endete nach {sent} von {n} Seiten."),
        });
    }
}

fn short(o: &Out) -> String {
    match o {
        Out::Count(n) => format!("{n} Seiten"),
        Out::Page(p) => format!("ein Bild von {} Bytes", p.len()),
        Out::Failed(_) => "einen Fehler".into(),
    }
}

/// The converter's thread: hand it the PDF, relay its pages, reap it.
fn convert(stdin: Option<ChildStdin>, stdout: Option<ChildStdout>, pdf: Vec<u8>, slot: Arc<Mutex<Option<Child>>>, go: mpsc::Receiver<()>, run: Run) {
    // The converter reads the whole PDF before it writes a word, so this write never waits on its reading.
    if let Some(mut i) = stdin
        && let Err(e) = i.write_all(&pdf)
    {
        eprintln!("bitscomp: request {}: the converter took the PDF only in part ({e}); its own words follow", run.id);
    }
    match stdout {
        Some(mut o) => run.relay(&mut o, &go),
        None => run.refuse("Der Umwandler für PDFs hat keine Ausgabe.".into()),
    }
    if let Some(mut c) = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
        crate::spawn::end_child(&mut c, "prog.pages_end_failed");
    }
}

impl App {
    /// Line `no` sends a PDF: checked before any work (one conversion per line first: a program that resends large
    /// PDFs while one is made costs the desktop no decoding), then made into pictures by the converter.
    pub(crate) fn pwin_pages(&mut self, no: u64, p: Pages) {
        if let Some(why) = self.pwin_converting(no) {
            return self.pwin_refuse(no, p.id, why);
        }
        let pdf = match svc::pages(&p) {
            Ok(b) => b,
            Err(why) => return self.pwin_refuse(no, p.id, why),
        };
        match converter(p.long_side) {
            Ok((argv, env)) => self.pwin_convert(no, p.id, pdf, argv, env),
            Err(why) => self.pwin_refuse(no, p.id, why),
        }
    }

    /// Why line `no` gets no conversion now: one of its PDFs is being made.
    fn pwin_converting(&self, no: u64) -> Option<String> {
        let j = self.pwin.link(no)?.pages.as_ref()?;
        Some(format!("Ein PDF dieses Programms wird schon umgewandelt (Anfrage {}).", j.id))
    }

    /// Runs the converter `argv` (with `env` as its only environment) on `pdf` for request `id` of line `no`, one
    /// per line at a time. It starts here, on the loop, and is kept with the job before its thread runs: a line
    /// that ends right after its request finds it to kill.
    pub(crate) fn pwin_convert(&mut self, no: u64, id: String, pdf: Vec<u8>, argv: Vec<String>, env: Vec<(String, String)>) {
        if self.pwin.link(no).is_none() {
            return;
        }
        if let Some(why) = self.pwin_converting(no) {
            return self.pwin_refuse(no, id, why);
        }
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]).env_clear().envs(env).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
        crate::spawn::ends_with_us(&mut cmd);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return self.pwin_refuse(no, id, format!("Der Umwandler für PDFs ließ sich nicht starten ({e}).")),
        };
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        eprintln!("bitscomp: request {id} of line {no}: converter pid {}", child.id());
        let slot = Arc::new(Mutex::new(Some(child)));
        let (credit, go) = mpsc::channel();
        let (thread_slot, thread_id) = (slot.clone(), id.clone());
        let started = self.pwin_spawn("bitscomp-progpdf", move |back| convert(stdin, stdout, pdf, thread_slot, go, Run { link: no, id: thread_id, back }));
        match (started, self.pwin.link_mut(no)) {
            (Ok(()), Some(l)) => l.pages = Some(Job { id, credit, owed: false, child: slot }),
            (started, _) => {
                if let Some(mut c) = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
                    crate::spawn::end_child(&mut c, "prog.pages_end_failed");
                }
                if let Err(why) = started {
                    self.pwin_refuse(no, id, why);
                }
            }
        }
    }
}
