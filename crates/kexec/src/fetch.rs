//! Fetching a bundle's files (NW-3's HTTP GET, or a generation's files on the boot stick) straight into single
//! frames of the indirection list (R-1): the kernel ELF's segments as they stream by, the initramfs page by
//! page. No copy on the heap, no block larger than a page.

use crate::elf::{ElfError, ElfStream, ImageSink, Layout};
use crate::frames::{Staging, budget, no_memory};
use crate::kimage::{Mem, PAGE, frames_for, pages_within};
use crate::stage::StageError;
use crate::Fnv;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use net::http::{self, HttpError, Options};

/// Hostile-input bound: the kernel file (mostly debug info, never stored) may be at most this long.
pub const KERNEL_FILE_MAX: u64 = 1 << 30;
/// The stick read buffer (heap, for `FileRef::Stick` only; the bytes go on into frames at once).
const STICK_PIECE: usize = 1 << 20;

pub(crate) fn http_text(what: &str, url: &str, e: &HttpError) -> String {
    match e {
        HttpError::Status(c) => format!("{what}: {url} answered HTTP {c}"),
        HttpError::TooLarge { limit } => format!("{what}: {url} is too big: more than {limit} bytes (the limit is what the running kernel can spare, or the file bound)"),
        HttpError::Connect(n) => format!("{what}: cannot connect to {url}: {n:?}"),
        HttpError::TimedOut => format!("{what}: {url} timed out"),
        e => format!("{what}: {url}: {e:?}"),
    }
}

pub(crate) fn options(limit: u64, deadline_ns: u64) -> Options {
    let mut o = Options::new(limit);
    let left = deadline_ns.saturating_sub(time::now_ns());
    o.timeout_ns = left.saturating_sub(500_000_000).max(1_000_000_000);
    o.idle_ns = o.idle_ns.min(o.timeout_ns);
    o
}

/// One file of a bundle: a URL (over http from the LAN) or a generation's file on the boot stick (RB-9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileRef {
    Url(String),
    Stick { generation: u32, name: &'static str },
}

impl FileRef {
    pub fn label(&self) -> String {
        match self {
            FileRef::Url(u) => u.clone(),
            FileRef::Stick { generation, name } => format!("stick \\BITSOS2\\SYS\\{generation}\\{name}"),
        }
    }
}

enum ReadError {
    /// The sink refused (out of memory, a bad ELF).
    Sink,
    Failed(StageError),
}

/// Streams `f` to `sink`, at most `limit` bytes, until `deadline_ns`. Returns the byte count.
fn read_file(what: &str, f: &FileRef, limit: u64, deadline_ns: u64, sink: &mut dyn FnMut(&[u8]) -> Result<(), ()>) -> Result<u64, ReadError> {
    let mut bytes = 0u64;
    match f {
        FileRef::Url(url) => {
            let sock = net::stack().ok_or_else(|| ReadError::Failed(StageError::NotReady(String::from("no network stack"))))?;
            http::get_to(sock, url, &options(limit, deadline_ns), &mut |d| {
                bytes += d.len() as u64;
                sink(d)
            })
            .map_err(|e| match e {
                HttpError::Sink => ReadError::Sink,
                e => ReadError::Failed(StageError::Fetch(http_text(what, url, &e))),
            })?;
        }
        FileRef::Stick { generation, name } => {
            let label = f.label();
            let failed = |t: String| ReadError::Failed(StageError::Fetch(t));
            // Piece by piece from the stick (never the whole file in RAM: the sink places it); the deadline is
            // checked between pieces, each piece is one bounded USB transfer chain.
            let mut buf = Vec::new();
            buf.try_reserve_exact(STICK_PIECE).map_err(|_| ReadError::Failed(StageError::Bad(no_memory("a read buffer", STICK_PIECE as u64, budget()))))?;
            buf.resize(STICK_PIECE, 0);
            let r = fs_fat::stick::with_sys(|s| -> Result<(), ReadError> {
                loop {
                    if time::now_ns() >= deadline_ns {
                        return Err(failed(format!("{what}: {label}: timed out after {} bytes", bytes)));
                    }
                    let got = s.read_at(*generation, name, bytes, &mut buf).map_err(|e| failed(format!("{what}: {label}: {}", crate::install::errno_name(e))))?;
                    if got == 0 {
                        return Ok(());
                    }
                    if bytes + got as u64 > limit {
                        return Err(ReadError::Failed(StageError::Bad(format!(
                            "{what}: {label} is too big: more than {limit} bytes (the limit is what the running kernel can spare, or the file bound)"
                        ))));
                    }
                    bytes += got as u64;
                    sink(&buf[..got]).map_err(|()| ReadError::Sink)?;
                }
            });
            match r {
                Ok(r) => r?,
                Err(e) => return Err(ReadError::Failed(StageError::NotReady(format!("{what}: {label}: {}", crate::install::errno_name(e))))),
            }
        }
    }
    Ok(bytes)
}

/// GP-GUARD: a Reload jumps straight into the new kernel, with no loader in between to judge it. Where the
/// internal disks are off limits (`nvme_bind=off`), an image without the disk guard's mark would bind the NVMe
/// driver, so it is refused; everywhere else every kernel passes (pure; host-tested).
pub fn reload_guard(marked: bool, internal_off: bool) -> Result<(), &'static str> {
    if internal_off && !marked { Err(crate::install::check::UNGUARDED) } else { Ok(()) }
}

