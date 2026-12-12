//! PF: every program AF_INET socket sleeps on its own queue (Linux `sk->sk_wq`). A thread blocked in recv on one
//! connection is not woken by traffic on another: its voluntary switches stay where they are while 2000 messages
//! go over the other connection (with the one queue for all sockets before PF, each of them woke it). Then data
//! for it wakes it. Loopback only, the lane's ports; every socket goes with the test (rerunnable).

use super::{SEC, e, inet};
use crate::sock::{Caller, SliceSource, abi::*, addr::encode_in, inet::InetSock, sys};
use crate::{Ipv4, SockAddr};
use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};
use ktest::{TestResult, kassert, ktest};

const PORT: u16 = 22020;
const MESSAGES: u32 = 2000;

/// A connected pair over 127.0.0.1 through `l` (listening).
pub(super) fn pair(l: &InetSock, at: &[u8], c: &Caller) -> Result<(Arc<InetSock>, Arc<InetSock>), String> {
    let cli = inet(sys::create(AF_INET as u64, SOCK_STREAM, 0, c).map_err(e)?)?;
    cli.connect(at, c, false).map_err(e)?;
    let (srv, _) = l.accept(false, c).map_err(e)?;
    Ok((cli, srv))
}

pub(super) fn send(s: &InetSock, b: &[u8]) -> Result<(), String> {
    let n = s.send(&mut SliceSource { data: b, at: 0 }, b.len(), 0, false, None).map_err(e)?;
    kassert!(n == b.len(), "sent {n} of {}", b.len());
    Ok(())
}

// proves: each socket wakes only its own waiters, not the waiters of other sockets
ktest!("nw.sock.own_queue_wakes", Safe, own_queue_wakes);
fn own_queue_wakes() -> TestResult {
    let c = Caller::KERNEL;
    let at = encode_in(SockAddr { ip: Ipv4::LOCALHOST, port: PORT });
    let l = inet(sys::create(AF_INET as u64, SOCK_STREAM, 0, &c).map_err(e)?)?;
    l.bind(&at, &c).map_err(e)?;
    l.listen(4, &c).map_err(e)?;
    let (busy_cli, busy_srv) = pair(&l, &at, &c)?;
    let (quiet_cli, quiet_srv) = pair(&l, &at, &c)?;
    // The sleeper: a blocking recv on the quiet connection.
    let got = Arc::new(AtomicU64::new(0));
    let (q, g) = (quiet_srv.clone(), got.clone());
    let sleeper = sched::spawn("nw-own-q", sched::Class::Normal, move || {
        let mut n = 0u64;
        let r = q.recv(8, 0, false, &mut |b| {
            n = b.len() as u64;
            Ok(())
        });
        g.store(if r.is_ok() { n } else { u64::MAX }, Ordering::Release);
    })
    .map_err(e)?;
    let id = sleeper.id();
    let switches = || sched::thread_stat(id).map(|s| s.nvcsw).ok_or_else(|| String::from("the sleeper has no thread"));
    // It is asleep in its recv once it blocked the first time.
    let end = time::now_ns() + 5 * SEC;
    while switches()? == 0 {
        kassert!(time::now_ns() < end, "the sleeper never blocked");
        sched::sleep_ns(1_000_000);
    }
    sched::sleep_ns(50_000_000);
    let before = switches()?;
    let mut sink = [0u8; 64];
    for i in 0..MESSAGES {
        send(&busy_cli, b"traffic")?;
        let r = busy_srv.recv(sink.len(), 0, false, &mut |b| {
            sink[..b.len()].copy_from_slice(b);
            Ok(())
        });
        kassert!(r.is_ok(), "message {i}: {:?}", r.err());
    }
    let woken = switches()? - before;
    klog::event!(Info, "nw", "sock.own_queue", messages = MESSAGES, other_sleeper_wakes = woken);
    kassert!(got.load(Ordering::Acquire) == 0, "the sleeper returned before its data");
    kassert!(woken == 0, "traffic on another connection woke the sleeper {woken} times");
    send(&quiet_cli, b"mine")?;
    kassert!(sleeper.join_timeout(5 * SEC), "data for the sleeper did not wake it");
    kassert!(got.load(Ordering::Acquire) == 4, "the sleeper got {:?} bytes", got.load(Ordering::Acquire));
    Ok(())
}
