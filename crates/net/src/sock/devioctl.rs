//! The interface ioctls every socket answers (linux-7.3.1/net/socket.c `sock_ioctl`/`sock_do_ioctl`,
//! net/core/dev_ioctl.c `dev_ioctl`/`dev_ifconf`, net/ipv4/af_inet.c `inet_ioctl`, net/ipv4/devinet.c
//! `devinet_ioctl`/`inet_gifconf`, net/ipv4/arp.c `arp_ioctl`, net/ethtool/ioctl.c): SIOCGIFNAME/INDEX/FLAGS/
//! MTU/METRIC/TXQLEN/HWADDR/MAP/CONF on any socket, the address family (SIOCGIFADDR, NETMASK, BRDADDR, DSTADDR)
//! on AF_INET sockets, ETHTOOL_GLINK. What changes an interface needs CAP_NET_ADMIN (EPERM for programs); for
//! root it is EOPNOTSUPP (the kernel's stack owns the configuration). Every command copies the whole 40-byte
//! `struct ifreq` in first (EFAULT) and the whole struct back when it answers, as Linux does.

use super::abi::{SIOCATMARK, SIOCOUTQNSD};
use super::{Kind, SockFile};
use crate::ifview::{self, Addr, Link};
use crate::netns::NlFail;
use uapi::errno::*;
use vfs::sys::UserMem;

// The socket ioctl numbers of include/uapi/linux/sockios.h, kept as Linux lists them (some without a handler).
pub const SIOCADDRT: u64 = 0x890B;
pub const SIOCDELRT: u64 = 0x890C;
pub const SIOCRTMSG: u64 = 0x890D;
pub const SIOCGIFNAME: u64 = 0x8910;
pub const SIOCSIFLINK: u64 = 0x8911;
pub const SIOCGIFCONF: u64 = 0x8912;
pub const SIOCGIFFLAGS: u64 = 0x8913;
pub const SIOCSIFFLAGS: u64 = 0x8914;
pub const SIOCGIFADDR: u64 = 0x8915;
pub const SIOCSIFADDR: u64 = 0x8916;
pub const SIOCGIFDSTADDR: u64 = 0x8917;
pub const SIOCSIFDSTADDR: u64 = 0x8918;
pub const SIOCDIFADDR: u64 = 0x8936;
pub const SIOCGIFBRDADDR: u64 = 0x8919;
pub const SIOCSIFBRDADDR: u64 = 0x891a;
pub const SIOCGIFNETMASK: u64 = 0x891b;
pub const SIOCSIFNETMASK: u64 = 0x891c;
pub const SIOCGIFMETRIC: u64 = 0x891d;
pub const SIOCSIFMETRIC: u64 = 0x891e;
pub const SIOCGIFMEM: u64 = 0x891f;
pub const SIOCSIFMEM: u64 = 0x8920;
pub const SIOCGIFMTU: u64 = 0x8921;
pub const SIOCSIFMTU: u64 = 0x8922;
pub const SIOCSIFNAME: u64 = 0x8923;
pub const SIOCSIFHWADDR: u64 = 0x8924;
pub const SIOCGIFHWADDR: u64 = 0x8927;
pub const SIOCGIFSLAVE: u64 = 0x8929;
pub const SIOCSIFSLAVE: u64 = 0x8930;
pub const SIOCADDMULTI: u64 = 0x8931;
pub const SIOCDELMULTI: u64 = 0x8932;
pub const SIOCGIFINDEX: u64 = 0x8933;
pub const SIOCSIFPFLAGS: u64 = 0x8934;
pub const SIOCGIFPFLAGS: u64 = 0x8935;
pub const SIOCSIFHWBROADCAST: u64 = 0x8937;
pub const SIOCGIFTXQLEN: u64 = 0x8942;
pub const SIOCSIFTXQLEN: u64 = 0x8943;
pub const SIOCETHTOOL: u64 = 0x8946;
pub const SIOCGMIIPHY: u64 = 0x8947;
pub const SIOCGMIIREG: u64 = 0x8948;
pub const SIOCSMIIREG: u64 = 0x8949;
pub const SIOCWANDEV: u64 = 0x894A;
pub const SIOCGSKNS: u64 = 0x894C;
pub const SIOCDARP: u64 = 0x8953;
pub const SIOCGARP: u64 = 0x8954;
pub const SIOCSARP: u64 = 0x8955;
pub const SIOCGIFMAP: u64 = 0x8970;
pub const SIOCSIFMAP: u64 = 0x8971;
pub const SIOCBONDENSLAVE: u64 = 0x8990;
pub const SIOCBONDRELEASE: u64 = 0x8991;
pub const SIOCBONDSETHWADDR: u64 = 0x8992;
pub const SIOCBONDSLAVEINFOQUERY: u64 = 0x8993;
pub const SIOCBONDINFOQUERY: u64 = 0x8994;
pub const SIOCBONDCHANGEACTIVE: u64 = 0x8995;
pub const SIOCBRADDIF: u64 = 0x89a2;
pub const SIOCBRDELIF: u64 = 0x89a3;
pub const SIOCSHWTSTAMP: u64 = 0x89b0;
pub const SIOCGHWTSTAMP: u64 = 0x89b1;
pub const SIOCUNIXFILE: u64 = 0x89e0;
pub const SIOCDEVPRIVATE: u64 = 0x89f0;
pub const ETHTOOL_GLINK: u32 = 0x0a;

