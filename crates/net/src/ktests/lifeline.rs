//! NW-4 and W67 MR ktests that only mean something while MCP serves (a normal boot with `mcp=service`: the scenario
//! `host/tests/nw/50-lifeline.sh` calls them through bitsmcp's `ktest` tool; on the Mini-PC the desk does). In a
//! ktest boot the gate for bitsmcp is armed only after the ktests ran, so they fail there.

use super::{configured, st, wait_for, SEC, SLIRP_GW};
use crate::{Ipv4, KSocket, NetError, SockAddr, TcpStream};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use ktest::{kassert, ktest, TestResult};

/// The scenario's sink: a host server that takes and holds every connection (reached as 10.0.2.2), on a free port
/// of the run that 50-lifeline.sh gives as `net_test_sink=<port>` in CONFIG.
fn sink() -> Result<SockAddr, String> {
    let v = crate::config("net_test_sink").ok_or("no CONFIG net_test_sink (host/tests/nw/50-lifeline.sh sets it)")?;
    let port = v.trim().parse().map_err(|_| format!("CONFIG net_test_sink={v:?} is not a port"))?;
    Ok(SockAddr { ip: SLIRP_GW, port })
}
/// How many connections "the program" holds (V2-PLAN §6: 1,000).
const CONNS: usize = 1000;
const PLAIN_PORT: u16 = 24986;

/// Whether the gate for the MCP service bitsmcp is armed this boot (`/proc/bitsos/mcp`, as init reads it).
fn mcp_serves() -> Result<bool, String> {
    use mcp_wire::gate::{ARMED_WORD, PROC_FILE};
    let t = vfs::root_ns().read_file(PROC_FILE, 256).map_err(|e| format!("{PROC_FILE}: {e}"))?;
    Ok(String::from_utf8_lossy(&t).split_whitespace().any(|w| w == ARMED_WORD))
}

/// k1-check (spec net.md §5.2): this CPU computes 20 s without ever yielding while the network keeps answering
/// from the others (ping, MCP on another connection; the host or the Mini-PC check list watches). Only over MCP.
fn busy_spin() -> TestResult {
    if !mcp_serves()? {
        return ktest::fail("MCP does not serve (a ktest boot, or no mcp=service): run it over MCP while pinging and calling log");
    }
    let start = time::now_ns();
    let end = start + 20 * SEC;
    let mut n = 0u64;
    while time::now_ns() < end {
        n = n.wrapping_add(1);
        core::hint::spin_loop();
    }
    klog::event!(Info, "net", "ktest.busy_spin", ms = (time::now_ns() - start) / 1_000_000, loops = n);
    Ok(())
}
ktest!("nw.busy.spin", Run("nw/50-lifeline"), busy_spin);

/// V2-PLAN §6, bitsmcp's reserve under pressure (W67 MR): 1,000 connections held (small buffers, as a program's),
/// then every socket buffer of the kernel's stack refused on every thread (the heap is gone as far as sockets go).
/// A 1,001st connection and a new listener get `NoMemory`; bitsmcp's listener (`TCP_BITSOS_RESERVE`) must still
/// accept 3 connections side by side and answer them: the host does 3 rounds of 3 while this test waits for 9
/// refills from the kept pool (`kept_info().reused`: one per accepted connection, the spares and the sockets
/// closed connections gave back), at most 120 s. Without the option bitsmcp's listener holds no pool (red at
/// once), and without the pool the host's calls find no listening socket.
fn pressure() -> TestResult {
    if !mcp_serves()? {
        return ktest::fail("MCP does not serve (a ktest boot, or no mcp=service): host/tests/nw/50-lifeline.sh calls this over MCP");
    }
    let s = st()?;
    if configured(s)?.is_none() {
        return ktest::fail("no network card");
    }
    let k = s.kept_info();
    kassert!(k.made > 0 && k.spare > 0, "bitsmcp's listener holds no reserve (TCP_BITSOS_RESERVE not set): {k:?}");
    let to = sink()?;
    let first = match s.tcp_connect_sized(to, Some(3 * SEC), 4096, 4096) {
        Ok(c) => c,
        Err(_) => return ktest::fail("no sink on 10.0.2.2 (host/tests/nw/50-lifeline.sh starts one and sets CONFIG net_test_sink)"),
    };
    let mut conns: Vec<Box<dyn TcpStream>> = Vec::new();
    conns.try_reserve(CONNS).map_err(|_| "no memory for the connection list")?;
    conns.push(first);
    while conns.len() < CONNS {
        let c = s.tcp_connect_sized(to, Some(10 * SEC), 4096, 4096).map_err(|x| format!("connection {}: {x:?}", conns.len() + 1))?;
        conns.push(c);
    }
    s.inject_no_memory(u32::MAX, None);
    let r = (|| -> TestResult {
        let more = s.tcp_connect_sized(to, Some(2 * SEC), 4096, 4096);
        kassert!(more.as_ref().err() == Some(&NetError::NoMemory), "connection 1,001 without memory: {:?}", more.as_ref().err());
        let l = s.tcp_listen(SockAddr { ip: Ipv4::ANY, port: PLAIN_PORT }, 2);
        kassert!(l.as_ref().err() == Some(&NetError::NoMemory), "a new listener without memory: {:?}", l.as_ref().err());
        let k0 = s.kept_info();
        klog::event!(Info, "net", "ktest.reserve_pressure_ready", conns = conns.len(), kept_made = k0.made, kept_idle = k0.idle;
            "socket memory refused on every thread; bitsmcp lives on its kept sockets");
        wait_for(120 * SEC, || s.kept_info().reused >= k0.reused + 9);
        let k = s.kept_info();
        klog::event!(Info, "net", "ktest.reserve_pressure", reused = k.reused - k0.reused, kept_made = k.made, kept_idle = k.idle);
        kassert!(k.reused >= k0.reused + 9, "only {} kept sockets came back in 120 s (the host makes 3 x 3 MCP calls)", k.reused - k0.reused);
        Ok(())
    })();
    s.inject_no_memory(0, None);
    drop(conns);
    r
}
ktest!("nw.reserve.pressure", Run("nw/50-lifeline"), pressure);
