//! Non-SOL_SOCKET options of AF_INET and AF_INET6 sockets: SOL_TCP (`do_tcp_setsockopt`), SOL_UDP, SOL_IP
//! (`ip_setsockopt`) and BitsOS's one private option, `TCP_BITSOS_RESERVE`.
//!
//! `TCP_BITSOS_RESERVE` (W67 MR, V2-PLAN §6): a TCP socket that sets it to 1 before `listen` listens with the
//! stack's kept pool (`stack::kept`): its listening sockets, their spares and their slots in each card's socket
//! table were made while memory was there and come back after every connection, so the listener still accepts
//! 3 connections side by side when programs have taken every free page (Georg's K3b decision). bitsmcp sets it,
//! so the remote access answers under memory pressure as the kernel listener's reserve did. It holds memory for
//! good, so only a caller with CAP_NET_ADMIN in the initial user namespace may set it (EPERM otherwise); after
//! `listen` it is EINVAL (the listener's sockets exist already); `listen` in a network namespace below the initial
//! one answers EOPNOTSUPP (the pool is the kernel stack's, a namespace has only its loopback). Linux has no such option: its number lies far
//! from Linux's SOL_TCP numbers (up to 46 in 7.3.1), so a Linux program never sets it by chance and Linux answers
//! ENOPROTOOPT for it.

use super::{InetSock, Proto, Tcp};
use crate::sock::abi::*;
use super::inet6::SOL_IPV6;
use crate::sock::{cap, flag, Caller};
use alloc::vec::Vec;
use uapi::errno::*;
pub use uapi::mc::TCP_BITSOS_RESERVE;
use vfs::Errno;

/// SOL_IP options accepted with their defaults (`ip_setsockopt`/`ip_getsockopt`: IP_TOS, IP_TTL, IP_PKTINFO,
/// IP_MTU_DISCOVER, IP_RECVERR, IP_RECVTTL, IP_RECVTOS, IP_FREEBIND, IP_BIND_ADDRESS_NO_PORT, IP_MULTICAST_TTL,
/// IP_MULTICAST_LOOP); others are ENOPROTOOPT.
const IP_OPTS: &[(u32, i32)] = &[(1, 0), (2, 64), (8, 0), (10, 1), (11, 0), (12, 0), (13, 0), (15, 0), (24, 0), (33, 1), (34, 1)];

impl InetSock {
    fn reserve(&self) -> bool {
        match &self.proto {
            Proto::Tcp(t) => t.lock().reserve,
            Proto::Udp(_) => false,
        }
    }

    /// `TCP_BITSOS_RESERVE`: 0 or 1, on a TCP socket that does not listen yet, by a caller with CAP_NET_ADMIN.
    fn set_reserve(&self, v: i32, c: &Caller) -> Result<(), Errno> {
        let Proto::Tcp(t) = &self.proto else { return Err(ENOPROTOOPT) };
        if !c.can_initial(cap::NET_ADMIN) {
            return Err(EPERM);
        }
        let on = match v {
            0 => false,
            1 => true,
            _ => return Err(EINVAL),
        };
        let mut g = t.lock();
        if !matches!(g.s, Tcp::Idle) || g.in_progress {
            return Err(EINVAL);
        }
        g.reserve = on;
        Ok(())
    }