/// `struct ifreq`, `struct ifconf`, `struct rtentry`, `struct arpreq`.
const IFREQ: usize = 40;
const IFCONF: usize = 16;
const RTENTRY: usize = 120;
const ARPREQ: usize = 68;
const AF_INET: u16 = 2;

/// Who asks (root has CAP_NET_ADMIN).
pub struct Asker<'a> {
    pub mem: &'a dyn UserMem,
    pub caller: super::Caller,
    /// NW-11: the socket's network namespace (`sock_net`): the interfaces asked about are its own.
    pub net: crate::netns::Net,
}

impl Asker<'_> {
    /// CAP_NET_ADMIN over the namespace (`ns_capable(net->user_ns, CAP_NET_ADMIN)`).
    fn admin(&self) -> bool {
        self.caller.can(super::cap::NET_ADMIN)
    }
}

fn get(a: &Asker<'_>, at: u64, n: usize) -> Result<alloc::vec::Vec<u8>, i64> {
    let mut b = alloc::vec![0u8; n];
    if a.mem.read(at, &mut b) { Ok(b) } else { Err(EFAULT) }
}

fn put(a: &Asker<'_>, at: u64, b: &[u8]) -> Result<(), i64> {
    if a.mem.write(at, b) { Ok(()) } else { Err(EFAULT) }
}

/// The interface ioctls of a socket: Some(result) when `cmd` is one of them, None for the socket's own ioctl
/// (`File::ioctl`: SIOCINQ, SIOCATMARK, SIOCGSTAMP, FIOGETOWN, ...) and everything else.
pub fn ioctl(a: &Asker<'_>, k: &SockFile, cmd: u64, arg: u64) -> Option<i64> {
    let r = match cmd {
        SIOCGIFCONF => ifconf(a, arg),
        // The private range goes to the device before the protocol (`sock_ioctl`).
        c if (SIOCDEVPRIVATE..=SIOCDEVPRIVATE + 15).contains(&c) => dev_ioctl(a, cmd, arg),
        // `sock_ioctl` itself: owner and stamps (the socket's own `File::ioctl`).
        0x8901..=0x8904 | 0x8906 | 0x8907 => return None,
        SIOCGSKNS => Err(if a.admin() { EOPNOTSUPP } else { EPERM }),
        // `sock_ioctl` hands SIOCIWFIRST..SIOCIWLAST to wext on every socket (net/socket.c:1271-1273).
        0x8B00..=0x8BFF => wext(a, cmd, arg),
        _ => match &k.kind {
            // `inet6_ioctl`: routes and addresses change with CAP_NET_ADMIN only (no IPv6 configuration here);
            // the IPv4 address ioctls are not AF_INET6's and go to the device path.
            Kind::Inet(i) if i.is_v6() => match cmd {
                SIOCADDRT | SIOCDELRT | SIOCSIFADDR | SIOCDIFADDR | SIOCSIFDSTADDR => need_admin(a),
                SIOCOUTQNSD | SIOCATMARK if i.linux_type() == super::abi::SOCK_STREAM => return None,
                _ if is_socket_ioctl(cmd) => dev_ioctl(a, cmd, arg),
                _ => return None,
            },
            Kind::Inet(i) => match cmd {
                SIOCADDRT | SIOCDELRT => route(a, arg),
                SIOCRTMSG => Err(EINVAL),
                SIOCDARP | SIOCGARP | SIOCSARP => arp(a, cmd, arg),
                SIOCGIFADDR | SIOCGIFBRDADDR | SIOCGIFNETMASK | SIOCGIFDSTADDR | SIOCGIFPFLAGS | SIOCSIFADDR | SIOCSIFBRDADDR
                | SIOCSIFNETMASK | SIOCSIFDSTADDR | SIOCSIFPFLAGS | SIOCSIFFLAGS => devinet(a, cmd, arg),
                // `tcp_ioctl`'s own (SIOCATMARK, SIOCOUTQNSD) stay with the socket; UDP has neither (the
                // device path: the ifreq is read, then ENOTTY).
                SIOCOUTQNSD | SIOCATMARK if i.linux_type() == super::abi::SOCK_STREAM => return None,
                _ if is_socket_ioctl(cmd) => dev_ioctl(a, cmd, arg),
                _ => return None,
            },
            Kind::Unix(_) if cmd == SIOCUNIXFILE => Err(if a.admin() { EOPNOTSUPP } else { EPERM }),
            // `unix_ioctl` answers SIOCATMARK itself.
            Kind::Unix(_) if cmd == SIOCATMARK => return None,
            _ if is_socket_ioctl(cmd) => dev_ioctl(a, cmd, arg),
            _ => return None,
        },
    };
    Some(r.unwrap_or_else(|e| -e))
}


