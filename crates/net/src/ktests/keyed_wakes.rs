//! PF fixer: a program socket's queue is woken with the key of what changed (Linux `sock_def_readable` with
//! EPOLLIN|EPOLLPRI|EPOLLRDNORM|EPOLLRDBAND, `sk_stream_write_space` with EPOLLOUT|EPOLLWRNORM|EPOLLWRBAND), so
//! `ep_poll_callback`'s key filter works: room for writing does not queue an EPOLLET reader again, and a new
//! connection wakes one of two EPOLLEXCLUSIVE epolls on a listener, not both. Woken with no key (before), both
//! failed. Loopback only, the lane's ports; every socket goes with the test (rerunnable).

use super::own_queue::{pair, send};
use super::{SEC, e, inet};
use crate::sock::{Caller, Kind, SockFile, abi::*, addr::encode_in, sys};
use crate::{Ipv4, SockAddr};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};
use ktest::{TestResult, kassert, ktest};
use vfs::epoll::{EPOLL_CTL_ADD, EPOLLET, EPOLLEXCLUSIVE, Epoll, new_epoll};
use vfs::{Events, OpenFile};

const ET_PORT: u16 = 22021;
const EXCL_PORT: u16 = 22022;

// proves: socket wakes carry their key: no EPOLLIN for an EPOLLET reader on room, one EPOLLEXCLUSIVE waker
ktest!("nw.sock.keyed_wakes", Safe, keyed_wakes);
fn keyed_wakes() -> TestResult {
    room_does_not_requeue_an_et_reader()?;
    one_exclusive_epoll_per_connection()
}

/// The events an epoll has ready now (no sleep).
fn harvest(ep: &Arc<OpenFile>) -> Result<Vec<(u32, u64)>, String> {
    let mut v: Vec<(u32, u64)> = Vec::new();
    let x = ep.file.as_epoll().ok_or_else(|| String::from("not an epoll"))?;
    x.wait(&mut v, 8, Some(vfs::poll::now()), &|| false).map_err(e)?;
    Ok(v)
}

fn watch(f: &Arc<OpenFile>, events: u32) -> Result<Arc<OpenFile>, String> {
    let ep = new_epoll();
    Epoll::ctl(&ep, EPOLL_CTL_ADD, f, 3, (events, 3), false).map_err(e)?;
    Ok(ep)
}

/// An EPOLLET|EPOLLIN item on a socket with unread data stays quiet when room for writing comes free on the same
/// socket (an EPOLLET|EPOLLOUT item on another epoll shows that the room wake happened), and reports new data.
fn room_does_not_requeue_an_et_reader() -> TestResult {
    let c = Caller::KERNEL;
    let at = encode_in(SockAddr { ip: Ipv4::LOCALHOST, port: ET_PORT });
    let l = inet(sys::create(AF_INET as u64, SOCK_STREAM, 0, &c).map_err(e)?)?;
    l.bind(&at, &c).map_err(e)?;
    l.listen(2, &c).map_err(e)?;
    let (cli, srv) = pair(&l, &at, &c)?;
    let f = sys::open_file(SockFile::new(Kind::Inet(srv.clone())).map_err(e)?, 0);
    let reader = watch(&f, Events::IN | EPOLLET)?;
    let writer = watch(&f, Events::OUT | EPOLLET)?;
    kassert!(harvest(&writer)?.len() == 1, "a new socket has room: one EPOLLOUT edge");
    send(&cli, b"data")?;
    let got = harvest(&reader)?;
    kassert!(got.len() == 1 && got[0].0 & Events::IN != 0, "data: one EPOLLIN edge, got {got:x?}");
    // Fill the way back until the writer would block, then let the peer read it all.
    let chunk = [7u8; 16384];
    let mut filled = 0usize;
    loop {
        match srv.send(&mut crate::sock::SliceSource { data: &chunk, at: 0 }, chunk.len(), 0, true, None) {
            Ok(n) => filled += n,
            Err(x) if x == uapi::errno::EAGAIN => break,
            Err(x) => return Err(e(x)),
        }
    }
    kassert!(filled > 0, "nothing could be sent");
    kassert!(harvest(&reader)?.is_empty() && harvest(&writer)?.is_empty(), "filling made an edge");
    let mut read = 0usize;
    while read < filled {
        let r = cli.recv(chunk.len(), 0, true, &mut |b| {
            read += b.len();
            Ok(())
        });
        if let Err(x) = r {
            kassert!(x == uapi::errno::EAGAIN, "recv: {x}");
            break;
        }
    }
    kassert!(read == filled, "read {read} of {filled}");
    let out = harvest(&writer)?;
    kassert!(out.len() == 1 && out[0].0 & Events::OUT != 0, "the room came back without an EPOLLOUT edge: {out:x?}");
    let again = harvest(&reader)?;
    kassert!(again.is_empty(), "room for writing queued the EPOLLET reader again: {again:x?}");
    send(&cli, b"more")?;
    let got = harvest(&reader)?;
    kassert!(got.len() == 1 && got[0].0 & Events::IN != 0, "new data: one EPOLLIN edge, got {got:x?}");
    Ok(())
}

