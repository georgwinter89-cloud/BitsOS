//! The DHCP client sends the host name (option 12) and asks for the domain (option 55 holds 15), and the domain
//! of the server's answer reaches the card's view. The server here is the test, frame by frame.

use super::*;
use smoltcp::phy::ChecksumCapabilities;
use smoltcp::wire::{
    DhcpMessageType, DhcpOption, DhcpPacket, DhcpRepr, EthernetAddress, EthernetFrame, EthernetProtocol, EthernetRepr, IpAddress,
    IpProtocol, Ipv4Address, Ipv4Packet, Ipv4Repr, UdpPacket, UdpRepr,
};

const CARD_MAC: [u8; 6] = [2, 0, 0, 0, 0, 0x7C];
const SERVER_MAC: [u8; 6] = [2, 0, 0, 0, 0, 0x01];

struct DhcpCard {
    rx: SpinLock<VecDeque<Vec<u8>>>,
    tx: SpinLock<Vec<Vec<u8>>>,
}

impl NetDevice for DhcpCard {
    fn name(&self) -> &str {
        "dhcp-test"
    }
    fn mac(&self) -> MacAddr {
        MacAddr(CARD_MAC)
    }
    fn link(&self) -> LinkState {
        LinkState { up: true, speed_mbps: 1000, full_duplex: true }
    }
    fn transmit(&self, frame: &[u8]) -> Result<(), devmodel::DevError> {
        self.tx.lock().push(frame.to_vec());
        Ok(())
    }
    fn receive(&self, buf: &mut [u8]) -> Option<usize> {
        let f = self.rx.lock().pop_front()?;
        buf[..f.len()].copy_from_slice(&f);
        Some(f.len())
    }
    fn poll_tx(&self, frame: &[u8]) -> bool {
        self.transmit(frame).is_ok()
    }
}

fn test_host_name() -> Vec<u8> {
    b"bitsos-test".to_vec()
}

/// The DHCP payloads the card sent so far (its UDP datagrams to port 67).
fn sent(card: &DhcpCard) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for f in card.tx.lock().iter() {
        let Ok(e) = EthernetFrame::new_checked(&f[..]) else { continue };
        if e.ethertype() != EthernetProtocol::Ipv4 {
            continue;
        }
        let Ok(ip) = Ipv4Packet::new_checked(e.payload()) else { continue };
        if ip.next_header() != IpProtocol::Udp {
            continue;
        }
        let Ok(u) = UdpPacket::new_checked(ip.payload()) else { continue };
        if u.dst_port() == 67 {
            out.push(u.payload().to_vec());
        }
    }
    out
}

/// A server's answer of `kind` to the client's transaction `xid`, with the domain `fritz.box`.
fn answer(kind: DhcpMessageType, xid: u32) -> Vec<u8> {
    let server = Ipv4Address::new(192, 168, 100, 1);
    let domain = [DhcpOption { kind: 15, data: b"fritz.box" }];
    let repr = DhcpRepr {
        message_type: kind,
        transaction_id: xid,
        secs: 0,
        client_hardware_address: EthernetAddress(CARD_MAC),
        client_ip: Ipv4Address::UNSPECIFIED,
        your_ip: Ipv4Address::new(192, 168, 100, 20),
        server_ip: server,
        router: Some(server),
        subnet_mask: Some(Ipv4Address::new(255, 255, 255, 0)),
        relay_agent_ip: Ipv4Address::UNSPECIFIED,
        broadcast: false,
        requested_ip: None,
        client_identifier: None,
        server_identifier: Some(server),
        parameter_request_list: None,
        dns_servers: None,
        max_size: None,
        lease_duration: Some(3600),
        renew_duration: None,
        rebind_duration: None,
        additional_options: &domain,
    };
    let dhcp_len = repr.buffer_len();
    let udp = UdpRepr { src_port: 67, dst_port: 68 };
    let ip = Ipv4Repr { src_addr: server, dst_addr: Ipv4Address::BROADCAST, next_header: IpProtocol::Udp, payload_len: 8 + dhcp_len, hop_limit: 64 };
    let eth = EthernetRepr { src_addr: EthernetAddress(SERVER_MAC), dst_addr: EthernetAddress::BROADCAST, ethertype: EthernetProtocol::Ipv4 };
    let caps = ChecksumCapabilities::default();
    let mut f = alloc::vec![0u8; eth.buffer_len() + ip.buffer_len() + ip.payload_len];
    let mut frame = EthernetFrame::new_unchecked(&mut f[..]);
    eth.emit(&mut frame);
    let mut p = Ipv4Packet::new_unchecked(frame.payload_mut());
    ip.emit(&mut p, &caps);
    let mut u = UdpPacket::new_unchecked(p.payload_mut());
    udp.emit(&mut u, &IpAddress::Ipv4(server), &IpAddress::Ipv4(Ipv4Address::BROADCAST), dhcp_len, |b| {
        repr.emit(&mut DhcpPacket::new_unchecked(b)).expect("the answer fits");
    }, &caps);
    f
}

