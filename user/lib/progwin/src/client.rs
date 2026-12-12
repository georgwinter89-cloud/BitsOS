//! The client half a program links: it connects, says hello, sends looks, patches and the services' requests, reads
//! events and asks the AI, so no program writes the line itself. Every refusal comes back as an `Err` with bitscomp's
//! reason; a request is checked against its bounds before it goes (svc.rs), and its answer comes as an event. A
//! program's `X-BitsOS-Serve` service says its hello with `serving`: no window, the line only asks and requests.

use std::collections::VecDeque;
use std::io::Write;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use crate::frame::Frames;
use crate::look::{Look, Node};
use crate::msg::{Event, Outcome, ToDesk, ToProg, VERSION, decode, encode};
use crate::svc::{Kind, Note, Pages, Pick};

/// Where bitscomp listens for program windows: beside its Wayland socket in the session's runtime folder, both
/// of which bitscomp gives every program it starts (`XDG_RUNTIME_DIR`, `WAYLAND_DISPLAY`).
fn socket_path() -> Result<PathBuf, String> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).ok_or("XDG_RUNTIME_DIR is not set (not started in a BitsOS session)")?;
    let wl = std::env::var("WAYLAND_DISPLAY").ok().filter(|d| !d.is_empty()).ok_or("WAYLAND_DISPLAY is not set (not started in a BitsOS session)")?;
    Ok(PathBuf::from(dir).join(format!("{wl}.prog")))
}

/// A stream to bitscomp's program socket in this session, before any hello; Err: why there is none.
pub fn dial() -> Result<UnixStream, String> {
    let p = socket_path()?;
    UnixStream::connect(&p).map_err(|e| format!("{}: {e}", p.display()))
}

pub struct Client {
    stream: UnixStream,
    frames: Frames,
    /// The look as sent last (a patch is checked against it before it goes).
    look: Option<Look>,
    /// Events that came while `ask` waited for its answer, for `next`.
    queued: VecDeque<Event>,
    /// The id of the last question.
    asked: u64,
}

impl Client {
    /// Connects to bitscomp (`dial`) and opens window `window`.
    pub fn connect(window: &str) -> Result<Client, String> {
        Client::over(dial()?, window)
    }

    /// The hello on a stream made already; Err: bitscomp's reason for not opening the window.
    pub fn over(stream: UnixStream, window: &str) -> Result<Client, String> {
        Client::greet(stream, ToDesk::Hello { version: VERSION, window: window.into() })
    }

    /// The hello of window `window`'s service (its `.desktop` file's `X-BitsOS-Serve`) on a stream made already: a
    /// line without a window, for requests and questions only. Err: bitscomp's reason for not taking the line.
    pub fn serving(stream: UnixStream, window: &str) -> Result<Client, String> {
        Client::greet(stream, ToDesk::Serve { version: VERSION, window: window.into() })
    }

    fn greet(stream: UnixStream, hello: ToDesk) -> Result<Client, String> {
        let mut c = Client { stream, frames: Frames::default(), look: None, queued: VecDeque::new(), asked: 0 };
        c.send(&hello)?;
        match c.read()? {
            ToProg::Hello { version } if version == VERSION => Ok(c),
            ToProg::Hello { version } => Err(format!("bitscomp speaks version {version}, this program {VERSION}")),
            ToProg::Bye { why } => Err(why),
            ToProg::Event(e) => Err(format!("bitscomp sent {e:?} before its hello")),
            ToProg::Answer { id, .. } => Err(format!("bitscomp sent the answer {id} before its hello")),
        }
    }

    /// A message as its frame, refused when it is longer than a frame may be.
    fn framed(m: &ToDesk) -> Result<Vec<u8>, String> {
        let f = encode(m);
        if f.len() - 4 > crate::frame::MAX_FRAME {
            return Err(format!("the message is {} bytes long (at most {})", f.len() - 4, crate::frame::MAX_FRAME));
        }
        Ok(f)
    }

    fn send(&mut self, m: &ToDesk) -> Result<(), String> {
        let f = Client::framed(m)?;
        self.write(&f)
    }

    fn write(&mut self, frame: &[u8]) -> Result<(), String> {
        self.stream.write_all(frame).map_err(|e| format!("bitscomp's line: {e}"))
    }

    fn read(&mut self) -> Result<ToProg, String> {
        loop {
            if let Some(b) = self.frames.next_body() {
                return decode(&b?);
            }
            match self.frames.fill(&mut self.stream) {
                Ok(true) => {}
                Ok(false) => return Err("bitscomp ended the line".into()),
                Err(e) => return Err(format!("bitscomp's line: {e}")),
            }
        }
    }