/// Two threads sleep in two epolls that watch one listener with EPOLLEXCLUSIVE: a connection wakes one of them,
/// the next connection the other.
fn one_exclusive_epoll_per_connection() -> TestResult {
    let c = Caller::KERNEL;
    let at = encode_in(SockAddr { ip: Ipv4::LOCALHOST, port: EXCL_PORT });
    let l = inet(sys::create(AF_INET as u64, SOCK_STREAM, 0, &c).map_err(e)?)?;
    l.bind(&at, &c).map_err(e)?;
    l.listen(4, &c).map_err(e)?;
    let lf = sys::open_file(SockFile::new(Kind::Inet(l.clone())).map_err(e)?, 0);
    let woke = Arc::new(AtomicU32::new(0));
    let mut sleepers = Vec::new();
    for _ in 0..2 {
        let ep = watch(&lf, Events::IN | EPOLLEXCLUSIVE)?;
        let w = woke.clone();
        let h = sched::spawn("nw-excl", sched::Class::Normal, move || {
            let mut v: Vec<(u32, u64)> = Vec::new();
            let r = ep.file.as_epoll().map(|x| x.wait(&mut v, 4, Some(vfs::poll::now() + 4 * SEC), &|| false));
            if matches!(r, Some(Ok(n)) if n > 0) {
                w.fetch_add(1, Ordering::AcqRel);
            }
        })
        .map_err(e)?;
        sleepers.push(h);
    }
    // Both are asleep in their epoll once each blocked the first time.
    let end = time::now_ns() + 5 * SEC;
    for h in &sleepers {
        while sched::thread_stat(h.id()).map_or(0, |s| s.nvcsw) == 0 {
            kassert!(time::now_ns() < end, "an epoll sleeper never blocked");
            sched::sleep_ns(1_000_000);
        }
    }
    sched::sleep_ns(50_000_000);
    let first = inet(sys::create(AF_INET as u64, SOCK_STREAM, 0, &c).map_err(e)?)?;
    first.connect(&at, &c, false).map_err(e)?;
    sched::sleep_ns(300_000_000);
    let n = woke.load(Ordering::Acquire);
    kassert!(n == 1, "one connection woke {n} EPOLLEXCLUSIVE epolls");
    let second = inet(sys::create(AF_INET as u64, SOCK_STREAM, 0, &c).map_err(e)?)?;
    second.connect(&at, &c, false).map_err(e)?;
    for h in sleepers {
        kassert!(h.join_timeout(5 * SEC), "the second connection did not wake the other epoll");
    }
    kassert!(woke.load(Ordering::Acquire) == 2, "an epoll ended without the connection");
    Ok(())
}
