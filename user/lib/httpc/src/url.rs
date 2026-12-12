//! The part of URL syntax the clients need: `http[s]://host[:port][/path][?query]`, IPv6 literals in brackets,
//! no user part (a key or token travels in a header), the fragment dropped (it never goes to a server), and
//! Location headers resolved against the page they came from. Errors are a kind each caller words itself (assist
//! in German for Georg's settings page, fetch in English for scripts).

use std::net::IpAddr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub https: bool,
    /// Without brackets for IPv6 literals (that is what the name lookup and the TLS server name want).
    pub host: String,
    pub port: u16,
    /// Path plus query, always starting with '/'.
    pub target: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlError {
    /// Neither http:// nor https:// (a Location: another scheme).
    Scheme,
    /// `user@host`.
    UserPart,
    /// An IPv6 literal whose bracket is not closed.
    Bracket,
    NoHost,
    /// Not a number from 1 to 65535.
    Port,
    /// Blanks or control characters in the host or the path.
    Blanks,
}

impl std::fmt::Display for UrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            UrlError::Scheme => "only http:// and https:// URLs",
            UrlError::UserPart => "user names in URLs are not supported",
            UrlError::Bracket => "the bracket of the IPv6 address is not closed",
            UrlError::NoHost => "no host name",
            UrlError::Port => "the port is no number from 1 to 65535",
            UrlError::Blanks => "spaces or control characters in the address (percent-encode them)",
        })
    }
}

impl std::error::Error for UrlError {}

impl Url {
    pub fn parse(s: &str) -> Result<Url, UrlError> {
        let s = s.trim();
        let (https, rest) = if let Some(r) = strip_prefix_ci(s, "https://") {
            (true, r)
        } else if let Some(r) = strip_prefix_ci(s, "http://") {
            (false, r)
        } else {
            return Err(UrlError::Scheme);
        };
        let rest = rest.split('#').next().unwrap_or("");
        let cut = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, target) = rest.split_at(cut);
        if authority.contains('@') {
            return Err(UrlError::UserPart);
        }
        let (host, port) = split_host_port(authority)?;
        if host.is_empty() {
            return Err(UrlError::NoHost);
        }
        if blanks(host) || blanks(target) {
            return Err(UrlError::Blanks);
        }
        let port = port.unwrap_or(if https { 443 } else { 80 });
        let target = if target.starts_with('/') { target.to_string() } else { format!("/{target}") };
        Ok(Url { https, host: host.to_string(), port, target })
    }

    /// The value of the Host header: the port only when it is not the scheme's default.
    pub fn host_header(&self) -> String {
        let h = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if self.port == if self.https { 443 } else { 80 } { h } else { format!("{h}:{}", self.port) }
    }

    /// For messages: the address without its path.
    pub fn origin(&self) -> String {
        format!("{}://{}", if self.https { "https" } else { "http" }, self.host_header())
    }

    /// The last path segment (for a default file name), without the query.
    pub fn file_name(&self) -> Option<&str> {
        let path = self.target.split('?').next().unwrap_or("");
        path.rsplit('/').next().filter(|n| !n.is_empty() && *n != "." && *n != "..")
    }

    /// Resolves a Location header against this URL (RFC 3986 section 5.2, the cases servers send).
    pub fn join(&self, loc: &str) -> Result<Url, UrlError> {
        let loc = loc.trim();
        if has_scheme(loc) {
            return Url::parse(loc);
        }
        let scheme = if self.https { "https:" } else { "http:" };
        // `//host/path` is a network-path reference (RFC 3986 4.2, 5.2.2): this scheme, another authority.
        if loc.starts_with("//") {
            return Url::parse(&format!("{scheme}{loc}"));
        }
        let target = if loc.starts_with('/') {
            loc.to_string()
        } else if loc.starts_with('?') {
            format!("{}{loc}", self.target.split('?').next().unwrap_or("/"))
        } else {
            let path = self.target.split('?').next().unwrap_or("/");
            let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
            format!("{dir}{loc}")
        };
        let mut u = Url::parse(&format!("{scheme}//{}{target}", self.host_header()))?;
        u.target = remove_dot_segments(&u.target);
        Ok(u)
    }
}

