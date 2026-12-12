//! Wave 60: the line between the file view's own process (`bitscomp page dateien`, files_proc) and the compositor
//! (files_page). The process owns the engine and the view's state and sends what is to be drawn (`Look`); the
//! compositor draws it and starts programs for it in the room of its window. Frames are progwin's length frame (the
//! one reader of every line of bitscomp's own processes, FP-1); both ends are this one binary, so the format has no
//! version.

use std::io::{self, Read};

use crate::files_look::Look;
use crate::library::FileExec;

pub use progwin::frame::Out;

/// How the compositor draws the view (the theme's numbers the layout depends on).
#[derive(Clone, Debug, PartialEq)]
pub struct Geo {
    /// Board px to physical px (`Theme::board`).
    pub board: f64,
    /// Logical px to physical px (`Theme::scale`).
    pub scale: f64,
    /// theme.font.size's factor on every text.
    pub text_k: f32,
    pub display: String,
    pub ui: String,
    pub mono: String,
    pub dark: bool,
}

/// A program of the library (bitscomp's one index, library.rs) as the file view offers it for a file (Georg
/// 27.11.: "Anderes Programm wählen …", Brave for pictures; 28.11.: "Öffnen mit" by its MIME types): its command
/// without a file, which "Anderes Programm wählen …" appends, and what the engine needs for "Öffnen mit".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibProgram {
    pub id: String,
    pub name: String,
    pub argv: Vec<String>,
    /// A Windows program (through Wine): it takes the file by its Windows path.
    pub windows: bool,
    /// What "Anderes Programm wählen …"'s search looks at besides the name, as the library's search does.
    pub generic: String,
    pub keywords: Vec<String>,
    /// The program its Exec starts (library `Entry::program_name`).
    pub program: String,
    pub mime_types: Vec<String>,
    /// The desktop file ids mimeapps.list names it by.
    pub desktop_ids: Vec<String>,
    /// How its `.desktop` Exec opens a file.
    pub file_exec: Option<FileExec>,
}

/// Compositor to process.
#[derive(Clone, Debug, PartialEq)]
pub enum ToView {
    Geo(Geo),
    /// A program the view asked for could not start (the reason in one line).
    StartFailed(String),
    /// The library's programs that open files, A to Z; sent at the start and whenever the library changed.
    Programs(Vec<LibProgram>),
    /// Wave 62: the program's request this file dialog answers (once, right after the link opened).
    Dialog(Box<crate::files_dialog::Request>),
    /// Wave 62: the dialog's program window went (or its request was answered otherwise): it ends unanswered.
    Ended,
    /// Enter in the desktop's address bar while this view is the window shown (Georg 28.11.): go to this place,
    /// as Enter in the view's own address line does.
    Go(String),
}

/// Process to compositor.
#[derive(Clone, Debug, PartialEq)]
pub enum ToDesk {
    Look(Box<Look>),
    /// Start `argv` as a program of the room this window is in.
    Start(Vec<String>),
    /// Wave 61: the BitsOS look's (files_bits_look); a window's process sends one kind only.
    Bits(Box<crate::files_bits_look::BitsLook>),
    /// Wave 62: a file dialog's own parts, beside its view's look.
    Dialog(Box<crate::files_dialog_look::DialogLook>),
    /// Wave 62: a file dialog's one answer (it ends after it).
    Answer(crate::files_dialog::Answer),
    /// Wave 63: a thumbnail's pixels under the id the next looks name it by (files_thumbs); sent once, before the
    /// first look that shows it; bitscomp keeps those the latest look names.
    Thumb(u64, crate::icon_png::Argb),
}

#[derive(Debug, PartialEq, Eq)]
pub struct WireError(pub String);

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Default)]
pub struct Enc(pub Vec<u8>);

pub struct Dec<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Dec<'a> {
    pub fn new(b: &'a [u8]) -> Dec<'a> {
        Dec { b, at: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], WireError> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.b.len()).ok_or_else(|| WireError(format!("frame ends at byte {} of {}", self.at, self.b.len())))?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }

    pub fn done(&self) -> Result<(), WireError> {
        if self.at == self.b.len() { Ok(()) } else { Err(WireError(format!("{} bytes left over", self.b.len() - self.at))) }
    }
}

/// A value that crosses the line.
pub trait Wire: Sized {
    fn put(&self, e: &mut Enc);
    fn get(d: &mut Dec) -> Result<Self, WireError>;
}

macro_rules! wire_num {
    ($($t:ty),*) => {$(
        impl Wire for $t {
            fn put(&self, e: &mut Enc) {
                e.0.extend_from_slice(&self.to_le_bytes());
            }
            fn get(d: &mut Dec) -> Result<Self, WireError> {
                let b = d.take(std::mem::size_of::<$t>())?;
                Ok(<$t>::from_le_bytes(b.try_into().map_err(|_| WireError("short number".into()))?))
            }
        }
    )*};
}
wire_num!(u8, u32, u64, i32, f32, f64);

