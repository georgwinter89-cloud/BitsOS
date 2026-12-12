//! PF: a program's connection over a card wakes its own socket's queue on every change, and nothing else does.

use super::*;
use crate::loopback::Side;
use crate::stack::sockets::ProgBufs;

/// NW-10 fixer, PF: every change of a program's connection over a card wakes its socket's own queue
/// (`Conn::set_wait_queue`): the handshake ending, data, room to send again, the peer's FIN, a reset. poll and
/// epoll on AF_INET sockets sleep on that queue alone (no 10 ms looks), so each must wake it.
#[test]
fn program_connections_wake_on_every_change() {
    use crate::conn::Conn;
    let n = net();
    let prog = policy::Subject { program: policy::ProgramId(1), pid: 7, uid: 1000, tree: 0 };
    let l = n.b.listen_prog(at(Ipv4::ANY, 7122), Side::V4, 4, prog, ProgBufs::Own(64 * 1024, 64 * 1024)).unwrap();
    let accept = || {
        let mut got = None;
        eventually("accepted", || {
            got = l.try_accept();
            got.is_some()
        });
        got.unwrap()
    };
    // Each change after a look (`state` registers the wakers, as the socket layer's poll does).
    let woke = |c: &dyn Conn, q: &vfs::poll::PollQueue, what: &str, change: &mut dyn FnMut()| {
        let _ = c.state();
        let seen = q.seq();
        change();
        eventually(what, || q.seq() != seen);
    };
    let q = alloc::sync::Arc::new(vfs::poll::PollQueue::new());
    let c = super::tcp::connect_start(n.a, at(B, 7122), None, 64 * 1024, 64 * 1024, prog, None).unwrap();
    c.set_wait_queue(q.clone());
    let _ = c.state();
    let seen = q.seq();
    eventually("the handshake ends", || !c.state().connecting);
    // (The round fires its wakes after the card's lock is gone: the new state can be seen a moment earlier.)
    eventually("the handshake's end woke the socket", || q.seq() != seen);
    let s = accept();
    woke(&c, &q, "data arrives", &mut || assert_eq!(s.try_send(b"data").unwrap(), 4));
    assert!(c.state().readable);
    // The peer reads nothing: its window, then our send buffer, fill up.
    let chunk = alloc::vec![1u8; 16 * 1024];
    let mut idle = 0;
    while idle < 20 {
        if c.try_send(&chunk).unwrap() == 0 {
            idle += 1;
            thread::sleep(std::time::Duration::from_millis(2));
        } else {
            idle = 0;
        }
    }
    assert!(!c.state().writable, "the send buffer is full");
    let mut buf = alloc::vec![0u8; 64 * 1024];
    woke(&c, &q, "room to send again", &mut || {
        while s.try_recv(&mut buf, false).unwrap().is_some_and(|k| k > 0) {}
    });
    eventually("writable", || c.state().writable);
    while c.try_recv(&mut buf, false).unwrap().is_some_and(|k| k > 0) {}
    woke(&c, &q, "the peer's FIN", &mut || s.finish());
    eventually("end of stream", || c.state().eof);
    // A reset: the peer goes with unread data.
    let q2 = alloc::sync::Arc::new(vfs::poll::PollQueue::new());
    let c2 = super::tcp::connect_start(n.a, at(B, 7122), None, 64 * 1024, 64 * 1024, prog, None).unwrap();
    c2.set_wait_queue(q2.clone());
    eventually("the second handshake", || !c2.state().connecting);
    let s2 = accept();
    assert_eq!(c2.try_send(b"unread").unwrap(), 6);
    eventually("arrived", || s2.recv_queue() == 6);
    let mut s2 = Some(s2);
    let first = q.seq();
    woke(&c2, &q2, "the peer's reset", &mut || drop(s2.take()));
    eventually("reset seen", || c2.state().error.is_some());
    assert_eq!(q.seq(), first, "another connection's reset left the first socket asleep");
}

