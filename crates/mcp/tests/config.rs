//! W65-8: remote access only under CONFIG.TXT `mcp=service` (`mcp::Config::remote`, what `start_kernel` arms the
//! gate from): without the line, or with `kernel`, `both` or anything else, nothing remote starts and it is said
//! as an event (the boot screen's row); the token, the port and the connection count as before.
mod common;
use common::*;
use mcp::{Config, StartError};

const TOKEN: &str = "test-token-1234";

fn with<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
}

/// Only mcp=service arms remote access; no line or another value starts nothing and is said as mcp remote.off.
#[test]
fn only_mcp_service_switches_remote_access_on() {
    init();
    assert_eq!(Config::remote(&with(&[("token", TOKEN)])).err(), Some(StartError::NoServiceLine));
    assert!(events("remote.off").iter().any(|e| e.contains("reason=no_line")), "the missing line is said");
    for v in ["kernel", "both", "Service", "on"] {
        assert_eq!(Config::remote(&with(&[("mcp", v), ("token", TOKEN)])).err(), Some(StartError::OtherValue), "{v}");
        assert!(events("remote.off").iter().any(|e| e.contains("reason=other_value") && e.contains(&format!("value={v}"))), "{v} is said");
    }
    let c = Config::remote(&with(&[("mcp", " service "), ("token", TOKEN), ("mcp_port", "9000")])).unwrap();
    assert_eq!((c.port, c.token.as_str(), c.conns), (9000, TOKEN, mcp::shared::DEFAULT_CONNS));
}

/// Under mcp=service a missing or bad token or port is refused, mcp_conns is raised to 3 and a bad one said, the token never printed.
#[test]
fn token_port_and_connections() {
    init();
    for t in ["short", "has a blank", "", &"x".repeat(128)] {
        assert_eq!(Config::remote(&with(&[("mcp", "service"), ("token", t)])).err(), Some(StartError::BadToken), "{t:?}");
    }
    assert_eq!(Config::remote(&with(&[("mcp", "service")])).err(), Some(StartError::NoToken));
    assert_eq!(Config::remote(&with(&[("mcp", "service"), ("token", TOKEN), ("mcp_port", "0")])).err(), Some(StartError::BadPort));
    assert_eq!(Config::remote(&with(&[("mcp", "service"), ("token", TOKEN), ("mcp_port", "x")])).err(), Some(StartError::BadPort));
    let c = Config::remote(&with(&[("mcp", "service"), ("token", TOKEN), ("mcp_conns", "1")])).unwrap();
    assert_eq!(c.conns, 3);
    assert!(events("config.raised").iter().any(|e| e.contains("asked=1") && e.contains("used=3")), "B6: the raise is said");
    let c = Config::remote(&with(&[("mcp", "service"), ("token", TOKEN), ("mcp_conns", "many")])).unwrap();
    assert_eq!(c.conns, mcp::shared::DEFAULT_CONNS);
    assert!(events("config.bad_value").iter().any(|e| e.contains("key=mcp_conns") && e.contains("many")), "B6: a value not applied is said");
    assert!(!format!("{c:?}").contains(TOKEN), "the token never shows in a debug print");
}