/// `is_socket_ioctl_cmd`: type 0x89.
fn is_socket_ioctl(cmd: u64) -> bool {
    (cmd >> 8) & 0xff == 0x89
}

/// The name in an ifreq after `ifr_name[IFNAMSIZ-1] = 0` and the alias cut at ':' (`dev_ioctl`): the name to
/// look up and the position of the colon.
fn name_of(r: &mut [u8]) -> (alloc::vec::Vec<u8>, Option<usize>) {
    r[15] = 0;
    let n = r[..16].iter().position(|b| *b == 0).unwrap_or(15);
    let colon = r[..n].iter().position(|b| *b == b':');
    (r[..colon.unwrap_or(n)].to_vec(), colon)
}

fn by_name(a: &Asker<'_>, n: &[u8]) -> Result<Link, i64> {
    ifview::by_name_in(&a.net, n).ok_or(ENODEV)
}

/// NW-11: SIOCSIFFLAGS on a namespace's lo (`dev_change_flags` with the short `ifr_flags`): CAP_NET_ADMIN over the
/// namespace (EPERM), the device (ENODEV). On an AF_INET socket (`inet`) an alias name ("lo:1") means its
/// address (`devinet_ioctl`: EADDRNOTAVAIL without one, deleted when IFF_UP is clear, NW-12); `dev_ioctl` cuts
/// the alias off and changes the device. The initial namespace's interfaces are the kernel's: a program changes
/// none of them.
fn set_flags(a: &Asker<'_>, name: &[u8], colon: Option<usize>, r: &[u8], inet: bool) -> Result<i64, i64> {
    let Some(v) = &a.net else { return need_admin(a) };
    if !a.admin() {
        return Err(EPERM);
    }
    let l = by_name(a, name)?;
    let flags = u16::from_le_bytes([r[16], r[17]]) as u32;
    if let (Some(c), true) = (colon, inet) {
        let mut full = r[..16].to_vec();
        full[c] = b':';
        let label = full_name(&full);
        v.edit("alias", |d| {
            let i = d.addrs.iter().position(|x| x.label_or(&l.name).as_bytes() == label).ok_or(NlFail(EADDRNOTAVAIL, None))?;
            if flags & ifview::IFF_UP == 0 {
                d.delete(i);
            }
            Ok(())
        })
        .map_err(|e| e.0)?;
        return Ok(0);
    }
    v.change_lo_flags(flags)?;
    Ok(0)
}

/// The NUL-terminated name at the start of an ifreq.
fn full_name(r: &[u8]) -> &[u8] {
    &r[..r[..16].iter().position(|b| *b == 0).unwrap_or(15)]
}

