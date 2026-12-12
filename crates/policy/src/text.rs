//! Rules as text (PM-3): the grammar permd's settings keys `perm.<program>.*` hold and the permd node takes, one
//! rule per line (`\n` or `;` between rules, as settings lists are written). Words, in this order:
//!
//! ```text
//! <allow|ask|deny> path <modes> <prefix>            modes: letters of r w c ("rwc"); the prefix may hold spaces
//! <allow|ask|deny> net <dirs> <proto> <addr> <ports> dirs: connect, bind, listen joined by "," or "any";
//!                                                    proto: tcp udp unix any; addr: any, 10.0.0.0/8, fe80::/10;
//!                                                    ports: any, 443, 1000-2000
//! <allow|ask|deny> device <class> [name prefix]      class: microphone audio camera input_grab screen_capture
//!                                                    raw_usb disk gpu other
//! <allow|ask|deny> signal <number|any> <pid|any>
//! <allow|ask|deny> action <pattern>                 an exact name, or a prefix ending in "*"
//! <allow|ask|deny> scheduling <pattern>
//! default <path|net|device|signal|mcp_action|scheduling> <allow|ask|deny>
//! timeout <seconds>                                  how long an ask of this program waits
//! ```
//!
//! An empty line is nothing; any other line the grammar does not know refuses the whole set (a rule Georg wrote
//! is never dropped silently). `body` writes the rule an answer keeps for exactly one access, without its
//! decision; `set_text` writes a whole set back (the MCP view).

use crate::rules::{dirs, modes, Decision, DeviceRule, Learned, NameRule, NetRule, PathRule, RuleSet, SignalRule};
use crate::{decision_name, AccessClass, DeviceClass, IpAddr, NetProto, ALL_CLASSES};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The device classes by their words.
pub const DEVICE_WORDS: [(DeviceClass, &str); 9] = [
    (DeviceClass::Microphone, "microphone"),
    (DeviceClass::Audio, "audio"),
    (DeviceClass::Camera, "camera"),
    (DeviceClass::InputGrab, "input_grab"),
    (DeviceClass::ScreenCapture, "screen_capture"),
    (DeviceClass::RawUsb, "raw_usb"),
    (DeviceClass::Disk, "disk"),
    (DeviceClass::Gpu, "gpu"),
    (DeviceClass::Other, "other"),
];

pub fn device_word(c: DeviceClass) -> &'static str {
    DEVICE_WORDS.iter().find(|w| w.0 == c).map_or("other", |w| w.1)
}

fn device_of(w: &str) -> Option<DeviceClass> {
    DEVICE_WORDS.iter().find(|x| x.1 == w).map(|x| x.0)
}

fn decision_of(w: &str) -> Option<Decision> {
    match w {
        "allow" => Some(Decision::Allow),
        "ask" => Some(Decision::Ask),
        "deny" => Some(Decision::Deny),
        _ => None,
    }
}

fn class_of(w: &str) -> Option<AccessClass> {
    ALL_CLASSES.into_iter().find(|c| crate::class_name(*c) == w)
}

/// A whole set from its lines; Err names the first line not understood.
pub fn parse_set(text: &str) -> Result<RuleSet, String> {
    let mut s = RuleSet::allow_all();
    for line in text.split(['\n', ';']).map(str::trim).filter(|l| !l.is_empty()) {
        add_line(&mut s, line).map_err(|why| format!("{line:?}: {why}"))?;
    }
    Ok(s)
}

fn add_line(s: &mut RuleSet, line: &str) -> Result<(), &'static str> {
    let (first, rest) = split_word(line);
    match first {
        "default" => {
            let (c, rest) = split_word(rest);
            let (d, rest) = split_word(rest);
            if !rest.is_empty() {
                return Err("default takes a class and a decision");
            }
            let c = class_of(c).ok_or("unknown class")?;
            s.defaults[c as usize] = decision_of(d).ok_or("unknown decision")?;
            Ok(())
        }
        "timeout" => {
            let secs: u64 = rest.parse().map_err(|_| "timeout takes whole seconds")?;
            if secs == 0 {
                return Err("a timeout of 0 s asks nobody");
            }
            s.ask_timeout_ns = Some(secs.saturating_mul(1_000_000_000));
            Ok(())
        }
        w => {
            let d = decision_of(w).ok_or("a line starts with allow, ask, deny, default or timeout")?;
            let mut l = parse_body(rest)?;
            l.set_decision(d);
            // Pushed, never merged: two lines for the same access both stay, and the stricter decides.
            match l {
                Learned::Path(r) => s.paths.push(r),
                Learned::Net(r) => s.net.push(r),
                Learned::Device(r) => s.devices.push(r),
                Learned::Signal(r) => s.signals.push(r),
                Learned::Action(r) => s.actions.push(r),
                Learned::Scheduling(r) => s.scheduling.push(r),
            }
            Ok(())
        }
    }
}

