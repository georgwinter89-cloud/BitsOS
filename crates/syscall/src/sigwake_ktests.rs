//! PF ktests (Safe, rerunnable): a program asleep in a blocking call is woken at once by a signal it handles and by
//! a kill, as Linux's `signal_wake_up` wakes a TASK_INTERRUPTIBLE sleeper, and while nothing happens it is not
//! woken at all (no 50 ms look: its voluntary switches stay where they are). One test per kind of wait: pipe,
//! eventfd, inotify, timerfd, AF_UNIX and AF_INET receive, poll, epoll, the pty master, the console's tty, an
//! ntsync WAIT_ANY and a pty slave's write that waits for room.
//!
//! Each program is a few instructions (`Asm`): it installs a SIGUSR1 handler that calls exit(7), makes its object
//! and blocks on it for good. A wait that missed the signal's kick would never end (the test's limit fails it).

use crate::ktest_kit::{Reap, spawn_program};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use ktest::{TestResult, kassert, ktest};
use proc::signal::{SigInfo, To};
use proc::{ExitStatus, Process};
use uapi::nr;

const MS: u64 = 1_000_000;
const SEC: u64 = 1_000 * MS;
/// Where `ktests::elf` loads the code (its base plus the headers).
const CODE_AT: u64 = 0x40_0000 + 64 + 56;
const SIGUSR1: u32 = 10;

/// The registers the programs use (their numbers in the instruction encoding).
#[derive(Clone, Copy)]
enum R {
    Ax = 0,
    Dx = 2,
    Si = 6,
    Di = 7,
    R10 = 10,
}

/// x86-64 machine code for the test programs, one instruction per call.
struct Asm(Vec<u8>);

impl Asm {
    fn b(&mut self, bytes: &[u8]) -> &mut Self {
        self.0.extend_from_slice(bytes);
        self
    }
    /// mov r32, imm32 (zero-extends).
    fn mov(&mut self, r: R, imm: u32) -> &mut Self {
        let n = r as u8;
        if n >= 8 {
            self.b(&[0x41, 0xb8 + n - 8]);
        } else {
            self.b(&[0xb8 + n]);
        }
        self.b(&imm.to_le_bytes())
    }
    fn sys(&mut self, nr: usize) -> &mut Self {
        self.mov(R::Ax, nr as u32).b(&[0x0f, 0x05])
    }
    /// The last call's result (an fd) as the first argument.
    fn rdi_from_rax(&mut self) -> &mut Self {
        self.b(&[0x48, 0x89, 0xc7])
    }
    /// mov edi, [rsp + off] (an fd an earlier call wrote to the stack).
    fn edi_at(&mut self, off: u8) -> &mut Self {
        self.b(&[0x8b, 0x7c, 0x24, off])
    }
    /// lea r, [rsp + off] for rax, rdx, rsi or rdi.
    fn lea(&mut self, r: R, off: u32) -> &mut Self {
        let modrm = match r {
            R::Ax => 0x84,
            R::Dx => 0x94,
            R::Di => 0xbc,
            R::Si => 0xb4,
            R::R10 => unreachable!("lea only for rax, rdx, rsi and rdi"),
        };
        self.b(&[0x48, 0x8d, modrm, 0x24]).b(&off.to_le_bytes())
    }
    /// mov qword [rsp + off], v (through rax).
    fn store(&mut self, off: u32, v: u64) -> &mut Self {
        self.b(&[0x48, 0xb8]).b(&v.to_le_bytes()).store_rax(off)
    }
    /// mov qword [rsp + off], rax.
    fn store_rax(&mut self, off: u32) -> &mut Self {
        self.b(&[0x48, 0x89, 0x84, 0x24]).b(&off.to_le_bytes())
    }
    /// mov r12, rdi (an fd kept across calls).
    fn r12_from_rdi(&mut self) -> &mut Self {
        self.b(&[0x49, 0x89, 0xfc])
    }
    /// mov rdi, r12.
    fn rdi_from_r12(&mut self) -> &mut Self {
        self.b(&[0x4c, 0x89, 0xe7])
    }
    /// read(rdi, rsp + 512, 256): the wait under test.
    fn read(&mut self) -> &mut Self {
        self.lea(R::Si, 512).mov(R::Dx, 256).sys(nr::READ)
    }
    fn forever(&mut self) -> &mut Self {
        self.b(&[0xeb, 0xfe])
    }
}