impl std::fmt::Display for Url {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.origin(), self.target)
    }
}

/// `scheme:` before any '/', '?' or '#' (RFC 3986 3.1): an absolute reference, whatever its scheme.
fn has_scheme(loc: &str) -> bool {
    let Some(i) = loc.find(':') else { return false };
    let scheme = &loc[..i];
    scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
}

fn blanks(s: &str) -> bool {
    s.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn strip_prefix_ci<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    (s.len() >= p.len() && s.is_char_boundary(p.len()) && s[..p.len()].eq_ignore_ascii_case(p)).then(|| &s[p.len()..])
}

fn split_host_port(a: &str) -> Result<(&str, Option<u16>), UrlError> {
    let (host, port) = if let Some(r) = a.strip_prefix('[') {
        let (h, after) = r.split_once(']').ok_or(UrlError::Bracket)?;
        (h, if after.is_empty() { None } else { Some(after.strip_prefix(':').ok_or(UrlError::Port)?) })
    } else {
        match a.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (a, None),
        }
    };
    let port = match port {
        None | Some("") => None,
        Some(p) => Some(p.parse::<u16>().ok().filter(|&p| p != 0).ok_or(UrlError::Port)?),
    };
    Ok((host, port))
}

fn remove_dot_segments(target: &str) -> String {
    let (path, query) = match target.find('?') {
        Some(i) => target.split_at(i),
        None => (target, ""),
    };
    let mut out: Vec<&str> = Vec::new();
    let segs: Vec<&str> = path.split('/').skip(1).collect();
    for (i, s) in segs.iter().enumerate() {
        let last = i + 1 == segs.len();
        match *s {
            "." => {
                if last {
                    out.push("");
                }
            }
            ".." => {
                out.pop();
                if last {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    format!("/{}{query}", out.join("/"))
}

/// An address of the home network or this machine (VP-1's private peers, and the only ones plain http may go
/// to): IPv4 private, loopback and link-local, IPv6 loopback, unique local (fc00::/7) and link-local (fe80::/10),
/// and IPv4 in IPv6. The carrier NAT range 100.64.0.0/10 is not the home network.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_private() || a.is_loopback() || a.is_link_local(),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => is_private(IpAddr::V4(v4)),
            None => a.is_loopback() || (a.segments()[0] & 0xfe00) == 0xfc00 || (a.segments()[0] & 0xffc0) == 0xfe80,
        },
    }
}

/// Percent-encodes everything outside the unreserved set, for one path segment a setting provides.
pub fn encode_segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The addresses assist's providers use parse to host, port and path, and the malformed ones are refused;
    /// without it a provider address with a port or an IPv6 literal would reach the wrong host.
    #[test]
    fn parses_what_providers_use() {
        let u = Url::parse("https://api.example.com/v1/").unwrap();
        assert_eq!((u.https, u.host.as_str(), u.port, u.target.as_str()), (true, "api.example.com", 443, "/v1/"));
        let u = Url::parse("http://192.168.100.20:8080").unwrap();
        assert_eq!((u.https, u.port, u.target.as_str(), u.host_header().as_str()), (false, 8080, "/", "192.168.100.20:8080"));
        let u = Url::parse("http://[fd00::1]:11434/v1").unwrap();
        assert_eq!((u.host.as_str(), u.port, u.host_header().as_str()), ("fd00::1", 11434, "[fd00::1]:11434"));
        for (bad, why) in [
            ("api.example.com", UrlError::Scheme),
            ("ftp://x", UrlError::Scheme),
            ("https://", UrlError::NoHost),
            ("https://u:p@x", UrlError::UserPart),
            ("http://x:0", UrlError::Port),
            ("http://x:99999", UrlError::Port),
            ("https://x y", UrlError::Blanks),
            ("http://[::1:30500/v1", UrlError::Bracket),
        ] {
            assert_eq!(Url::parse(bad), Err(why), "{bad}");
        }
    }

    /// The home network and this machine count as private, the internet and the carrier NAT range do not; without
    /// it plain http (assist) or a listener (httpd) would accept a public address.
    #[test]
    fn private_means_home_network_or_this_machine() {
        for a in ["10.0.2.2", "192.168.100.20", "172.16.0.1", "127.0.0.1", "169.254.1.1", "::1", "fd00::1", "fe80::1", "::ffff:10.0.0.1"] {
            assert!(is_private(a.parse().unwrap()), "{a}");
        }
        for a in ["8.8.8.8", "172.32.0.1", "2001:db8::1", "::ffff:8.8.8.8", "100.64.0.1"] {
            assert!(!is_private(a.parse().unwrap()), "{a}");
        }
    }

    /// A model name with a slash or a blank stays one path segment; without the encoding it would change the path.
    #[test]
    fn a_model_name_stays_one_path_segment() {
        assert_eq!(encode_segment("gemini-2.5-pro"), "gemini-2.5-pro");
        assert_eq!(encode_segment("a/b?c d"), "a%2Fb%3Fc%20d");
    }

    /// Hosts, ports, queries and IPv6 literals as fetch takes them; the fragment never reaches the server.
    #[test]
    fn parses_hosts_ports_and_targets() {
        let u = Url::parse("https://Example.org/a/b.tar.gz?x=1#frag").unwrap();
        assert_eq!((u.https, u.host.as_str(), u.port, u.target.as_str()), (true, "Example.org", 443, "/a/b.tar.gz?x=1"));
        assert_eq!(u.file_name(), Some("b.tar.gz"));
        let u = Url::parse("HTTP://10.0.2.2:28541").unwrap();
        assert_eq!((u.https, u.port, u.target.as_str(), u.host_header()), (false, 28541, "/", "10.0.2.2:28541".to_string()));
        assert_eq!(u.file_name(), None);
        let u = Url::parse("https://[::1]:8443/x").unwrap();
        assert_eq!((u.host.as_str(), u.port, u.host_header()), ("::1", 8443, "[::1]:8443".to_string()));
        assert_eq!(Url::parse("https://h?q").unwrap().target, "/?q");
        assert_eq!(Url::parse("  https://h/x  ").unwrap().to_string(), "https://h/x");
    }

    /// Every malformed URL is an error, never a request to a half-read host.
    #[test]
    fn rejects_bad_urls() {
        for s in ["ftp://x/", "https://", "https://h:0/", "https://h:99999/", "https://u@h/", "https://h/a b", "https://[::1/", "x"] {
            assert!(Url::parse(s).is_err(), "{s}");
        }
    }

    /// Locations resolve as RFC 3986 says (absolute, network-path, absolute-path, relative, query-only, dot
    /// segments); a scheme inside a query is no scheme. Without it a redirect would lead somewhere else.
    #[test]
    fn joins_locations() {
        let b = Url::parse("https://h:444/dir/sub/file?q").unwrap();
        assert_eq!(b.join("http://o/x").unwrap(), Url::parse("http://o/x").unwrap());
        assert_eq!(b.join("//o2/y").unwrap(), Url::parse("https://o2/y").unwrap());
        assert_eq!(b.join("/abs").unwrap().target, "/abs");
        assert_eq!(b.join("other").unwrap().target, "/dir/sub/other");
        assert_eq!(b.join("../up/x").unwrap().target, "/dir/up/x");
        assert_eq!(b.join("../../../../x").unwrap().target, "/x");
        assert_eq!(b.join("?z").unwrap().target, "/dir/sub/file?z");
        assert_eq!(b.join("other").unwrap().port, 444);
        assert_eq!(b.join("ftp://x/"), Err(UrlError::Scheme));
        assert_eq!(b.join("/weiter?zu=https://x.y").unwrap().to_string(), "https://h:444/weiter?zu=https://x.y");
    }
}
