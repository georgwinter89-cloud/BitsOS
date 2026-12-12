//! What several ktest files of this crate share: whether a test program is on the image, a line-by-line
//! comparison against CachyOS's transcripts, a syscall played on a held process's thread, such a held test
//! process, and a real program from machine code with its reaper.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use hal::entry::UserContext;
use proc::Process;

const SEC: u64 = 1_000_000_000;
/// `exit_group(0)`: the program's own code never runs (the test thread plays its syscalls).
const EXIT0: [u8; 9] = [0xb8, 0xe7, 0, 0, 0, 0x31, 0xff, 0x0f, 0x05];
const SCRATCH: u64 = 1 << 16;

pub(crate) fn have(path: &str) -> bool {
    vfs::root_ns().lookup(path).is_ok()
}

/// The lines of `got` that differ from `want`, missing ones and the count of extra ones.
pub(crate) fn diff(got: &str, want: &str) -> Vec<String> {
    let g: Vec<&str> = got.lines().collect();
    let mut d = Vec::new();
    for (i, w) in want.lines().enumerate() {
        match g.get(i) {
            Some(l) if *l == w => {}
            Some(l) => d.push(format!("line {}: got {l:?}, want {w:?}", i + 1)),
            None => d.push(format!("line {}: missing, want {w:?}", i + 1)),
        }
    }
    if g.len() > want.lines().count() {
        d.push(format!("{} extra lines", g.len() - want.lines().count()));
    }
    d
}

/// The lines of `got` that differ from `want`, Linux's line first in each message, except those `known(got_line,
/// want_line)` calls a listed difference. It words its messages unlike `diff` because the tests that use it kept
/// their own words when they were joined.
pub(crate) fn diff_known(got: &str, want: &str, known: &dyn Fn(&str, &str) -> bool) -> Vec<String> {
    let g: Vec<&str> = got.lines().collect();
    let mut d = Vec::new();
    for (i, w) in want.lines().enumerate() {
        let gl = g.get(i).copied().unwrap_or("<missing>");
        if gl != w && !known(gl, w) {
            d.push(format!("line {}: linux '{w}' got '{gl}'", i + 1));
        }
    }
    if g.len() > want.lines().count() {
        d.push(format!("{} extra lines", g.len() - want.lines().count()));
    }
    d
}

/// Syscall `n` with `args` (at most six) on thread `th` of `p` through the real dispatcher, as the program would
/// make it; what it returns in rax.
pub(crate) fn play(p: &Arc<Process>, th: &Arc<proc::Thread>, ctx: &mut UserContext, n: usize, args: &[u64]) -> i64 {
    let mut a = [0u64; 6];
    a[..args.len()].copy_from_slice(args);
    let r = &mut ctx.regs;
    (r.rax, r.rdi, r.rsi, r.rdx, r.r10, r.r8, r.r9) = (n as u64, a[0], a[1], a[2], a[3], a[4], a[5]);
    crate::dispatch(p, th, ctx);
    ctx.regs.rax as i64
}

/// A held process with `SCRATCH` bytes of memory at `mem`; killed when dropped.
pub(crate) struct Held {
    pub(crate) p: Arc<Process>,
    pub(crate) th: Arc<proc::Thread>,
    pub(crate) ctx: UserContext,
    pub(crate) mem: u64,
    _pin: proc::MmPin,
}

impl Held {
    pub(crate) fn new(name: &str) -> Result<Held, String> {
        let image = crate::ktests::elf(&EXIT0);
        let argv = [name];
        let mut o = proc::SpawnOptions::new(&argv, &[], policy::ProgramId(1));
        o.held = true;
        let p = proc::spawn_image_with(name, &image, &o).map_err(|e| format!("spawn {name}: {e}"))?;
        let mem = p.mm.sys_mmap(0, SCRATCH, 3, 0x22, 0).map_err(|e| format!("mmap: {e:?}"))?;
        let th = p.threads().into_iter().next().ok_or("the held process has no main thread")?;
        let _pin = proc::pin_mm(&p);
        Ok(Held { p, th, ctx: UserContext::new(0x40_0078, hal::USER_TOP - 4096), mem, _pin })
    }
    pub(crate) fn call(&mut self, n: usize, args: &[u64]) -> i64 {
        play(&self.p, &self.th, &mut self.ctx, n, args)
    }
    /// The user address `at` bytes into the scratch memory.
    pub(crate) fn a(&self, at: u64) -> u64 {
        self.mem + at
    }
    pub(crate) fn put(&self, at: u64, b: &[u8]) {
        let _ = self.p.mm.copy_to_user(self.mem + at, b);
    }
    pub(crate) fn get(&self, at: u64, len: usize) -> Vec<u8> {
        let mut v = vec![0u8; len];
        let _ = self.p.mm.copy_from_user(&mut v, self.mem + at);
        v
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.p.kill(9);
        let _ = self.p.wait(Some(10 * SEC));
    }
}

/// A real (not held) program from machine code; `parent` (None: init) collects it with wait4.
pub(crate) fn spawn_program(name: &str, code: &[u8], parent: Option<&Arc<Process>>) -> Result<Arc<Process>, String> {
    let image = crate::ktests::elf(code);
    let argv = [name];
    let mut o = proc::SpawnOptions::new(&argv, &[], policy::ProgramId(1));
    o.parent = parent;
    proc::spawn_image_with(name, &image, &o).map_err(|e| format!("spawn {name}: {e}"))
}

/// Kills a program that is still running at the end of a test and waits for its end.
pub(crate) struct Reap(pub(crate) Arc<Process>);
impl Drop for Reap {
    fn drop(&mut self) {
        if !self.0.has_exited() {
            self.0.kill(9);
        }
        if self.0.wait(Some(5 * SEC)).is_none() {
            klog::event!(Warn, "syscall", "ktest.reap_timeout", pid = self.0.pid; "a test program did not end within 5 s of its kill");
        }
    }
}