/// A program: SIGUSR1's handler exits with 7; `body` makes the object and blocks on it (its stack below `rsp`
/// leaves 1 KiB of scratch: 0.. for the call's structures, 512.. for what it reads).
fn program(body: impl FnOnce(&mut Asm)) -> Vec<u8> {
    let mut a = Asm(Vec::new());
    // jmp over the handler (14 bytes); the handler: exit(7).
    a.b(&[0xeb, 14]).mov(R::Di, 7).sys(nr::EXIT).forever();
    let handler = CODE_AT + 2;
    // rt_sigaction(SIGUSR1, {handler, SA_RESTORER, restorer, mask 0}, NULL, 8): pushed last field first.
    a.b(&[0x6a, 0x00]).b(&[0x68]).b(&(CODE_AT as u32).to_le_bytes());
    a.b(&[0x68]).b(&(uapi::ab::sigabi::SA_RESTORER as u32).to_le_bytes()).b(&[0x68]).b(&(handler as u32).to_le_bytes());
    a.mov(R::Di, SIGUSR1).b(&[0x48, 0x89, 0xe6]).mov(R::Dx, 0).mov(R::R10, 8).sys(nr::RT_SIGACTION);
    // sub rsp, 1024
    a.b(&[0x48, 0x81, 0xec]).b(&1024u32.to_le_bytes());
    body(&mut a);
    // A call that did not block (it failed, or found something) ends the program with 1: the test sees it.
    a.mov(R::Di, 1).sys(nr::EXIT).forever();
    a.0
}

/// A NUL-terminated path at [rsp + 128] (up to 15 bytes), then open(path, flags).
fn open_path(a: &mut Asm, path: &str, flags: u32) {
    let (mut lo, mut hi) = ([0u8; 8], [0u8; 8]);
    for (i, c) in path.bytes().enumerate() {
        if i < 8 {
            lo[i] = c;
        } else {
            hi[i - 8] = c;
        }
    }
    a.store(128, u64::from_le_bytes(lo)).store(136, u64::from_le_bytes(hi));
    a.lea(R::Di, 128).mov(R::Si, flags).mov(R::Dx, 0).sys(nr::OPEN).rdi_from_rax();
}

/// sockaddr_in for 127.0.0.1:`port` at [rsp + 64].
fn sockaddr(a: &mut Asm, port: u16) {
    let mut b = [0u8; 8];
    b[0] = 2;
    b[2..4].copy_from_slice(&port.to_be_bytes());
    b[4..8].copy_from_slice(&[127, 0, 0, 1]);
    a.store(64, u64::from_le_bytes(b)).store(72, 0);
}

fn nvcsw(p: &Process) -> Result<u64, String> {
    let t = p.threads().into_iter().next().ok_or("no thread")?;
    sched::thread_stat(t.kthread()).map(|s| s.nvcsw).ok_or_else(|| "no scheduler thread".into())
}

/// Starts `code` and lets it reach its wait (a few system calls: 300 ms are plenty); still running then.
fn asleep(name: &str, code: &[u8]) -> Result<Reap, String> {
    let p = Reap(spawn_program(name, code, None)?);
    sched::sleep_ns(300 * MS);
    kassert!(!p.0.has_exited(), "{name} ended before its wait: {:?}", p.0.status());
    Ok(p)
}

/// The checks for one kind of wait (`name` names the programs and the log lines).
fn wakes(kind: &str, body: impl Fn(&mut Asm, u16), port: u16) -> TestResult {
    let handled = program(|a| body(a, port));
    let p = asleep(&format!("sigwake-{kind}"), &handled)?;
    // Asleep without an event: no wake-ups (a sliced wait switched 10 times in these 500 ms).
    let before = nvcsw(&p.0)?;
    sched::sleep_ns(500 * MS);
    let idle = nvcsw(&p.0)? - before;
    // A handled signal: the wait ends with EINTR and the handler runs.
    let t0 = time::now_ns();
    kassert!(p.0.send_info(SigInfo::kernel(SIGUSR1), To::Group, false).is_ok(), "{kind}: SIGUSR1 not sent");
    let st = p.0.wait(Some(SEC)).and_then(|_| p.0.status());
    let handled_ms = (time::now_ns() - t0) / MS;
    // A kill.
    let k = asleep(&format!("sigwake-{kind}-kill"), &program(|a| body(a, port + 1)))?;
    let t1 = time::now_ns();
    k.0.kill(9);
    let killed = k.0.wait(Some(SEC)).and_then(|_| k.0.status());
    let kill_ms = (time::now_ns() - t1) / MS;
    klog::event!(Info, "sc", "sigwake", kind = kind, idle_switches = idle, signal_ms = handled_ms, kill_ms = kill_ms);
    kassert!(idle == 0, "{kind}: the idle sleeper switched {idle} times in 500 ms");
    kassert!(st == Some(ExitStatus::Exited(7)), "{kind}: after SIGUSR1 {st:?} (the handler exits with 7)");
    kassert!(killed == Some(ExitStatus::Signaled(9)), "{kind}: after SIGKILL {killed:?}");
    Ok(())
}

