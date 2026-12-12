//! Host tests of the rule text (`text.rs`): every kind of rule written and read back, the answers' rules,
//! refusals of lines the grammar does not know.

use crate::rules::{dirs, modes, Decision, DeviceRule, Learned, NameRule, NetRule, PathRule, RuleSet, SignalRule};
use crate::text::{body, parse_body, parse_set, set_text};
use crate::{Access, AccessClass, DeviceClass, IpAddr, NetProto};
use alloc::format;
use alloc::string::ToString;
use alloc::vec;

extern crate std;

/// Every kind of rule is written as text and read back to the same set, with \n or ; between rules.
#[test]
fn every_rule_kind_reads_back_as_written() {
    let mut s = RuleSet::allow_all();
    s.defaults[AccessClass::Net as usize] = Decision::Deny;
    s.ask_timeout_ns = Some(20_000_000_000);
    s.paths.push(PathRule { prefix: "/home/user/Meine Dateien".to_string(), modes: modes::WRITE | modes::CREATE, decision: Decision::Deny });
    s.net.push(NetRule { dirs: dirs::CONNECT, proto: Some(NetProto::Tcp), addr: Some((IpAddr::V4([10, 0, 0, 0]), 8)), ports: (443, 443), decision: Decision::Allow });
    s.net.push(NetRule { dirs: dirs::BIND | dirs::LISTEN, proto: None, addr: None, ports: (1000, 2000), decision: Decision::Ask });
    let mut v6 = [0u8; 16];
    v6[0] = 0xfe;
    v6[1] = 0x80;
    v6[15] = 1;
    s.net.push(NetRule { dirs: dirs::ALL, proto: Some(NetProto::Udp), addr: Some((IpAddr::V6(v6), 10)), ports: (0, u16::MAX), decision: Decision::Deny });
    s.devices.push(DeviceRule { class: DeviceClass::Microphone, name: None, decision: Decision::Ask });
    s.devices.push(DeviceRule { class: DeviceClass::Disk, name: Some("/dev/nvme0n1".to_string()), decision: Decision::Deny });
    s.signals.push(SignalRule { signal: Some(9), target_pid: None, decision: Decision::Deny });
    s.actions.push(NameRule { pattern: "app.brave.*".to_string(), decision: Decision::Deny });
    s.scheduling.push(NameRule { pattern: "compositor".to_string(), decision: Decision::Deny });
    let t = set_text(&s);
    assert_eq!(parse_set(&t), Ok(s.clone()), "{t}");
    // A settings list writes ";" between rules.
    assert_eq!(parse_set(&t.replace('\n', ";")), Ok(s));
    assert!(t.contains("deny path wc /home/user/Meine Dateien\n"), "{t}");
    assert!(t.contains("allow net connect tcp 10.0.0.0/8 443\n"), "{t}");
    assert!(t.contains("ask net bind,listen any any 1000-2000\n"), "{t}");
    assert!(t.contains("ask device microphone\n") && t.contains("deny device disk /dev/nvme0n1\n"), "{t}");
    assert!(t.contains("default net deny\n") && t.contains("timeout 20\n"), "{t}");
}

/// IPv6 rules read with and without the :: short form; bad addresses are refused.
#[test]
fn ipv6_with_and_without_the_short_form() {
    let Ok(Learned::Net(r)) = parse_body("net connect tcp fe80::1/10 443") else { panic!() };
    let mut want = [0u8; 16];
    want[0] = 0xfe;
    want[1] = 0x80;
    want[15] = 1;
    assert_eq!(r.addr, Some((IpAddr::V6(want), 10)));
    assert_eq!(parse_body("net connect tcp fe80:0:0:0:0:0:0:1 443").map(|l| body(&l)), Ok("net connect tcp fe80:0:0:0:0:0:0:1/128 443".to_string()));
    assert_eq!(parse_body("net connect tcp ::1 53").map(|l| body(&l)), Ok("net connect tcp 0:0:0:0:0:0:0:1/128 53".to_string()));
    for bad in ["net connect tcp 1:2:3:4:5:6:7:8:9 1", "net connect tcp 1::2::3 1", "net connect tcp 10.0.0 1", "net connect tcp 10.0.0.256 1"] {
        assert!(parse_body(bad).is_err(), "{bad}");
    }
}

/// The rule an answer keeps covers exactly the access it was asked for.
#[test]
fn an_answer_keeps_exactly_its_access() {
    let cases = [
        (Access::Device { class: DeviceClass::Microphone, name: "/dev/snd/pcmC0D0c" }, "device microphone /dev/snd/pcmC0D0c"),
        (Access::Path { path: "/home/user/x y", write: true, create: false }, "path w /home/user/x y"),
        (Access::Path { path: "/etc/hosts", write: false, create: false }, "path r /etc/hosts"),
        (Access::NetConnect { proto: NetProto::Tcp, addr: IpAddr::V4([1, 2, 3, 4]), port: 443 }, "net connect tcp 1.2.3.4/32 443"),
        (Access::NetListen { port: 8080 }, "net listen tcp any 8080"),
        (Access::Signal { target_pid: 77, signal: 9 }, "signal 9 77"),
        (Access::McpAction { tool: "app.x.go" }, "action app.x.go"),
        (Access::Scheduling { grant: "compositor" }, "scheduling compositor"),
    ];
    for (a, want) in cases {
        let l = Learned::of(&a, Decision::Allow);
        assert_eq!(body(&l), want);
        // Read back as permd keeps it ("nie"), it decides that very access.
        let mut s = parse_set(&format!("deny {want}")).unwrap();
        s.defaults = [Decision::Ask; crate::CLASSES];
        assert_eq!(s.decide(&a), Decision::Deny, "{want}");
    }
}

/// Two lines for the same access both stay and the stricter decides.
#[test]
fn two_lines_for_one_access_both_stay_and_the_stricter_decides() {
    let s = parse_set("allow device camera; deny device camera").unwrap();
    assert_eq!(s.devices.len(), 2);
    assert_eq!(s.decide(&Access::Device { class: DeviceClass::Camera, name: "video0" }), Decision::Deny);
}

/// A line the grammar does not know refuses the whole set and is named.
#[test]
fn lines_the_grammar_does_not_know_refuse_the_set() {
    assert_eq!(parse_set(""), Ok(RuleSet::allow_all()));
    assert_eq!(parse_set(" ; \n "), Ok(RuleSet::allow_all()));
    for bad in [
        "permit device camera",
        "deny device webcam",
        "deny path rw relative/path",
        "deny path x /a",
        "deny path rw",
        "deny net connect tcp any",
        "deny net up tcp any 1",
        "deny net connect sctp any 1",
        "deny net connect tcp any 70000",
        "deny signal 9",
        "deny action two words",
        "default files deny",
        "default net maybe",
        "timeout 0",
        "timeout soon",
        "deny frob x",
    ] {
        let e = parse_set(&vec!["allow device audio", bad].join(";")).unwrap_err();
        assert!(e.contains(bad), "{bad}: {e}");
    }
}