/// NW-12: SIOCSIFMTU / SIOCSIFTXQLEN on a namespace's lo (`dev_ifsioc`): CAP_NET_ADMIN (EPERM) before the device
/// (ENODEV); a negative value is EINVAL (lo has no MTU bounds, `dev_validate_mtu`). SIOCSIFTXQLEN wants
/// CAP_NET_ADMIN in the initial user namespace (`capable`, linux-7.3.1/net/core/dev_ioctl.c:779), which the
/// namespace hook answers from the credentials (`Ids::capable_initial`).
fn set_dev(a: &Asker<'_>, cmd: u64, name: &[u8], r: &[u8]) -> Result<i64, i64> {
    let Some(v) = &a.net else { return need_admin(a) };
    if !a.admin() || (cmd == SIOCSIFTXQLEN && !a.caller.can_initial(super::cap::NET_ADMIN)) {
        return Err(EPERM);
    }
    by_name(a, name)?;
    let n = i32::from_le_bytes([r[16], r[17], r[18], r[19]]);
    if n < 0 {
        return Err(EINVAL);
    }
    let mtu = cmd == SIOCSIFMTU;
    v.edit(if mtu { "mtu" } else { "txqlen" }, |d| {
        if mtu {
            if d.mtu != n as u32 {
                d.set_mtu(n as u32);
            }
        } else {
            d.txqlen = n as u32;
        }
        Ok(())
    })
    .map_err(|e| e.0)?;
    Ok(0)
}

/// `inet_abc_len`: the classful prefix of an address (0 for 0.0.0.0 and 255.255.255.255), None for multicast.
fn abc_len(ip: [u8; 4]) -> Option<u8> {
    let h = u32::from_be_bytes(ip);
    if h == 0 || h == u32::MAX {
        return Some(0);
    }
    match ip[0] {
        0..=127 => Some(8),
        128..=191 => Some(16),
        192..=223 => Some(24),
        224..=239 => None,
        _ => Some(32),
    }
}

/// NW-12: SIOCSIFADDR / SIOCSIFBRDADDR / SIOCSIFDSTADDR / SIOCSIFNETMASK on a namespace's lo (`devinet_ioctl`,
/// linux-7.3.1/net/ipv4/devinet.c:1062): the address is the first one labelled with the ifreq's name (with its
/// alias); a changed address is deleted (with its secondaries, `inet_del_ifa`) and inserted again. A new
/// address takes its classful prefix (`inet_abc_len`) and the name as its label; 127/8 is host scope
/// (`inet_set_ifa`). SIOCSIFDSTADDR (a peer address, which V2 does not keep apart) is EOPNOTSUPP unless it
/// changes nothing.
fn set_addr(v: &alloc::sync::Arc<crate::netns::NetView>, cmd: u64, l: &Link, label: &[u8], colon: bool, val: [u8; 4]) -> Result<i64, i64> {
    let label_s = alloc::string::String::from_utf8_lossy(label).into_owned();
    // The deletion of the old address stays when the insert fails (`edit_partial`): SIOCSIFADDR answers the
    // insert's error, SIOCSIFBRDADDR and SIOCSIFNETMASK ignore it (`inet_insert_ifa`'s result is dropped).
    v.edit_partial("ioctl", |d| {
        let i = d.addrs.iter().position(|x| x.label_or(&l.name).as_bytes() == label);
        let Some(i) = i else {
            if cmd != SIOCSIFADDR {
                return Err(NlFail(EADDRNOTAVAIL, None));
            }
            let prefix = abc_len(val).ok_or(NlFail(EINVAL, None))?;
            let scope = if val[0] == 127 { ifview::RT_SCOPE_HOST } else { ifview::RT_SCOPE_UNIVERSE };
            let label = colon.then_some(label_s.clone());
            return d.insert(Addr { label, ..Addr::plain(val, prefix, scope, ifview::INFINITY, ifview::INFINITY) });
        };
        let mut x = d.addrs[i].clone();
        match cmd {
            SIOCSIFADDR => {
                let prefix = abc_len(val).ok_or(NlFail(EINVAL, None))?;
                if x.ip == val {
                    return Ok(());
                }
                d.delete(i);
                x.brd = None;
                x.ip = val;
                x.prefix = prefix;
                x.scope = if val[0] == 127 { ifview::RT_SCOPE_HOST } else { ifview::RT_SCOPE_UNIVERSE };
            }
            SIOCSIFBRDADDR => {
                if x.brd.unwrap_or([0; 4]) == val {
                    return Ok(());
                }
                d.delete(i);
                x.brd = (val != [0; 4]).then_some(val);
            }
            SIOCSIFDSTADDR => {
                if x.ip == val {
                    return Ok(());
                }
                abc_len(val).ok_or(NlFail(EINVAL, None))?;
                return Err(NlFail(EOPNOTSUPP, None));
            }
            _ => {
                // `bad_mask`: the ones of a netmask are contiguous.
                let m = u32::from_be_bytes(val);
                if (!m) & (!m).wrapping_add(1) != 0 {
                    return Err(NlFail(EINVAL, None));
                }
                if x.mask() == val {
                    return Ok(());
                }
                d.delete(i);
                x.prefix = m.count_ones() as u8;
            }
        }
        let r = d.insert(x);
        if cmd == SIOCSIFADDR { r } else { Ok(()) }
    })
    .map_err(|e| e.0)?;
    Ok(0)
}