impl Wire for bool {
    fn put(&self, e: &mut Enc) {
        e.0.push(*self as u8);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        match u8::get(d)? {
            0 => Ok(false),
            1 => Ok(true),
            n => Err(WireError(format!("{n} is no bool"))),
        }
    }
}

impl Wire for usize {
    fn put(&self, e: &mut Enc) {
        (*self as u64).put(e);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        usize::try_from(u64::get(d)?).map_err(|_| WireError("count too big".into()))
    }
}

impl Wire for String {
    fn put(&self, e: &mut Enc) {
        self.len().put(e);
        e.0.extend_from_slice(self.as_bytes());
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        let n = usize::get(d)?;
        String::from_utf8(d.take(n)?.to_vec()).map_err(|_| WireError("text is no UTF-8".into()))
    }
}

/// Wave 62: a name or a path as its bytes (a name that is no text crosses whole).
impl Wire for std::ffi::OsString {
    fn put(&self, e: &mut Enc) {
        use std::os::unix::ffi::OsStrExt;
        let b = self.as_bytes();
        b.len().put(e);
        e.0.extend_from_slice(b);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        use std::os::unix::ffi::OsStringExt;
        let n = usize::get(d)?;
        Ok(std::ffi::OsString::from_vec(d.take(n)?.to_vec()))
    }
}