/// The new kernel's image: at `layout` one zeroed frame per page of its span (the ELF has gaps and bss) as
/// segment `seg` of the list; the segments are written into them as they stream in.
struct KernelSink<'a> {
    st: &'a mut Staging,
    seg: Option<usize>,
}

impl ImageSink for KernelSink<'_> {
    fn layout(&mut self, l: &Layout) -> Result<(), String> {
        // Live: the fetch's socket buffers came from the same pool after the stage began.
        let spare = self.st.mem.left();
        let refused = || no_memory("the kernel image", l.span, spare);
        // Refused before a single frame is taken (the span is the hostile ELF's word, up to 1 GiB): its pages,
        // the list frames naming them, and the list's DEST entry.
        let pages = l.span.div_ceil(PAGE);
        if (pages + frames_for(pages)) * PAGE > spare {
            return Err(refused());
        }
        let seg = self.st.list.begin(&mut self.st.mem).map_err(|_| refused())?;
        self.seg = Some(seg);
        for _ in 0..pages {
            let f = self.st.mem.alloc().ok_or_else(refused)?;
            self.st.mem.zero(f, PAGE);
            self.st.list.add(&mut self.st.mem, f).map_err(|_| refused())?;
        }
        Ok(())
    }
    fn write(&mut self, off: u64, data: &[u8]) -> Result<(), String> {
        let seg = self.seg.ok_or("no image frames")?;
        if !self.st.list.write(&mut self.st.mem, seg, off, data) {
            return Err(String::from("a segment write past the image"));
        }
        Ok(())
    }
}

/// What `fetch_kernel` found: the layout, the list segment, the file's bytes and its kernel id (FNV-1a 64).
pub struct Kernel {
    pub layout: Layout,
    pub seg: usize,
    pub file_bytes: u64,
    pub fnv: u64,
}

/// Streams the kernel ELF into the list's image segment.
pub fn fetch_kernel(f: &FileRef, st: &mut Staging, deadline_ns: u64) -> Result<Kernel, StageError> {
    let label = f.label();
    let mut stream = ElfStream::new();
    let mut sink = KernelSink { st, seg: None };
    let mut err: Option<ElfError> = None;
    let mut fnv = Fnv::new();
    // GP-GUARD: the disk guard's mark, looked for while the file streams by.
    let mut mark = gp_platform::disk_rule::marker::Scan::new();
    let r = read_file("kernel", f, KERNEL_FILE_MAX, deadline_ns, &mut |d| {
        fnv.update(d);
        mark.feed(d);
        stream.feed(d, &mut sink).map_err(|e| err = Some(e))
    });
    if let Some(e) = err {
        return Err(StageError::Bad(format!("kernel {label}: {}", e.describe())));
    }
    let file_bytes = match r {
        Ok(b) => b,
        Err(ReadError::Sink) => return Err(StageError::Bad(format!("kernel {label}: refused while it was read"))),
        Err(ReadError::Failed(e)) => return Err(e),
    };
    let layout = stream.finish().map_err(|e| StageError::Bad(format!("kernel {label}: {}", e.describe())))?;
    if let Err(why) = reload_guard(mark.found(), block::policy::internal_disks_off()) {
        klog::event!(Warn, "kexec", "reload.unguarded"; "the kernel is older than the disk guard: not started on this machine");
        return Err(StageError::Bad(format!("kernel {label}: {why}")));
    }
    let seg = sink.seg.ok_or_else(|| StageError::Bad(format!("kernel {label}: no image")))?;
    Ok(Kernel { layout, seg, file_bytes, fnv: fnv.finish() })
}

/// Streams the initramfs into a new list segment, page by page; the last page's tail is zeroed.
/// Returns `(segment, size, fnv)`.
pub fn fetch_initrd(f: &FileRef, st: &mut Staging, deadline_ns: u64) -> Result<(usize, u64, u64), StageError> {
    let label = f.label();
    let spare = st.mem.left();
    // The list frames naming the pages come on top of the bytes.
    let limit = pages_within(spare / PAGE) * PAGE;
    let seg = st.list.begin(&mut st.mem).map_err(|_| StageError::Bad(no_memory("the initramfs", PAGE, spare)))?;
    let mut total = 0u64;
    let mut fnv = Fnv::new();
    // The frame being filled and how far.
    let mut cur: Option<(u64, u64)> = None;
    let r = read_file("initramfs", f, limit, deadline_ns, &mut |mut d: &[u8]| {
        fnv.update(d);
        total += d.len() as u64;
        while !d.is_empty() {
            let (frame, fill) = match cur {
                Some((fr, fill)) if fill < PAGE => (fr, fill),
                _ => {
                    let fr = st.mem.alloc().ok_or(())?;
                    st.list.add(&mut st.mem, fr).map_err(|_| ())?;
                    (fr, 0)
                }
            };
            let n = ((PAGE - fill) as usize).min(d.len());
            st.mem.write(frame + fill, &d[..n]);
            cur = Some((frame, fill + n as u64));
            d = &d[n..];
        }
        Ok(())
    });
    match r {
        Ok(_) => {}
        Err(ReadError::Sink) => return Err(StageError::Bad(no_memory("the initramfs (more than this, still downloading)", total, spare))),
        Err(ReadError::Failed(e)) => return Err(e),
    }
    if total == 0 {
        return Err(StageError::Bad(format!("initramfs {label} is empty")));
    }
    if let Some((fr, fill)) = cur.filter(|&(_, fill)| fill < PAGE) {
        st.mem.zero(fr + fill, PAGE - fill);
    }
    Ok((seg, total, fnv.finish()))
}
