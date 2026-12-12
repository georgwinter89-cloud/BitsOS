//! GPY-PASTE: the clipboard's text for bitscomp's own fields (the assistant's input line, the pages' fields).
//! Its owner is asked in this order: a Wayland program (its data source writes into a pipe), bitscomp itself (the
//! report it copied, `sys_clip`: no pipe needed), an X11 program (bitscomp's bridge, `xsel`, writes the pipe).
//! The pipe is read on a thread of its own with a deadline and a size cap (B4): a program that never writes or
//! writes without end cannot hold the compositor's loop. What is read is no business of the log: lines here say
//! why a paste failed, never what it held.

use std::io::{ErrorKind, PipeReader, Read, Write};
use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use smithay::input::keyboard::{Keysym, ModifiersState};
use smithay::wayland::selection::SelectionTarget;
use smithay::wayland::selection::data_device::{
    SelectionRequestError, current_data_device_selection_userdata, request_data_device_client_selection,
};

use crate::settings_write::wipe_bytes;
use crate::state::App;

/// Without a new byte for this long the owner is taken as stuck.
pub const IDLE: Duration = Duration::from_secs(2);
/// A paste of a field's text is over after this long however the owner trickles.
pub const TOTAL: Duration = Duration::from_secs(5);
/// A single-line field reads no more than this.
pub const LINE_CAP: usize = 64 << 10;

/// Where the clipboard's text comes from.
pub enum Source {
    /// bitscomp's own copy (`sys_clip`).
    Own(String),
    /// A pipe its owner (a Wayland program, or the X11 bridge for an X program) writes into.
    Pipe(Piped),
    /// Nobody owns the clipboard, or not as text.
    None,
}

/// The owner's pipe, and the form a path in it takes in the receiving room (wave 62, `clip_rooms`).
pub struct Piped {
    pub r: PipeReader,
    pub form: Option<laufwerke::Form>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// No text on the clipboard (no owner, no text kind, nothing written, no UTF-8).
    Empty,
    /// Its owner stopped giving the text (`IDLE`, or the `total` of the limits).
    Slow,
    /// More than the field takes.
    TooLong,
    Failed,
}

/// How much is read, and what of it is kept.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub cap: usize,
    pub idle: Duration,
    /// None: no end of its own; only `idle` ends an owner that stops giving.
    pub total: Option<Duration>,
    /// A single-line field: only the first line that is not blank, without the spaces around it.
    pub line: bool,
}

impl Limits {
    pub const LINE: Limits = Limits { cap: LINE_CAP, idle: IDLE, total: Some(TOTAL), line: true };
    /// Wave 60: a list of files (the file view's paste) has no size of its own to stop at (no fixed limits,
    /// Georg 14.10.), and no time either (wave 61): a long list from a slow but steady owner is read whole; only
    /// an owner that stops giving for `IDLE` is given up.
    pub const FILES: Limits = Limits { cap: usize::MAX, idle: IDLE, total: None, line: false };
}

/// Ctrl+V or Shift+Insert (no other modifier with them).
pub fn is_paste(sym: Keysym, mods: &ModifiersState) -> bool {
    match sym {
        Keysym::v | Keysym::V => mods.ctrl && !mods.alt && !mods.logo,
        Keysym::Insert | Keysym::KP_Insert => mods.shift && !mods.ctrl && !mods.alt && !mods.logo,
        _ => false,
    }
}

/// A log line of a paste (in a host test also kept, to prove no text is ever in one).
pub fn log(line: &str) {
    eprintln!("bitscomp: paste: {line}");
    #[cfg(test)]
    LOG.with(|l| l.borrow_mut().push(line.to_string()));
}

