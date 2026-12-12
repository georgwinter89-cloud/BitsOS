//! The reserve (W67 MR, V2-PLAN §6): a program listener with `ProgBufs::Reserve` (bitsmcp's, set by
//! `TCP_BITSOS_RESERVE`) takes the kept pool's sockets, which come back after each connection.

use super::*;
use crate::conn::Conn;
use crate::loopback::Side;
use crate::stack::sockets::{ProgBufs, ProgListener};

/// The program that listens with the reserve in these tests (bitsmcp on V2).
pub(super) const MCP: policy::Subject = policy::Subject { program: policy::ProgramId(961), pid: 9, uid: 961, tree: 0 };

/// The next connection of a program listener (taken without waiting, as the socket layer does).
pub(super) fn take(l: &ProgListener) -> Box<dyn Conn> {
    let mut got = None;
    eventually("accepted", || {
        got = l.try_accept();
        got.is_some()
    });
    got.unwrap()
}

pub(super) fn conn_read(c: &dyn Conn, want: usize) -> Vec<u8> {
    let mut out = vec![0u8; want];
    let mut have = 0;
    eventually("data", || {
        if let Some(n) = c.try_recv(&mut out[have..], false).unwrap() {
            have += n;
        }
        have == want
    });
    out
}

pub(super) fn conn_write(c: &dyn Conn, b: &[u8]) {
    let mut done = 0;
    eventually("sent", || {
        done += c.try_send(&b[done..]).unwrap();
        done == b.len()
    });
}

/// The reserve (V2-PLAN §6, W67 MR): every socket buffer refused on B, on every thread (a program took the
/// memory), and still the reserved program listener (bitsmcp's) accepts 3 connections side by side and serves
/// them, again and again: its kept sockets come back to the pool after each connection. A plain program listener
/// made meanwhile gets nothing. The pool holds at most what the reserved listener wants per card. Without the
/// reserve the first round's refill finds no memory and the test fails.
#[test]
fn reserve_accepts_three_without_memory() {
    let n = net();
    let mcp = n.b.listen_prog(at(Ipv4::ANY, 7300), Side::V4, 3, MCP, ProgBufs::Reserve).unwrap();
    let shared = n.b.listeners.lock().iter().find(|x| x.port == 7300).cloned().unwrap();
    assert!(shared.reserve() && shared.private_only);
    let card = n.b.ifaces.lock()[0].clone();
    let want = iface::listen_per_card(&shared);
    assert!(want >= iface::RESERVE_MIN);
    assert_eq!(card.listen_count(&shared), want, "pre-created before listen_prog returned");
    // (The poll thread may be making one of them when `listen_prog` returns.)
    eventually("spares made too", || {
        let k = n.b.kept_info();
        (k.made, k.idle, k.spare) == (want + iface::RESERVE_MIN, iface::RESERVE_MIN, iface::RESERVE_MIN)
    });
    n.b.inject_no_memory(u32::MAX, None);
    assert_eq!(n.b.listen_prog(at(Ipv4::ANY, 7301), Side::V4, 2, MCP, ProgBufs::Own(4096, 4096)).err(), Some(NetError::NoMemory), "no memory for a listener without the reserve");
    for round in 0..4 {
        let returned = n.b.kept_info().returned;
        let cs: Vec<Box<dyn TcpStream>> = (0..3).map(|_| n.a.tcp_connect(at(B, 7300), T).expect("reserve takes it")).collect();
        let ss: Vec<Box<dyn Conn>> = (0..3).map(|_| take(&mcp)).collect();
        // Refilled after accept without any heap: the spares listen while the 3 connections are still open.
        eventually("listening sockets refilled from the spares", || card.listen_count(&shared) == want);
        for (c, s) in cs.iter().zip(&ss) {
            c.write_all(b"log", T).unwrap();
            assert_eq!(conn_read(&**s, 3), b"log");
            conn_write(&**s, b"answer");
            assert_eq!(read_all(&**c, 6), b"answer", "round {round}");
        }
        drop(ss);
        drop(cs);
        eventually("kept sockets back as spares", || {
            n.b.kept_info().returned >= returned + 3 && card.listen_count(&shared) == want && card.orphan_count() == 0
        });
        assert_eq!(n.b.kept_info().idle, iface::RESERVE_MIN, "round {round}: spares whole again");
    }
    let k = n.b.kept_info();
    assert_eq!(k.made, want + iface::RESERVE_MIN, "the pool did not grow past what it serves: {k:?}");
    assert!(k.idle <= k.cap && k.cap == want + iface::RESERVE_MIN, "{k:?}");
    // The test helper that takes listening sockets away gives kept ones back (no drift in `made`).
    // (Memory is still refused: the refill can only take them from the pool again.)
    card.shrink_listen(n.b, 0);
    eventually("refilled from the pool", || card.listen_count(&shared) == want);
    let k2 = n.b.kept_info();
    assert_eq!((k2.made, k2.idle), (k.made, k.idle), "{k2:?}");
    n.b.inject_no_memory(0, None);
    drop(mcp);
    eventually("listener gone: its kept sockets freed", || { let k = n.b.kept_info(); (k.idle, k.made, k.cap) == (0, 0, 0) });
}