/// Polls until `f` holds (bounded by rounds, not time).
fn rounds_until(p: &mut Poller, what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..20_000 {
        if f() {
            return;
        }
        p.round();
        thread::yield_now();
    }
    panic!("never happened: {what}");
}

#[test]
fn the_host_name_goes_out_and_the_domain_comes_in() {
    klog::set_serial(false);
    dhcp::set_host_name_source(test_host_name);
    let s = Stack::new_static(clock, 9, false);
    let card = Arc::new(DhcpCard { rx: SpinLock::new(VecDeque::new()), tx: SpinLock::new(Vec::new()) });
    s.add_device(card.clone(), true);
    let mut p = Poller::new(s);
    rounds_until(&mut p, "a DISCOVER", || !sent(&card).is_empty());
    let discover = sent(&card).remove(0);
    let pkt = DhcpPacket::new_checked(&discover[..]).unwrap();
    let opts: Vec<(u8, Vec<u8>)> = pkt.options().map(|o| (o.kind, o.data.to_vec())).collect();
    assert!(opts.contains(&(12, b"bitsos-test".to_vec())), "option 12 in the DISCOVER: {opts:?}");
    let prl = opts.iter().find(|(k, _)| *k == 55).map(|(_, d)| d.clone()).expect("a parameter request list");
    assert!(prl.contains(&15) && prl.starts_with(&[1, 3, 6]), "option 55 asks for the domain: {prl:?}");
    let xid = pkt.transaction_id();
    card.rx.lock().push_back(answer(DhcpMessageType::Offer, xid));
    let before = sent(&card).len();
    rounds_until(&mut p, "a REQUEST", || sent(&card).len() > before);
    let request = sent(&card).pop().unwrap();
    let req = DhcpPacket::new_checked(&request[..]).unwrap();
    assert!(req.options().any(|o| o.kind == 12 && o.data == b"bitsos-test"), "option 12 in the REQUEST too");
    card.rx.lock().push_back(answer(DhcpMessageType::Ack, req.transaction_id()));
    rounds_until(&mut p, "the lease", || s.interfaces().iter().any(|c| c.info.addr.is_some()));
    let view = s.interfaces().into_iter().find(|c| c.name == "dhcp-test").unwrap();
    assert_eq!(view.info.domain.as_deref(), Some("fritz.box"));
}

#[test]
fn the_same_host_name_again_leaks_no_new_option() {
    dhcp::set_host_name_source(test_host_name);
    let (n1, first) = dhcp::host_name_options();
    dhcp::host_name_changed();
    let (n2, again) = dhcp::host_name_options();
    assert!(n2 > n1, "the change was seen ({n1} -> {n2})");
    assert_eq!(first.first().map(|o| o.data), Some(&b"bitsos-test"[..]));
    assert!(core::ptr::eq(first, again), "sethostname with the same name made (and leaked) a new option");
}