/// `wext_handle_ioctl` (linux-7.3.1/net/wireless/wext-core.c:1061-1081, :988-1015, :940-983): the 32-byte
/// iwreq (EFAULT), then the permission check before the device (SET commands, SIOCGIWENCODE and
/// SIOCGIWENCODEEXT need CAP_NET_ADMIN), then ENODEV for an unknown name, then EOPNOTSUPP: no V2 interface has
/// wireless handlers (cfg80211's wext compatibility for the WLAN interface is not built).
fn wext(a: &Asker<'_>, cmd: u64, arg: u64) -> Result<i64, i64> {
    const SIOCGIWENCODE: u64 = 0x8B2B;
    const SIOCGIWENCODEEXT: u64 = 0x8B35;
    let mut r = get(a, arg, 32)?;
    let set = cmd & 1 == 0;
    if (set || cmd == SIOCGIWENCODE || cmd == SIOCGIWENCODEEXT) && !a.admin() {
        return Err(EPERM);
    }
    // `__dev_get_by_name` on the whole name: wext cuts no ':' alias, unlike `dev_ioctl`.
    r[15] = 0;
    let n = r[..16].iter().position(|b| *b == 0).unwrap_or(15);
    by_name(a, &r[..n])?;
    Err(EOPNOTSUPP)
}

fn need_admin(a: &Asker<'_>) -> Result<i64, i64> {
    if a.admin() { Err(EOPNOTSUPP) } else { Err(EPERM) }
}