// proves: a uid-1000 program blocked in a pipe read wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.pipe", Safe, pipe);
fn pipe() -> TestResult {
    // pipe2(fds at [rsp], 0); read(fds[0]).
    wakes("pipe", |a, _| {
        a.lea(R::Di, 0).mov(R::Si, 0).sys(nr::PIPE2).edi_at(0).read();
    }, 0)
}

// proves: a uid-1000 program blocked in an eventfd read wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.eventfd", Safe, eventfd);
fn eventfd() -> TestResult {
    wakes("eventfd", |a, _| {
        a.mov(R::Di, 0).mov(R::Si, 0).sys(nr::EVENTFD2).rdi_from_rax().read();
    }, 0)
}

// proves: a uid-1000 program blocked in an inotify read wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.inotify", Safe, inotify);
fn inotify() -> TestResult {
    wakes("inotify", |a, _| {
        a.mov(R::Di, 0).sys(nr::INOTIFY_INIT1).rdi_from_rax().read();
    }, 0)
}

// proves: a uid-1000 program blocked in a timerfd read wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.timerfd", Safe, timerfd);
fn timerfd() -> TestResult {
    // timerfd_create(CLOCK_MONOTONIC, 0), never armed.
    wakes("timerfd", |a, _| {
        a.mov(R::Di, 1).mov(R::Si, 0).sys(nr::TIMERFD_CREATE).rdi_from_rax().read();
    }, 0)
}

// proves: a uid-1000 program blocked in a unix socket read wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.unix", Safe, unix);
fn unix() -> TestResult {
    // socketpair(AF_UNIX, SOCK_STREAM, 0, fds at [rsp]); read(fds[0]).
    wakes("unix", |a, _| {
        a.mov(R::Di, 1).mov(R::Si, 1).mov(R::Dx, 0).b(&[0x49, 0x89, 0xe2]).sys(nr::SOCKETPAIR).edi_at(0).read();
    }, 0)
}

// proves: a uid-1000 program blocked in an inet socket read wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.inet", Safe, inet);
fn inet() -> TestResult {
    // A listener on 127.0.0.1 (the lane's ports), a second socket connected to it, read on that one.
    wakes("inet", |a, port| {
        sockaddr(a, port);
        // r12 = socket(AF_INET, SOCK_STREAM, 0); bind(r12, sa, 16); listen(r12, 4)
        a.mov(R::Di, 2).mov(R::Si, 1).mov(R::Dx, 0).sys(nr::SOCKET).b(&[0x49, 0x89, 0xc4]);
        a.rdi_from_r12().lea(R::Si, 64).mov(R::Dx, 16).sys(nr::BIND);
        a.rdi_from_r12().mov(R::Si, 4).sys(nr::LISTEN);
        // r13 = socket(); connect(r13, sa, 16); read(r13)
        a.mov(R::Di, 2).mov(R::Si, 1).mov(R::Dx, 0).sys(nr::SOCKET).b(&[0x49, 0x89, 0xc5]);
        a.b(&[0x4c, 0x89, 0xef]).lea(R::Si, 64).mov(R::Dx, 16).sys(nr::CONNECT);
        a.b(&[0x4c, 0x89, 0xef]).read();
    }, 22010)
}

// proves: a uid-1000 program blocked in poll wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.poll", Safe, poll);
fn poll() -> TestResult {
    // pipe2; pollfd {fds[0], POLLIN} at [rsp + 64]; poll(&pfd, 1, -1).
    wakes("poll", |a, _| {
        a.lea(R::Di, 0).mov(R::Si, 0).sys(nr::PIPE2);
        a.b(&[0x8b, 0x04, 0x24, 0x89, 0x44, 0x24, 64]).b(&[0xc7, 0x44, 0x24, 68]).b(&1u32.to_le_bytes());
        a.lea(R::Di, 64).mov(R::Si, 1).mov(R::Dx, u32::MAX).sys(nr::POLL);
    }, 0)
}