/// The poll round tops the spares up once memory is back while the connections that used them stay open; without
/// the round's `top_up_kept` the pool stays empty after a burst and the next accepts under memory pressure find
/// no spare.
#[test]
fn spares_topped_up_by_the_round() {
    let n = net();
    let mcp = n.b.listen_prog(at(Ipv4::ANY, 7320), Side::V4, 3, MCP, ProgBufs::Reserve).unwrap();
    let shared = n.b.listeners.lock().iter().find(|x| x.port == 7320).cloned().unwrap();
    let card = n.b.ifaces.lock()[0].clone();
    let want = iface::listen_per_card(&shared);
    eventually("spares", || n.b.kept_info().idle == iface::RESERVE_MIN);
    n.b.inject_no_memory(u32::MAX, None);
    let cs: Vec<Box<dyn TcpStream>> = (0..3).map(|_| n.a.tcp_connect(at(B, 7320), T).unwrap()).collect();
    let ss: Vec<Box<dyn Conn>> = (0..3).map(|_| take(&mcp)).collect();
    eventually("refilled from spares", || card.listen_count(&shared) == want && n.b.kept_info().idle == 0);
    n.b.inject_no_memory(0, None);
    eventually("spares topped up by the round", || n.b.kept_info().idle == iface::RESERVE_MIN);
    drop((ss, cs, mcp));
}

/// `count` connections to B's reserved listener on `port`, each accepted before the next comes (the backlog stays
/// free).
fn open(n: &Net, l: &ProgListener, port: u16, count: usize) -> (Vec<Box<dyn TcpStream>>, Vec<Box<dyn Conn>>) {
    (0..count).map(|_| (n.a.tcp_connect(at(B, port), T).unwrap(), take(l))).unzip()
}

/// The keep-alive setting of every TCP socket on B's card with local port `port` (listening and connected).
fn keep_alives(n: &Net, port: u16) -> Vec<Option<smoltcp::time::Duration>> {
    let card = n.b.ifaces.lock()[0].clone();
    let mut g = card.inner.lock();
    g.sockets
        .iter_mut()
        .filter_map(|(_, x)| match x {
            smoltcp::socket::Socket::Tcp(t) if t.listen_endpoint().port == port || t.local_endpoint().is_some_and(|l| l.port == port) => Some(t.keep_alive()),
            _ => None,
        })
        .collect()
}

/// A kept socket starts every connection from its listener's state: one connection turns SO_KEEPALIVE on, its
/// socket goes back to the pool and listens again, and no socket of the listener keeps the probes on. Without
/// `tune_listen` turning keep-alive off the reused socket's next connection sent probes that its program never
/// asked for (smoltcp's `listen` and `abort` keep the setting).
#[test]
fn a_kept_socket_forgets_keepalive() {
    let n = net();
    let mcp = n.b.listen_prog(at(Ipv4::ANY, 7330), Side::V4, 3, MCP, ProgBufs::Reserve).unwrap();
    let card = n.b.ifaces.lock()[0].clone();
    eventually("spares made", || n.b.kept_info().idle == iface::RESERVE_MIN);
    let c = n.a.tcp_connect(at(B, 7330), T).unwrap();
    let s = take(&mcp);
    s.set_keepalive(true);
    assert_eq!(keep_alives(&n, 7330).iter().filter(|k| k.is_some()).count(), 1, "the connection turned it on");
    let returned = n.b.kept_info().returned;
    drop(s);
    drop(c);
    eventually("its socket back in the pool", || n.b.kept_info().returned > returned && card.orphan_count() == 0);
    // The pool hands out the last socket it got first: the next refill takes it.
    let (cs, ss) = open(&n, &mcp, 7330, 2);
    eventually("refilled", || n.b.kept.list.lock().len() < iface::RESERVE_MIN + 1);
    n.poll().settle();
    let ka = keep_alives(&n, 7330);
    assert!(ka.len() >= 4 && ka.iter().all(|k| k.is_none()), "{ka:?}");
    drop((ss, cs, mcp));
}