/// `dev_ioctl` (after `get_user_ifreq`).
fn dev_ioctl(a: &Asker<'_>, cmd: u64, arg: u64) -> Result<i64, i64> {
    let mut r = get(a, arg, IFREQ)?;
    if cmd == SIOCGIFNAME {
        r[15] = 0;
        let index = i32::from_le_bytes([r[16], r[17], r[18], r[19]]);
        let l = if index > 0 { ifview::by_index_in(&a.net, index as u32) } else { None }.ok_or(ENODEV)?;
        let n = &l.name.as_bytes()[..l.name.len().min(ifview::IFNAME_MAX)];
        r[..n.len()].copy_from_slice(n);
        r[n.len()] = 0;
        put(a, arg, &r)?;
        return Ok(0);
    }
    let (name, colon) = name_of(&mut r);
    let put_int = |r: &mut [u8], v: u32| r[16..20].copy_from_slice(&v.to_le_bytes());
    match cmd {
        SIOCGIFHWADDR => {
            let l = by_name(a, &name)?;
            r[16..18].copy_from_slice(&l.arphrd().to_le_bytes());
            r[18..24].copy_from_slice(&l.mac);
        }
        SIOCGIFFLAGS | SIOCGIFMETRIC | SIOCGIFMTU | SIOCGIFSLAVE | SIOCGIFMAP | SIOCGIFINDEX | SIOCGIFTXQLEN => {
            let l = by_name(a, &name)?;
            match cmd {
                // `ifr_flags` is a short: IFF_LOWER_UP (bit 16) does not fit.
                SIOCGIFFLAGS => r[16..18].copy_from_slice(&(l.flags() as u16).to_le_bytes()),
                SIOCGIFMETRIC => put_int(&mut r, 0),
                SIOCGIFMTU => put_int(&mut r, l.mtu),
                SIOCGIFSLAVE => return Err(EINVAL),
                // `struct ifmap` fields (mem_start, mem_end, base_addr, irq, dma, port): none for these cards.
                SIOCGIFMAP => r[16..37].fill(0),
                SIOCGIFINDEX => put_int(&mut r, l.index),
                _ => put_int(&mut r, l.txqlen),
            }
        }
        SIOCETHTOOL => return ethtool(a, &name, &r),
        SIOCSIFFLAGS => return set_flags(a, &name, colon, &r, false),
        SIOCSIFMTU | SIOCSIFTXQLEN => return set_dev(a, cmd, &name, &r),
        SIOCGMIIPHY | SIOCGMIIREG | SIOCSIFNAME | SIOCSIFMAP | SIOCSIFMETRIC
        | SIOCSIFHWADDR | SIOCSIFSLAVE | SIOCADDMULTI | SIOCDELMULTI | SIOCSIFHWBROADCAST | SIOCSMIIREG | SIOCBONDENSLAVE
        | SIOCBONDRELEASE | SIOCBONDSETHWADDR | SIOCBONDCHANGEACTIVE | SIOCBRADDIF | SIOCBRDELIF | SIOCSHWTSTAMP => {
            return need_admin(a);
        }
        // Bonding queries, WAN devices, hardware stamps and the private range: no V2 device has them.
        SIOCBONDSLAVEINFOQUERY | SIOCBONDINFOQUERY | SIOCWANDEV | SIOCGHWTSTAMP => {
            by_name(a, &name)?;
            return Err(EOPNOTSUPP);
        }
        c if (SIOCDEVPRIVATE..=SIOCDEVPRIVATE + 15).contains(&c) => {
            by_name(a, &name)?;
            return Err(EOPNOTSUPP);
        }
        _ => return Err(ENOTTY),
    }
    if let Some(c) = colon {
        r[c] = b':';
    }
    put(a, arg, &r)?;
    Ok(0)
}

/// `dev_ethtool`: the command word first (EFAULT), then the device (ENODEV); V2 answers ETHTOOL_GLINK.
fn ethtool(a: &Asker<'_>, name: &[u8], r: &[u8]) -> Result<i64, i64> {
    let data = u64::from_le_bytes(r[16..24].try_into().unwrap_or([0; 8]));
    let cmd = u32::from_le_bytes(get(a, data, 4)?.try_into().unwrap_or([0; 4]));
    let l = by_name(a, name)?;
    if cmd != ETHTOOL_GLINK {
        return Err(EOPNOTSUPP);
    }
    let mut v = [0u8; 8];
    v[0..4].copy_from_slice(&cmd.to_le_bytes());
    v[4..8].copy_from_slice(&(l.carrier as u32).to_le_bytes());
    put(a, data, &v)?;
    Ok(0)
}

/// `devinet_ioctl` (AF_INET sockets).
fn devinet(a: &Asker<'_>, cmd: u64, arg: u64) -> Result<i64, i64> {
    let mut r = get(a, arg, IFREQ)?;
    let (name, colon) = name_of(&mut r);
    let orig_family = u16::from_le_bytes([r[16], r[17]]);
    let orig_addr = [r[20], r[21], r[22], r[23]];
    match cmd {
        SIOCGIFADDR | SIOCGIFBRDADDR | SIOCGIFDSTADDR | SIOCGIFNETMASK => {
            r[16..32].fill(0);
            r[16..18].copy_from_slice(&AF_INET.to_le_bytes());
        }
        SIOCSIFFLAGS => return set_flags(a, &name, colon, &r, true),
        SIOCSIFADDR | SIOCSIFBRDADDR | SIOCSIFDSTADDR | SIOCSIFNETMASK => {
            if !a.admin() {
                return Err(EPERM);
            }
            if orig_family != AF_INET {
                return Err(EINVAL);
            }
            let Some(v) = &a.net else { return Err(EOPNOTSUPP) };
            let l = by_name(a, &name)?;
            if let Some(c) = colon {
                r[c] = b':';
            }
            return set_addr(v, cmd, &l, full_name(&r), colon.is_some(), orig_addr);
        }
        _ => return Err(EINVAL),
    }
    let l = by_name(a, &name)?;
    if let Some(c) = colon {
        r[c] = b':';
    }
    // The label is the name with its alias part (`ifa_label`): first label and address (4.4BSD style), then
    // the label alone.
    let full = full_name(&r).to_vec();
    let labelled = |x: &&Addr| x.label_or(&l.name).as_bytes() == full;
    let by_addr = (orig_family == AF_INET).then(|| l.addrs.iter().filter(labelled).find(|x| x.ip == orig_addr)).flatten();
    let ifa = by_addr.or_else(|| l.addrs.iter().find(labelled));
    let ifa = ifa.ok_or(EADDRNOTAVAIL)?;
    let v = match cmd {
        SIOCGIFADDR | SIOCGIFDSTADDR => ifa.ip,
        SIOCGIFBRDADDR => ifa.broadcast(l.loopback).unwrap_or([0; 4]),
        _ => ifa.mask(),
    };
    r[20..24].copy_from_slice(&v);
    put(a, arg, &r)?;
    Ok(0)
}