/// PF, as Linux: a link going down and up wakes no program socket (no socket hears of links; programs learn of them
/// through rtnetlink). The connection over the card stays as it was, and its socket's queue stays asleep.
#[test]
fn a_link_change_wakes_no_program_socket() {
    use crate::conn::Conn;
    let n = net();
    let prog = policy::Subject { program: policy::ProgramId(1), pid: 7, uid: 1000, tree: 0 };
    let _l = n.b.listen_prog(at(Ipv4::ANY, 7123), Side::V4, 4, prog, ProgBufs::Own(64 * 1024, 64 * 1024)).unwrap();
    let q = alloc::sync::Arc::new(vfs::poll::PollQueue::new());
    let c = super::tcp::connect_start(n.a, at(B, 7123), None, 64 * 1024, 64 * 1024, prog, None).unwrap();
    c.set_wait_queue(q.clone());
    eventually("the handshake ends", || !c.state().connecting);
    n.poll().settle();
    let seen = q.seq();
    let link = |up: bool| n.a.interfaces()[0].info.link_up == up;
    n.up.store(false, Ordering::Release);
    eventually("link down seen", || link(false));
    n.up.store(true, Ordering::Release);
    eventually("link up seen", || link(true));
    n.poll().settle();
    assert_eq!(q.seq(), seen, "the link change woke the program socket");
    assert!(c.state().error.is_none() && !c.state().connecting, "the connection is as it was");
}

static PING_NOW: AtomicU64 = AtomicU64::new(1000 * S);
/// Its own still clock (the quick-mode test in tests.rs moves `QUICK_NOW` by quiet spells).
fn clock_ping() -> u64 {
    PING_NOW.load(Ordering::Acquire)
}

/// NW-10 fixer: TCP_QUICKACK 0 (Linux pingpong mode) delays ACKs even within the quick budget; 1 leaves pingpong
/// and the rest of the budget ACKs at once again. An accepted connection goes between at once and delayed.
#[test]
fn tcp_quickack_option_switches_pingpong() {
    use crate::conn::Conn;
    const MS: u64 = 1_000_000;
    let n = net_on(clock_ping, true);
    let l = n.b.listen_prog(at(Ipv4::ANY, 7121), Side::V4, 2, policy::Subject::KERNEL, ProgBufs::Own(256 * 1024, 128 * 1024)).unwrap();
    let c = crate::stack::tcp::connect(n.a, at(B, 7121), T, 256 * 1024, 128 * 1024, policy::Subject::KERNEL).unwrap();
    let mut got = None;
    eventually("accepted", || {
        got = l.try_accept();
        got.is_some()
    });
    let s = got.unwrap();
    let send = |b: &[u8]| {
        let mut done = 0;
        while done < b.len() {
            done += s.try_send(&b[done..]).unwrap();
        }
    };
    c.set_quickack(false);
    send(b"head");
    assert_eq!(read_all(&c, 4), b"head");
    n.poll().settle();
    n.poll().settle();
    assert_eq!(unacked(n.b, 7121), 4, "pingpong: the ACK waits for the delayed-ACK timer within the quick budget");
    PING_NOW.fetch_add(11 * MS, Ordering::AcqRel);
    eventually("the delayed ACK after 10 ms", || unacked(n.b, 7121) == 0);
    c.set_quickack(true);
    send(b"x");
    assert_eq!(read_all(&c, 1), b"x");
    eventually("quick again: acknowledged without the clock moving", || unacked(n.b, 7121) == 0);
    // The accepted side ACKs at once (`tune_listen`) and delays with TCP_QUICKACK 0.
    let lp = c.local().port;
    c.write_all(b"up", T).unwrap();
    eventually("an accepted connection ACKs at once", || unacked(n.a, lp) == 0);
    let mut b = [0u8; 8];
    eventually("read up", || s.try_recv(&mut b, false).unwrap() == Some(2));
    s.set_quickack(false);
    c.write_all(b"up", T).unwrap();
    eventually("arrived", || s.recv_queue() == 2);
    n.poll().settle();
    n.poll().settle();
    assert_eq!(unacked(n.a, lp), 2, "an accepted connection in pingpong mode delays its ACK");
    PING_NOW.fetch_add(11 * MS, Ordering::AcqRel);
    eventually("and ACKs after the timer", || unacked(n.a, lp) == 0);
}