fn split_word(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.find(' ') {
        Some(i) => (&s[..i], s[i + 1..].trim_start()),
        None => (s, ""),
    }
}

/// One rule without its decision (`body`'s grammar), as Allow.
pub fn parse_body(body: &str) -> Result<Learned, &'static str> {
    let (kind, rest) = split_word(body);
    let d = Decision::Allow;
    match kind {
        "path" => {
            let (m, prefix) = split_word(rest);
            if prefix.is_empty() || !prefix.starts_with('/') {
                return Err("a path rule takes modes and an absolute prefix");
            }
            Ok(Learned::Path(PathRule { prefix: prefix.to_string(), modes: modes_of(m)?, decision: d }))
        }
        "net" => {
            let w: Vec<&str> = rest.split_whitespace().collect();
            let [dw, pw, aw, portw] = w[..] else { return Err("a net rule takes directions, protocol, address and ports") };
            Ok(Learned::Net(NetRule { dirs: dirs_of(dw)?, proto: proto_of(pw)?, addr: addr_of(aw)?, ports: ports_of(portw)?, decision: d }))
        }
        "device" => {
            let (c, name) = split_word(rest);
            let class = device_of(c).ok_or("unknown device class")?;
            Ok(Learned::Device(DeviceRule { class, name: (!name.is_empty()).then(|| name.to_string()), decision: d }))
        }
        "signal" => {
            let w: Vec<&str> = rest.split_whitespace().collect();
            let [sw, pw] = w[..] else { return Err("a signal rule takes a signal and a pid") };
            Ok(Learned::Signal(SignalRule { signal: any_num(sw)?, target_pid: any_num(pw)?, decision: d }))
        }
        "action" | "scheduling" => {
            if rest.is_empty() || rest.contains(char::is_whitespace) {
                return Err("a name rule takes one pattern");
            }
            let r = NameRule { pattern: rest.to_string(), decision: d };
            Ok(if kind == "action" { Learned::Action(r) } else { Learned::Scheduling(r) })
        }
        _ => Err("unknown kind of rule"),
    }
}

fn modes_of(w: &str) -> Result<u8, &'static str> {
    let mut m = 0;
    for c in w.chars() {
        m |= match c {
            'r' => modes::READ,
            'w' => modes::WRITE,
            'c' => modes::CREATE,
            _ => return Err("modes are letters of r, w, c"),
        };
    }
    if m == 0 { Err("no mode") } else { Ok(m) }
}

fn dirs_of(w: &str) -> Result<u8, &'static str> {
    if w == "any" {
        return Ok(dirs::ALL);
    }
    let mut m = 0;
    for p in w.split(',') {
        m |= match p {
            "connect" => dirs::CONNECT,
            "bind" => dirs::BIND,
            "listen" => dirs::LISTEN,
            _ => return Err("directions are connect, bind, listen or any"),
        };
    }
    Ok(m)
}

fn proto_of(w: &str) -> Result<Option<NetProto>, &'static str> {
    Ok(Some(match w {
        "any" => return Ok(None),
        "tcp" => NetProto::Tcp,
        "udp" => NetProto::Udp,
        "unix" => NetProto::Unix,
        _ => return Err("protocol is tcp, udp, unix or any"),
    }))
}

fn any_num(w: &str) -> Result<Option<u32>, &'static str> {
    if w == "any" {
        return Ok(None);
    }
    w.parse().map(Some).map_err(|_| "a number or any")
}

fn ports_of(w: &str) -> Result<(u16, u16), &'static str> {
    if w == "any" {
        return Ok((0, u16::MAX));
    }
    let p = |x: &str| x.parse::<u16>().map_err(|_| "ports are a number, lo-hi or any");
    match w.split_once('-') {
        Some((a, b)) => Ok((p(a)?, p(b)?)),
        None => p(w).map(|x| (x, x)),
    }
}

fn addr_of(w: &str) -> Result<Option<(IpAddr, u8)>, &'static str> {
    if w == "any" {
        return Ok(None);
    }
    let (a, bits) = match w.split_once('/') {
        Some((a, b)) => (a, Some(b.parse::<u8>().map_err(|_| "a prefix length is a number")?)),
        None => (w, None),
    };
    let ip = if a.contains(':') { IpAddr::V6(v6_of(a)?) } else { IpAddr::V4(v4_of(a)?) };
    let full = if matches!(ip, IpAddr::V4(_)) { 32 } else { 128 };
    Ok(Some((ip, bits.unwrap_or(full))))
}

