//! Where the box is (plan/spec/tv-block.md 4.1, R9): always 192.168.178.1, the address every FRITZ!Box gives itself
//! (Georg 10.12.). No DHCP view and no maker check: the login still goes only to the certificate pinned on first
//! contact (4.2).

use crate::error::BoxError;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// The box's description address.
pub const BOX: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 178, 1)), crate::tr64::DESC_PORT);

/// The box's description address on this machine.
pub fn locate() -> Result<SocketAddr, BoxError> {
    Ok(BOX)
}