/// `dev_ifconf` + `inet_gifconf`: one entry per IPv4 address (label, AF_INET address), in interface order; a
/// NULL buffer counts.
fn ifconf(a: &Asker<'_>, arg: u64) -> Result<i64, i64> {
    let c = get(a, arg, IFCONF)?;
    let len = i32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    let buf = u64::from_le_bytes(c[8..16].try_into().unwrap_or([0; 8]));
    let mut total: i32 = 0;
    for l in ifview::links_in(&a.net) {
        for x in &l.addrs {
            if buf == 0 {
                total += IFREQ as i32;
                continue;
            }
            if len.wrapping_sub(total) < IFREQ as i32 {
                break;
            }
            let mut e = [0u8; IFREQ];
            let label = x.label_or(&l.name).as_bytes();
            let n = label.len().min(ifview::IFNAME_MAX);
            e[..n].copy_from_slice(&label[..n]);
            e[16..18].copy_from_slice(&AF_INET.to_le_bytes());
            e[20..24].copy_from_slice(&x.ip);
            // A buffer address at the top of the address space wraps (as Linux's `pos + total`) and fails the
            // copy: EFAULT, never an overflow.
            put(a, buf.wrapping_add(total as u64), &e)?;
            total += IFREQ as i32;
        }
    }
    put(a, arg, &total.to_le_bytes())?;
    Ok(0)
}

/// SIOCADDRT/SIOCDELRT (`ip_rt_ioctl`): the rtentry is read, then CAP_NET_ADMIN.
fn route(a: &Asker<'_>, arg: u64) -> Result<i64, i64> {
    get(a, arg, RTENTRY)?;
    need_admin(a)
}

/// `arp_ioctl`: setting and deleting need CAP_NET_ADMIN; SIOCGARP looks the device up. V2's ARP table lives in
/// the stack (smoltcp keeps it private): no entry is shown (ENXIO, Linux's answer for an unknown address).
fn arp(a: &Asker<'_>, cmd: u64, arg: u64) -> Result<i64, i64> {
    if cmd != SIOCGARP && !a.admin() {
        return Err(EPERM);
    }
    let r = get(a, arg, ARPREQ)?;
    if u16::from_le_bytes([r[0], r[1]]) != AF_INET {
        return Err(EPFNOSUPPORT);
    }
    let flags = i32::from_le_bytes([r[48], r[49], r[50], r[51]]);
    const ATF_PUBL: i32 = 0x08;
    const ATF_NETMASK: i32 = 0x20;
    const ATF_DONTPUB: i32 = 0x40;
    if flags & ATF_PUBL == 0 && flags & (ATF_NETMASK | ATF_DONTPUB) != 0 {
        return Err(EINVAL);
    }
    let dev = &r[52..68];
    let n = dev.iter().position(|b| *b == 0).unwrap_or(16);
    if n > 0 {
        by_name(a, &dev[..n])?;
    } else if cmd == SIOCGARP {
        return Err(ENODEV);
    }
    if cmd != SIOCGARP {
        return Err(EOPNOTSUPP);
    }
    Err(ENXIO)
}

use uapi::errno::EPFNOSUPPORT;