/// NW-7 for the reserve: a reserved listener short of sockets while the pool is empty asks the heap only after
/// the background pause, like every other allocation of the poll round. Without it every round (20 µs apart
/// under load) asked for 320 KiB and was refused, through a whole jam: here one refusal per round.
#[test]
fn an_empty_pool_asks_the_heap_after_the_pause() {
    let n = net();
    let mcp = n.b.listen_prog(at(Ipv4::ANY, 7340), Side::V4, 3, MCP, ProgBufs::Reserve).unwrap();
    let shared = n.b.listeners.lock().iter().find(|x| x.port == 7340).cloned().unwrap();
    let card = n.b.ifaces.lock()[0].clone();
    let want = iface::listen_per_card(&shared);
    eventually("spares made", || n.b.kept_info().idle == iface::RESERVE_MIN);
    n.b.inject_no_memory(u32::MAX, None);
    // The spares refill the first three; the next two leave the listener short with the pool empty.
    let extra = 2;
    let (cs, ss) = open(&n, &mcp, 7340, iface::RESERVE_MIN + extra);
    eventually("short", || card.listen_count(&shared) == want - extra && n.b.kept_info().idle == 0);
    let refused = || u32::MAX - n.b.inject_nomem.load(Ordering::Acquire);
    let (r0, d0) = (refused(), BG_ALLOC_DEFERRED.get());
    let p0 = n.poll().passes.load(Ordering::SeqCst);
    let rounds = 1000;
    eventually("rounds", || n.poll().passes.load(Ordering::SeqCst) >= p0 + rounds);
    let asked = refused() - r0;
    assert!(asked * 10 < rounds as u32, "{asked} refusals in {rounds} rounds: the pause was not kept");
    assert!(BG_ALLOC_DEFERRED.get() > d0, "the pause skipped the heap");
    assert_eq!(card.listen_count(&shared), want - extra);
    n.b.inject_no_memory(0, None);
    eventually("refilled once memory is back", || card.listen_count(&shared) == want);
    drop((ss, cs, mcp));
}

/// A kept socket the round took from the pool but could not place goes back to the pool (`Stock`'s drop): the
/// table is full of program sockets and cannot grow, the pool holds spares, and the listener is one short. Every
/// round takes a spare and finds no slot; without the drop each such round freed a spare while `made` still
/// counted it, and the pool ran dry.
#[test]
fn a_kept_socket_without_a_slot_goes_back_to_the_pool() {
    let mut n = net();
    let mcp = n.b.listen_prog(at(Ipv4::ANY, 7350), Side::V4, 3, MCP, ProgBufs::Reserve).unwrap();
    let shared = n.b.listeners.lock().iter().find(|x| x.port == 7350).cloned().unwrap();
    let card = n.b.ifaces.lock()[0].clone();
    let want = iface::listen_per_card(&shared);
    eventually("spares made", || n.b.kept_info().idle == iface::RESERVE_MIN);
    // More connections than the pool wants per card: nothing is held back for it any more.
    let (mut cs, mut ss) = open(&n, &mcp, 7350, 6);
    eventually("listening again", || card.listen_count(&shared) == want);
    // One ends: its socket goes back to the pool and leaves a free slot, which a program socket takes.
    let returned = n.b.kept_info().returned;
    drop((ss.pop(), cs.pop()));
    eventually("back in the pool", || n.b.kept_info().returned > returned && card.orphan_count() == 0);
    let mut udp: Vec<Box<dyn crate::UdpSocket>> = Vec::new();
    while card.inner.lock().sockets.free() > 0 {
        udp.push(n.b.udp_bind(at(Ipv4::ANY, 7600 + udp.len() as u16)).unwrap());
    }
    eventually("spares whole", || n.b.kept_info().idle >= iface::RESERVE_MIN);
    n.b.inject_no_memory(u32::MAX, None);
    let before = n.b.kept_info();
    let c = n.a.tcp_connect(at(B, 7350), T).unwrap();
    let s = take(&mcp);
    // Rounds take a spare for the missing listening socket and find no slot for it.
    eventually("the rounds tried the pool", || n.b.kept_info().reused >= before.reused + 3);
    drop(n.poll.take());
    let k = n.b.kept_info();
    assert_eq!(card.listen_count(&shared), want - 1, "no slot: the listener stays short");
    assert_eq!((k.idle, k.made), (before.idle, before.made), "every spare the rounds took came back: {before:?} -> {k:?}");
    n.b.inject_no_memory(0, None);
    drop((s, c, ss, cs, udp, mcp));
}