    /// Non-SOL_SOCKET options: SOL_TCP on TCP (`do_tcp_setsockopt`), SOL_UDP on UDP, SOL_IP on both
    /// (`ip_setsockopt`, common options kept and given back). `val`: the first bytes the program gave.
    pub fn setsockopt(&self, level: u32, name: u32, optlen: usize, val: Result<Vec<u8>, Errno>, c: &Caller) -> Result<(), Errno> {
        let tcp = matches!(self.proto, Proto::Tcp(_));
        let int = |val: Result<Vec<u8>, Errno>| -> Result<i32, Errno> {
            if optlen < 4 {
                return Err(EINVAL);
            }
            let v = val?;
            Ok(i32::from_le_bytes(v.get(..4).ok_or(EFAULT)?.try_into().unwrap_or([0; 4])))
        };
        match level {
            SOL_TCP if name == TCP_BITSOS_RESERVE => self.set_reserve(int(val)?, c),
            SOL_TCP if tcp => {
                let v = int(val)?;
                match name {
                    TCP_NODELAY => {
                        self.opts.set(flag::NODELAY, v != 0);
                        self.options_changed();
                    }
                    TCP_CORK => self.opts.set(flag::CORK, v != 0),
                    // `__tcp_sock_set_quickack` (linux-7.3.1/net/ipv4/tcp.c:3687): 0 enters pingpong mode, else
                    // leaves it.
                    TCP_QUICKACK => {
                        self.opts.set(flag::PINGPONG, v == 0);
                        self.options_changed();
                    }
                    TCP_MAXSEG if !(88..=65535).contains(&v) && v != 0 => return Err(EINVAL),
                    TCP_KEEPIDLE | TCP_KEEPINTVL if !(1..=32767).contains(&v) => return Err(EINVAL),
                    TCP_KEEPCNT if !(1..=127).contains(&v) => return Err(EINVAL),
                    TCP_MAXSEG | TCP_KEEPIDLE | TCP_KEEPINTVL | TCP_KEEPCNT => {
                        self.ip_opts.lock().insert((level, name), v);
                    }
                    _ => return Err(ENOPROTOOPT),
                }
                Ok(())
            }
            SOL_IP => {
                if !IP_OPTS.iter().any(|(n, _)| *n == name) {
                    return Err(ENOPROTOOPT);
                }
                // ip_setsockopt takes a byte for the small options and an int otherwise.
                let v = if optlen >= 4 {
                    int(val)?
                } else if optlen >= 1 {
                    val?.first().copied().unwrap_or(0) as i32
                } else {
                    return Err(EINVAL);
                };
                self.ip_opts.lock().insert((level, name), v);
                Ok(())
            }
            SOL_IPV6 if self.is_v6() => self.setsockopt6(name, optlen, val, c),
            SOL_UDP if !tcp => {
                let v = int(val)?;
                // UDP_CORK (1), UDP_SEGMENT (103), UDP_GRO (104): kept, not acted on.
                if ![1, 103, 104].contains(&name) {
                    return Err(ENOPROTOOPT);
                }
                self.ip_opts.lock().insert((level, name), v);
                Ok(())
            }
            _ => Err(ENOPROTOOPT),
        }
    }

    pub fn getsockopt(&self, level: u32, name: u32) -> Result<Vec<u8>, Errno> {
        let tcp = matches!(self.proto, Proto::Tcp(_));
        let stored = |d: i32| self.ip_opts.lock().get(&(level, name)).copied().unwrap_or(d);
        let v = match level {
            SOL_TCP if tcp => match name {
                TCP_BITSOS_RESERVE => self.reserve() as i32,
                TCP_NODELAY => self.opts.has(flag::NODELAY) as i32,
                TCP_CORK => self.opts.has(flag::CORK) as i32,
                TCP_QUICKACK => !self.opts.has(flag::PINGPONG) as i32,
                TCP_MAXSEG => stored(536),
                TCP_KEEPIDLE => stored(7200),
                TCP_KEEPINTVL => stored(75),
                TCP_KEEPCNT => stored(9),
                _ => return Err(ENOPROTOOPT),
            },
            SOL_IP => match IP_OPTS.iter().find(|(n, _)| *n == name) {
                Some((_, d)) => stored(*d),
                None => return Err(ENOPROTOOPT),
            },
            SOL_UDP if !tcp && [1, 103, 104].contains(&name) => stored(0),
            SOL_UDP if !tcp => return Err(ENOPROTOOPT),
            SOL_IPV6 if self.is_v6() => return self.getsockopt6(name),
            // A level the protocol does not know: `ip_getsockopt` says EOPNOTSUPP (its setsockopt ENOPROTOOPT),
            // `ipv6_getsockopt` ENOPROTOOPT.
            _ => return Err(if self.is_v6() { ENOPROTOOPT } else { EOPNOTSUPP }),
        };
        Ok(v.to_le_bytes().to_vec())
    }

}