#[cfg(test)]
thread_local! {
    pub static LOG: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl App {
    /// The clipboard's owner is asked for its text, for a field in room `to` (None: one in no room).
    pub(crate) fn clip_source(&mut self, to: Option<crate::room::RoomKind>) -> Source {
        for mime in crate::xsel::PREFERRED {
            let Ok((r, w)) = std::io::pipe() else { return Source::None };
            let form = self.clip_form(mime, to);
            match request_data_device_client_selection(&self.seat, mime.to_string(), OwnedFd::from(w)) {
                Ok(()) => return Source::Pipe(Piped { r, form }),
                Err(SelectionRequestError::ServerSideSelection) => {
                    // bitscomp's own copy (its selection has these kinds), else an X11 program's through the bridge.
                    if current_data_device_selection_userdata(&self.seat).is_some()
                        && let Some(t) = self.sys.clip.clone()
                    {
                        return Source::Own(t);
                    }
                    let Ok((r, w)) = std::io::pipe() else { return Source::None };
                    crate::xwayland::send_selection(
                        self,
                        SelectionTarget::Clipboard,
                        mime.to_string(),
                        OwnedFd::from(w),
                    );
                    return Source::Pipe(Piped { r, form });
                }
                Err(SelectionRequestError::NoSelection) => return Source::None,
                Err(SelectionRequestError::InvalidMimetype) => continue,
            }
        }
        Source::None
    }
}

impl Piped {
    /// The text as `read` gives it, a path in it converted first: the whole text is one path or nothing is
    /// converted, so a field's first line of several is never one (a cut text is not whole either).
    pub fn read(self, lim: Limits) -> Result<String, Why> {
        let (data, cut) = gather(self.r, lim)?;
        kept(if cut { data } else { crate::clip_rooms::across(self.form, data) }, lim, cut)
    }
}

/// The text from the pipe's reading end, within `lim` (`read` on a thread of its own: it waits).
pub fn read(r: PipeReader, lim: Limits) -> Result<String, Why> {
    let (data, cut) = gather(r, lim)?;
    kept(data, lim, cut)
}

/// `keep` of the bytes read, which are wiped then.
fn kept(mut data: Vec<u8>, lim: Limits, cut: bool) -> Result<String, Why> {
    let text = keep(&data, lim.line, cut);
    wipe_bytes(&mut data);
    text
}

/// The bytes from the pipe's reading end within `lim`, and whether the cap cut them (`lim.line`: read up to the
/// end of the first line that is not blank).
fn gather(r: PipeReader, lim: Limits) -> Result<(Vec<u8>, bool), Why> {
    let (mut data, mut cut) = (Vec::new(), false);
    let out = pull(r, lim.idle, lim.total, |piece| {
        let room = lim.cap.saturating_sub(data.len());
        data.extend_from_slice(&piece[..piece.len().min(room)]);
        cut = piece.len() > room;
        !cut && !(lim.line && line_done(&data))
    });
    match out {
        Ok(()) => Ok((data, cut)),
        Err(why) => {
            wipe_bytes(&mut data);
            Err(why)
        }
    }
}

/// Reads the pipe's reading end to its end, each piece handed to `take` (false: no more is wanted) and wiped
/// then; an owner that gives nothing for `idle`, or still gives after `total`, is `Slow`.
pub fn pull(r: PipeReader, idle: Duration, total: Option<Duration>, mut take: impl FnMut(&[u8]) -> bool) -> Result<(), Why> {
    if let Err(e) = crate::xsel::nonblocking(&r) {
        log(&format!("the clipboard's pipe cannot be read without waiting: {e}"));
        return Err(Why::Failed);
    }
    let mut r = r;
    let mut buf = [0u8; 16384];
    let (start, mut last) = (Instant::now(), Instant::now());
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                let more = take(&buf[..n]);
                wipe_bytes(&mut buf[..n]);
                last = Instant::now();
                if !more {
                    return Ok(());
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                if last.elapsed() > idle || total.is_some_and(|t| start.elapsed() > t) {
                    return Err(Why::Slow);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return Err(Why::Failed),
        }
    }
}

/// Hands `data` to a program that pastes, into the pipe it gave, on a thread of its own (B4: the reader may be
/// slow); a reader that takes nothing for `IDLE` is taken as stuck and its pipe closed, so no writer waits for ever.
/// bitscomp's own copy (`sys_clip`) and the file view's both give theirs this way.
pub fn hand_over(fd: OwnedFd, data: Vec<u8>) {
    let spawned = std::thread::Builder::new().name("bitscomp-clip".into()).spawn(move || {
        crate::report::written("clip.write_failed", "clipboard pipe", give(fd, &data));
    });
    if let Err(e) = spawned {
        crate::report::error("clip.no_thread", e);
    }
}

/// The writing of `hand_over`.
pub fn give(fd: OwnedFd, data: &[u8]) -> std::io::Result<()> {
    give_on(&mut writer(fd)?, data)
}

/// The pipe a program reads a paste from, written without waiting (`give_on`).
pub fn writer(fd: OwnedFd) -> std::io::Result<std::fs::File> {
    let f = std::fs::File::from(fd);
    crate::xsel::nonblocking(&f)?;
    Ok(f)
}

/// `data` into the pipe of `writer`; a reader that takes nothing for `IDLE` is taken as stuck.
pub fn give_on(f: &mut std::fs::File, data: &[u8]) -> std::io::Result<()> {
    let (mut at, mut last) = (0, Instant::now());
    while at < data.len() {
        match f.write(&data[at..]) {
            Ok(0) => return Err(std::io::Error::from(ErrorKind::WriteZero)),
            Ok(n) => {
                at += n;
                last = Instant::now();
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                if last.elapsed() > IDLE {
                    return Err(std::io::Error::new(ErrorKind::TimedOut, format!("the reader took nothing for {} s", IDLE.as_secs())));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The first line that is not blank has ended.
fn line_done(data: &[u8]) -> bool {
    let mut seen = false;
    for &b in data {
        match b {
            b'\n' | b'\r' if seen => return true,
            b' ' | b'\t' | b'\n' | b'\r' => {}
            _ => seen = true,
        }
    }
    false
}

/// What of the bytes read is the paste: the text (a cut in a character drops its piece), or its first line.
fn keep(data: &[u8], line: bool, cut: bool) -> Result<String, Why> {
    let valid = match std::str::from_utf8(data) {
        Ok(s) => s,
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&data[..e.valid_up_to()]).expect("the bytes before valid_up_to are UTF-8"),
        Err(_) => return Err(Why::Empty),
    };
    if !line {
        if cut {
            log(&format!("the clipboard holds more than {} KiB: only its start is pasted", data.len() >> 10));
        }
        return if valid.is_empty() { Err(Why::Empty) } else { Ok(valid.to_string()) };
    }
    // A line cut by the cap is not the whole line (a token would be stored broken).
    if cut && !line_done(data) {
        return Err(Why::TooLong);
    }
    first_line(valid).ok_or(Why::Empty)
}

/// The first line that is not blank, without the spaces around it; its tabs become spaces, other control
/// characters go.
pub fn first_line(text: &str) -> Option<String> {
    let l = text.split(['\n', '\r']).map(str::trim).find(|l| !l.is_empty())?;
    Some(l.chars().filter_map(|c| if c == '\t' { Some(' ') } else { (!c.is_control()).then_some(c) }).collect())
}

#[cfg(test)]
#[path = "clip_read_tests.rs"]
mod tests;