impl Wire for std::path::PathBuf {
    fn put(&self, e: &mut Enc) {
        self.as_os_str().to_os_string().put(e);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        Ok(std::ffi::OsString::get(d)?.into())
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn put(&self, e: &mut Enc) {
        self.len().put(e);
        for x in self {
            x.put(e);
        }
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        let n = usize::get(d)?;
        // Each element takes at least one byte: a count beyond the frame is refused before anything is reserved.
        if n > d.b.len() - d.at {
            return Err(WireError(format!("{n} elements in a frame of {} bytes", d.b.len())));
        }
        (0..n).map(|_| T::get(d)).collect()
    }
}

impl<T: Wire> Wire for Option<T> {
    fn put(&self, e: &mut Enc) {
        match self {
            None => e.0.push(0),
            Some(x) => {
                e.0.push(1);
                x.put(e);
            }
        }
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        Ok(if bool::get(d)? { Some(T::get(d)?) } else { None })
    }
}

impl<T: Wire> Wire for Box<T> {
    fn put(&self, e: &mut Enc) {
        (**self).put(e);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        T::get(d).map(Box::new)
    }
}

impl<A: Wire, B: Wire> Wire for (A, B) {
    fn put(&self, e: &mut Enc) {
        self.0.put(e);
        self.1.put(e);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        Ok((A::get(d)?, B::get(d)?))
    }
}

impl<A: Wire, B: Wire, C: Wire, D: Wire> Wire for (A, B, C, D) {
    fn put(&self, e: &mut Enc) {
        self.0.put(e);
        self.1.put(e);
        self.2.put(e);
        self.3.put(e);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        Ok((A::get(d)?, B::get(d)?, C::get(d)?, D::get(d)?))
    }
}

/// `Wire` for a struct, field by field in the order named.
#[macro_export]
macro_rules! wire_struct {
    ($t:ident { $($f:ident),* $(,)? }) => {
        impl $crate::files_wire::Wire for $t {
            fn put(&self, e: &mut $crate::files_wire::Enc) {
                $(self.$f.put(e);)*
            }
            fn get(d: &mut $crate::files_wire::Dec) -> Result<Self, $crate::files_wire::WireError> {
                Ok($t { $($f: $crate::files_wire::Wire::get(d)?),* })
            }
        }
    };
}

/// `Wire` for an enum without data, by its place in the list given, which must be the declaration's order (checked
/// when it compiles, so `as u8` is the place); `T::ALL` is that list.
#[macro_export]
macro_rules! wire_enum {
    ($t:ident { $($v:ident),* $(,)? }) => {
        impl $t {
            pub const ALL: [$t; <[&str]>::len(&[$(stringify!($v)),*])] = [$($t::$v),*];
        }
        const _: () = {
            let mut i = 0;
            while i < $t::ALL.len() {
                assert!($t::ALL[i] as usize == i, "wire_enum lists the variants in their declaration order");
                i += 1;
            }
        };
        impl $crate::files_wire::Wire for $t {
            fn put(&self, e: &mut $crate::files_wire::Enc) {
                (*self as u8).put(e);
            }
            fn get(d: &mut $crate::files_wire::Dec) -> Result<Self, $crate::files_wire::WireError> {
                let n = <u8 as $crate::files_wire::Wire>::get(d)? as usize;
                $t::ALL.get(n).copied().ok_or_else(|| $crate::files_wire::WireError(format!("{} has no value {n}", stringify!($t))))
            }
        }
    };
}

wire_struct!(Geo { board, scale, text_k, display, ui, mono, dark });

/// A thumbnail's pixels: its size, then its premultiplied ARGB words, as many as the size says.
impl Wire for crate::icon_png::Argb {
    fn put(&self, e: &mut Enc) {
        self.w.put(e);
        self.h.put(e);
        self.px.put(e);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        let (w, h, px) = (u32::get(d)?, u32::get(d)?, Vec::<u32>::get(d)?);
        if px.len() as u64 != w as u64 * h as u64 {
            return Err(WireError(format!("a picture of {w}x{h} with {} pixels", px.len())));
        }
        Ok(crate::icon_png::Argb { w, h, px })
    }
}
wire_struct!(LibProgram { id, name, argv, windows, generic, keywords, program, mime_types, desktop_ids, file_exec });
wire_struct!(FileExec { head, line, icon, location });

impl Wire for ToView {
    fn put(&self, e: &mut Enc) {
        match self {
            ToView::Geo(g) => {
                0u8.put(e);
                g.put(e);
            }
            ToView::StartFailed(s) => {
                1u8.put(e);
                s.put(e);
            }
            ToView::Programs(p) => {
                2u8.put(e);
                p.put(e);
            }
            ToView::Dialog(r) => {
                3u8.put(e);
                r.put(e);
            }
            ToView::Ended => 4u8.put(e),
            ToView::Go(t) => {
                5u8.put(e);
                t.put(e);
            }
        }
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        match u8::get(d)? {
            0 => Ok(ToView::Geo(Geo::get(d)?)),
            1 => Ok(ToView::StartFailed(String::get(d)?)),
            2 => Ok(ToView::Programs(Vec::get(d)?)),
            3 => Ok(ToView::Dialog(Box::get(d)?)),
            4 => Ok(ToView::Ended),
            5 => Ok(ToView::Go(String::get(d)?)),
            n => Err(WireError(format!("no message {n} to the view"))),
        }
    }
}

impl Wire for ToDesk {
    fn put(&self, e: &mut Enc) {
        match self {
            ToDesk::Look(l) => {
                0u8.put(e);
                l.put(e);
            }
            ToDesk::Start(a) => {
                1u8.put(e);
                a.put(e);
            }
            ToDesk::Bits(l) => {
                2u8.put(e);
                l.put(e);
            }
            ToDesk::Dialog(l) => {
                3u8.put(e);
                l.put(e);
            }
            ToDesk::Answer(a) => {
                4u8.put(e);
                a.put(e);
            }
            ToDesk::Thumb(id, img) => {
                5u8.put(e);
                id.put(e);
                img.put(e);
            }
        }
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        match u8::get(d)? {
            0 => Ok(ToDesk::Look(Box::get(d)?)),
            1 => Ok(ToDesk::Start(Vec::get(d)?)),
            2 => Ok(ToDesk::Bits(Box::get(d)?)),
            3 => Ok(ToDesk::Dialog(Box::get(d)?)),
            4 => Ok(ToDesk::Answer(crate::files_dialog::Answer::get(d)?)),
            5 => Ok(ToDesk::Thumb(u64::get(d)?, crate::icon_png::Argb::get(d)?)),
            n => Err(WireError(format!("no message {n} to the desktop"))),
        }
    }
}

/// One message as a frame.
pub fn frame<T: Wire>(m: &T) -> Vec<u8> {
    let mut e = Enc(progwin::frame::open());
    m.put(&mut e);
    progwin::frame::seal(e.0)
}

/// The messages of a peer: progwin's frames, each body read as one `T`.
#[derive(Default)]
pub struct Frames(progwin::frame::Frames);

impl Frames {
    /// Reads what `r` has now; Ok(false): the peer closed.
    pub fn fill(&mut self, r: &mut impl Read) -> io::Result<bool> {
        self.0.fill(r)
    }

    /// The next whole message, if one is there.
    pub fn next<T: Wire>(&mut self) -> Option<Result<T, WireError>> {
        Some(self.0.next_body()?.map_err(WireError).and_then(|b| {
            let mut d = Dec::new(&b);
            T::get(&mut d).and_then(|m| d.done().map(|()| m))
        }))
    }
}

/// The socket both ends meet at: beside the control socket, named after the Wayland socket.
pub fn socket_path(wayland_socket: &str) -> std::path::PathBuf {
    crate::rundir::dir().join(format!("{wayland_socket}.files"))
}