// proves: a uid-1000 program blocked in epoll_wait wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.epoll", Safe, epoll);
fn epoll() -> TestResult {
    // epoll_create1(0); epoll_wait(ep, buf, 1, -1) with nothing in it.
    wakes("epoll", |a, _| {
        a.mov(R::Di, 0).sys(nr::EPOLL_CREATE1).rdi_from_rax().lea(R::Si, 512).mov(R::Dx, 1).mov(R::R10, u32::MAX).sys(nr::EPOLL_WAIT);
    }, 0)
}

// proves: a uid-1000 program blocked in a pty read wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.pty", Safe, pty);
fn pty() -> TestResult {
    // open("/dev/ptmx", O_RDWR | O_NOCTTY); the master's read with no slave output.
    wakes("pty", |a, _| {
        open_path(a, "/dev/ptmx", 0o2 | 0o400);
        a.read();
    }, 0)
}

// proves: a uid-1000 program blocked in a tty read wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.tty", Safe, tty);
fn tty() -> TestResult {
    // open("/dev/console", O_RDWR | O_NOCTTY); a line read nobody types.
    wakes("tty", |a, _| {
        open_path(a, "/dev/console", 0o2 | 0o400);
        a.read();
    }, 0)
}

// proves: a uid-1000 program blocked in an ntsync wait wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.ntsync", Safe, ntsync);
fn ntsync() -> TestResult {
    use crate::ntsync::{NTSYNC_IOC_CREATE_EVENT, NTSYNC_IOC_WAIT_ANY};
    // open("/dev/ntsync", O_RDWR) kept in r12; an unsignaled auto-reset event ({manual 0, signaled 0} at [rsp])
    // whose fd goes to [rsp + 32]; WAIT_ANY on it with no timeout: ntsync_wait_args at [rsp + 64] = {timeout
    // U64_MAX, objs = rsp + 32, count 1, index 0, flags 0, owner 1 (0 is EINVAL since Linux 7.3), alert 0, pad 0}.
    wakes("ntsync", |a, _| {
        open_path(a, "/dev/ntsync", 0o2);
        a.r12_from_rdi().store(0, 0).lea(R::Dx, 0).mov(R::Si, NTSYNC_IOC_CREATE_EVENT).sys(nr::IOCTL);
        a.b(&[0x89, 0x44, 0x24, 32]); // mov [rsp + 32], eax
        a.store(64, u64::MAX).lea(R::Ax, 32).store_rax(72).store(80, 1).store(88, 1 << 32).store(96, 0);
        a.rdi_from_r12().mov(R::Si, NTSYNC_IOC_WAIT_ANY).lea(R::Dx, 64).sys(nr::IOCTL);
    }, 0)
}

// proves: a uid-1000 program blocked writing into a full pty wakes for a handled signal and a kill without idle wake-ups
ktest!("sc.sigwake.pts_write", Safe, pts_write);
fn pts_write() -> TestResult {
    use console::termios::ioc::{TIOCGPTPEER, TIOCSPTLCK};
    // open("/dev/ptmx", O_RDWR | O_NOCTTY) kept in r12; unlockpt (TIOCSPTLCK with 0 at [rsp]); the slave by
    // TIOCGPTPEER; then 256-byte writes to the slave while they succeed: nobody reads the master, so the slave's
    // output fills and a write waits for room.
    wakes("pts-write", |a, _| {
        open_path(a, "/dev/ptmx", 0o2 | 0o400);
        a.r12_from_rdi().store(0, 0).lea(R::Dx, 0).mov(R::Si, TIOCSPTLCK as u32).sys(nr::IOCTL);
        a.rdi_from_r12().mov(R::Si, TIOCGPTPEER as u32).mov(R::Dx, 0o2 | 0o400).sys(nr::IOCTL).rdi_from_rax();
        a.lea(R::Si, 512).mov(R::Dx, 256);
        // again: mov eax, WRITE; syscall; test rax, rax; jg again (12 bytes back)
        a.mov(R::Ax, nr::WRITE as u32).b(&[0x0f, 0x05]).b(&[0x48, 0x85, 0xc0]).b(&[0x7f, 0xf4]);
    }, 0)
}