    /// Sends the whole window, checked against the limits first.
    pub fn look(&mut self, look: &Look) -> Result<(), String> {
        crate::check::check(look)?;
        self.send(&ToDesk::Look(look.clone()))?;
        self.look = Some(look.clone());
        Ok(())
    }

    /// The look as bitscomp has it now (the last look with the patches since).
    pub fn shown(&self) -> Option<&Look> {
        self.look.as_ref()
    }

    /// Sends one part in place of the part with its id.
    pub fn patch(&mut self, part: &Node) -> Result<(), String> {
        let mut now = self.look.clone().ok_or("a patch before the first look")?;
        now.root.replace(part.clone()).map_err(|p| format!("the look has no part {}", p.id()))?;
        crate::check::check(&now)?;
        self.send(&ToDesk::Patch(part.clone()))?;
        self.look = Some(now);
        Ok(())
    }

    /// A notification under the program's name (its `.desktop` file's), shown as the desktop shows its own.
    pub fn notify(&mut self, title: &str, text: &str) -> Result<(), String> {
        let n = Note { title: title.into(), text: text.into() };
        crate::svc::note(&n)?;
        self.send(&ToDesk::Notify(n))
    }

    /// Asks Georg for a file of `kinds`, at most `max_bytes`, in BitsOS's file dialog titled `title`; the answer is
    /// `Event::Picked`, `Cancelled` or `Refused` with `id`.
    pub fn pick(&mut self, id: &str, title: &str, kinds: &[Kind], max_bytes: u64) -> Result<(), String> {
        let p = Pick { id: id.into(), title: title.into(), kinds: kinds.to_vec(), max_bytes };
        crate::svc::request_id(id)?;
        crate::svc::pick(&p)?;
        self.send(&ToDesk::Pick(p))
    }

    /// Has BitsOS make the PDF `pdf` into PNG pictures of `long_side` pixels; the answer is one `Event::Page` per
    /// page, or `Refused`, with `id`.
    pub fn pages(&mut self, id: &str, pdf: &[u8], long_side: u32) -> Result<(), String> {
        let p = Pages { id: id.into(), pdf: crate::svc::base64(pdf), long_side };
        crate::svc::request_id(id)?;
        crate::svc::pages(&p)?;
        self.send(&ToDesk::Pages(p))
    }

    /// The next event (waits for it); Err: the line ended, and why.
    pub fn next(&mut self) -> Result<Event, String> {
        if let Some(e) = self.queued.pop_front() {
            return Ok(e);
        }
        match self.read()? {
            ToProg::Event(e) => Ok(e),
            ToProg::Bye { why } => Err(why),
            ToProg::Hello { .. } => Err("bitscomp sent a second hello".into()),
            ToProg::Answer { id, .. } => Err(format!("bitscomp sent the answer {id} to no question")),
        }
    }

    /// Asks the AI Georg set up one question and waits for its answer: one JSON value that fits `schema`, or the
    /// outcome that says why there is none. `pictures` are the bytes of PNG or JPEG pictures. Events of the window
    /// that come meanwhile wait for `next`. Err: the line ended, and why.
    pub fn ask(&mut self, schema: &serde_json::Value, pictures: &[&[u8]], text: &str) -> Result<Outcome, String> {
        let id = self.asked + 1;
        // Every frame is made before the first goes: a question either goes whole or not at all.
        let mut frames = pictures.iter().map(|p| Client::framed(&ToDesk::Picture { id, data: bitsact::base64::encode(p) })).collect::<Result<Vec<_>, _>>()?;
        frames.push(Client::framed(&ToDesk::Ask { id, schema: schema.clone(), text: text.into() })?);
        self.asked = id;
        for f in &frames {
            self.write(f)?;
        }
        loop {
            match self.read()? {
                ToProg::Answer { id: got, outcome } if got == id => return Ok(outcome),
                ToProg::Answer { id: got, .. } => return Err(format!("bitscomp sent the answer {got}, the question is {id}")),
                ToProg::Event(e) => self.queued.push_back(e),
                ToProg::Bye { why } => return Err(why),
                ToProg::Hello { .. } => return Err("bitscomp sent a second hello".into()),
            }
        }
    }

    /// The line's socket, for a program that waits on several things at once: call `next` while `ready` says an
    /// event waits, then poll this for reading.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }

    /// Whether `next` answers without waiting for bitscomp.
    pub fn ready(&self) -> bool {
        !self.queued.is_empty() || self.frames.has_whole()
    }
}