fn v4_of(a: &str) -> Result<[u8; 4], &'static str> {
    let mut out = [0u8; 4];
    let mut n = 0;
    for p in a.split('.') {
        if n == 4 {
            return Err("an IPv4 address has four parts");
        }
        out[n] = p.parse().map_err(|_| "an IPv4 part is 0 to 255")?;
        n += 1;
    }
    if n == 4 { Ok(out) } else { Err("an IPv4 address has four parts") }
}

fn v6_of(a: &str) -> Result<[u8; 16], &'static str> {
    let groups = |s: &str| -> Result<Vec<u16>, &'static str> {
        if s.is_empty() {
            return Ok(Vec::new());
        }
        s.split(':').map(|g| u16::from_str_radix(g, 16).map_err(|_| "an IPv6 group is up to four hex digits")).collect()
    };
    let words = match a.split_once("::") {
        Some((head, tail)) => {
            let (h, t) = (groups(head)?, groups(tail)?);
            if h.len() + t.len() > 7 {
                return Err("an IPv6 address has eight groups");
            }
            let mut w = h;
            w.resize(8 - t.len(), 0);
            w.extend(t);
            w
        }
        None => groups(a)?,
    };
    if words.len() != 8 {
        return Err("an IPv6 address has eight groups");
    }
    let mut out = [0u8; 16];
    for (i, w) in words.iter().enumerate() {
        out[2 * i..2 * i + 2].copy_from_slice(&w.to_be_bytes());
    }
    Ok(out)
}

fn modes_text(m: u8) -> String {
    let mut s = String::new();
    for (bit, c) in [(modes::READ, 'r'), (modes::WRITE, 'w'), (modes::CREATE, 'c')] {
        if m & bit != 0 {
            s.push(c);
        }
    }
    s
}

fn dirs_text(m: u8) -> String {
    if m & dirs::ALL == dirs::ALL {
        return "any".to_string();
    }
    let all = [(dirs::CONNECT, "connect"), (dirs::BIND, "bind"), (dirs::LISTEN, "listen")];
    all.iter().filter(|(b, _)| m & b != 0).map(|(_, w)| *w).collect::<Vec<_>>().join(",")
}

fn proto_text(p: Option<NetProto>) -> &'static str {
    match p {
        None | Some(NetProto::Other) => "any",
        Some(NetProto::Tcp) => "tcp",
        Some(NetProto::Udp) => "udp",
        Some(NetProto::Unix) => "unix",
    }
}

fn opt_num(n: Option<u32>) -> String {
    n.map_or_else(|| "any".to_string(), |n| n.to_string())
}

/// The rule's line without its decision (what `parse_body` reads back).
pub fn body(l: &Learned) -> String {
    match l {
        Learned::Path(r) => format!("path {} {}", modes_text(r.modes), r.prefix),
        Learned::Net(r) => {
            let addr = r.addr.map_or_else(|| "any".to_string(), |(a, b)| format!("{}/{b}", crate::ip_text(a)));
            let ports = match r.ports {
                (0, u16::MAX) => "any".to_string(),
                (a, b) if a == b => a.to_string(),
                (a, b) => format!("{a}-{b}"),
            };
            format!("net {} {} {addr} {ports}", dirs_text(r.dirs), proto_text(r.proto))
        }
        Learned::Device(r) => match &r.name {
            Some(n) => format!("device {} {n}", device_word(r.class)),
            None => format!("device {}", device_word(r.class)),
        },
        Learned::Signal(r) => format!("signal {} {}", opt_num(r.signal), opt_num(r.target_pid)),
        Learned::Action(r) => format!("action {}", r.pattern),
        Learned::Scheduling(r) => format!("scheduling {}", r.pattern),
    }
}

/// A whole set as lines (`parse_set` reads it back to an equal set).
pub fn set_text(s: &RuleSet) -> String {
    let mut out = String::new();
    for c in ALL_CLASSES {
        let d = s.defaults[c as usize];
        if d != Decision::Allow {
            out.push_str(&format!("default {} {}\n", crate::class_name(c), decision_name(d)));
        }
    }
    if let Some(ns) = s.ask_timeout_ns {
        out.push_str(&format!("timeout {}\n", ns.div_ceil(1_000_000_000)));
    }
    let mut line = |l: Learned, d: Decision| {
        out.push_str(&format!("{} {}\n", decision_name(d), body(&l)));
    };
    for r in &s.paths {
        line(Learned::Path(r.clone()), r.decision);
    }
    for r in &s.net {
        line(Learned::Net(r.clone()), r.decision);
    }
    for r in &s.devices {
        line(Learned::Device(r.clone()), r.decision);
    }
    for r in &s.signals {
        line(Learned::Signal(r.clone()), r.decision);
    }
    for r in &s.actions {
        line(Learned::Action(r.clone()), r.decision);
    }
    for r in &s.scheduling {
        line(Learned::Scheduling(r.clone()), r.decision);
    }
    out
}
