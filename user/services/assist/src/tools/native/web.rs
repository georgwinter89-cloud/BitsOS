//! `web_holen`: one web page as plain text. GET over the same connection code the providers use (TLS with the
//! system's certificates), redirects on the same host followed a few times, the page's markup taken out, the
//! answer capped. A redirect to another host or from https to plain http is not followed (RV-14, RV-17): the
//! answer names where it leads, and fetching that address is a new call, asked for as the first one was.

use super::{OUT_MAX, cap};
use crate::json::Json;
use httpc::{CONNECT, Conn, Ctl, Url, http};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(30);
const REDIRECTS: usize = 5;
/// The most bytes of a page read.
const PAGE_MAX: usize = 8 << 20;

/// The address of a page: `Url` keeps its path and query and drops the fragment.
fn page(address: &str) -> Result<Url, String> {
    Url::parse(address).map_err(|e| format!("{address}: {e}"))
}

fn decode(entity: &str) -> Option<char> {
    Some(match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" | "#39" => '\'',
        "nbsp" => ' ',
        e if e.starts_with("#x") => char::from_u32(u32::from_str_radix(&e[2..], 16).ok()?)?,
        e if e.starts_with('#') => char::from_u32(e[1..].parse().ok()?)?,
        _ => return None,
    })
}

/// A page's text: scripts and styles go, tags become breaks where they end a block, entities are read, blank
/// runs shrink.
pub fn text_of_html(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::new();
    let mut i = 0;
    let b = html.as_bytes();
    while i < b.len() {
        if b[i] == b'<' {
            let rest = &lower[i..];
            for skip in ["script", "style", "noscript", "svg"] {
                if rest.starts_with(&format!("<{skip}")) {
                    let close = format!("</{skip}");
                    i = rest.find(&close).map_or(b.len(), |e| i + e + close.len());
                    break;
                }
            }
            let end = lower[i.min(b.len())..].find('>').map_or(b.len(), |e| i + e + 1);
            let tag = &lower[i.min(b.len())..end.min(b.len())];
            if ["<br", "<p", "</p", "<div", "</div", "<li", "<tr", "<h1", "<h2", "<h3", "<h4", "</h", "<table", "</table"].iter().any(|t| tag.starts_with(t)) {
                out.push('\n');
            }
            i = end;
            continue;
        }
        if b[i] == b'&'
            && let Some(semi) = html[i..].find(';').filter(|s| *s <= 10)
            && let Some(c) = decode(&html[i + 1..i + semi])
        {
            out.push(c);
            i += semi + 1;
            continue;
        }
        let c = html[i..].chars().next().unwrap_or(' ');
        out.push(c);
        i += c.len_utf8();
    }
    let mut clean = String::new();
    for line in out.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.is_empty() {
            if !clean.ends_with("\n\n") && !clean.is_empty() {
                clean.push('\n');
            }
            continue;
        }
        clean.push_str(&words.join(" "));
        clean.push('\n');
    }
    clean.trim().to_string()
}

/// Why a redirect from `from` to `to` is not followed inside one call: another host (its name, case aside: a
/// port or http to https on the same host stays), or from https to plain http, which would send what follows
/// unencrypted (fetch refuses it outright, user/tools/fetch).
fn leaves(from: &Url, to: &Url) -> Option<&'static str> {
    if !from.host.eq_ignore_ascii_case(&to.host) {
        Some("to another host")
    } else if from.https && !to.https {
        Some("from https to plain http")
    } else {
        None
    }
}

pub fn fetch(args: &Json, stop: &dyn Fn() -> bool) -> Result<String, String> {
    let mut address = args.str("url").unwrap_or("").trim().to_string();
    let mut url = page(&address)?;
    let budget = crate::limits::budget().min(PAGE_MAX);
    let deadline = Instant::now() + WAIT;
    for _ in 0..=REDIRECTS {
        let ctl = Ctl { deadline: Some(deadline), idle: None, budget, cancel: stop };
        let addrs = httpc::resolve(&url, CONNECT, &ctl).map_err(|e| format!("{address}: {e:?}"))?;
        let tls = if url.https { Some(httpc::tls::system().map_err(|e| format!("{address}: {e}"))?) } else { None };
        let c = Conn::open(&url, &addrs, tls.as_ref(), CONNECT, ctl).map_err(|e| format!("{address}: {e:?}"))?;
        if let Some(why) = c.nodelay_failed() {
            crate::report::failed("web_holen.nodelay_failed", &url.origin(), why);
        }
        let headers = vec![("User-Agent".to_string(), "BitsOS-assist".to_string()), ("Accept".to_string(), "text/html, text/plain, application/json, */*".to_string())];
        let mut resp = http::get(c, &url, &url.target, &headers).map_err(|e| format!("{address}: {e:?}"))?;
        if (300..400).contains(&resp.status)
            && let Some(loc) = resp.header("location")
        {
            let to = url.join(loc).map_err(|e| format!("{address}: a redirect to {loc:?}: {e}"))?;
            if let Some(why) = leaves(&url, &to) {
                return Ok(format!(
                    "HTTP {} from {address}: a redirect {why}, to {to}; not followed. Fetching that address is a new web_holen call, asked for like this one.",
                    resp.status
                ));
            }
            address = to.to_string();
            url = to;
            continue;
        }
        let ctype = resp.header("content-type").unwrap_or("").to_ascii_lowercase();
        let body = resp.read_all().map_err(|e| format!("{address}: {e:?}"))?;
        let text = String::from_utf8_lossy(&body);
        let shown = if ctype.contains("html") || text.trim_start().starts_with('<') { text_of_html(&text) } else { text.into_owned() };
        if !ctype.is_empty() && !(ctype.starts_with("text/") || ctype.contains("json") || ctype.contains("xml") || ctype.contains("javascript")) {
            return Ok(format!("HTTP {} from {address}: {ctype}, {} bytes; not a text page", resp.status, body.len()));
        }
        return Ok(format!("HTTP {} from {address}\n\n{}", resp.status, cap(&shown, OUT_MAX)));
    }
    Err(format!("more than {REDIRECTS} redirects, the last to {address}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(from: &str, location: &str) -> String {
        page(from).unwrap().join(location).unwrap().to_string()
    }

    #[test]
    fn addresses_redirects_and_markup() {
        let u = page("https://example.org/suche?q=Georg#oben").unwrap();
        assert_eq!((u.host.as_str(), u.port, u.target.as_str()), ("example.org", 443, "/suche?q=Georg"));
        let u = page("http://localhost:8080").unwrap();
        assert_eq!((u.port, u.target.as_str()), (8080, "/"));
        assert!(page("ftp://x").is_err() && page("https://a.b/x y").is_err());
        assert_eq!(joined("https://a.b/c/d", "/e"), "https://a.b/e");
        assert_eq!(joined("https://a.b/c/d", "e"), "https://a.b/c/e");
        assert_eq!(joined("https://a.b", "e"), "https://a.b/e");
        assert_eq!(joined("https://a.b/c", "http://x.y/z"), "http://x.y/z");
        assert_eq!(joined("https://a.b/c", "/weiter?zu=https://x.y"), "https://a.b/weiter?zu=https://x.y");
        assert_eq!(joined("https://a.b/c", "//x.y/z"), "https://x.y/z");
        assert_eq!(joined("http://a.b:8080/c", "//a.b:9090/z?q"), "http://a.b:9090/z?q");
        let html = "<html><head><style>p{x:y}</style><script>alert(1)</script></head><body><h1>Titel</h1><p>Erste &amp; zweite&#33;</p><p>Gr&uuml;&szlig;e</p></body></html>";
        assert_eq!(text_of_html(html), "Titel\n\nErste & zweite!\n\nGr&uuml;&szlig;e");
    }

    #[test]
    fn a_page_from_a_local_server() {
        let page = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 27\r\n\r\n<p>Hallo</p><p>Georg</p>   ";
        let (port, rx) = server(|_| vec!["HTTP/1.1 302 Found\r\nLocation: /seite\r\nContent-Length: 0\r\n\r\n".to_string(), page.to_string()]);
        let r = fetch(&crate::json::parse(&format!(r#"{{"url":"http://127.0.0.1:{port}/"}}"#)).unwrap(), &|| false).unwrap();
        assert_eq!(r, format!("HTTP 200 from http://127.0.0.1:{port}/seite\n\nHallo\n\nGeorg"));
        assert_eq!((rx.recv().unwrap(), rx.recv().unwrap()), ("GET / HTTP/1.1".to_string(), "GET /seite HTTP/1.1".to_string()));
    }

    /// RV-14 and RV-17: a redirect is followed only on the same host and never from https to plain http; a port
    /// or http to https on the same host stays, the host's case does not count.
    #[test]
    fn which_redirects_are_followed() {
        let u = |a: &str| page(a).unwrap();
        assert_eq!(leaves(&u("http://127.0.0.1:8080/a"), &u("http://127.0.0.1:8080/b")), None);
        assert_eq!(leaves(&u("http://example.org/a"), &u("https://example.org/b")), None);
        assert_eq!(leaves(&u("https://example.org/a"), &u("https://EXAMPLE.org:8443/")), None);
        assert_eq!(leaves(&u("https://example.org/"), &u("http://example.org/")), Some("from https to plain http"));
        assert_eq!(leaves(&u("https://example.org/"), &u("https://example.net/")), Some("to another host"));
        assert_eq!(leaves(&u("http://127.0.0.1/"), &u("http://localhost/")), Some("to another host"));
        assert_eq!(leaves(&u("https://a.example.org/"), &u("http://b.example.org/")), Some("to another host"));
    }

    /// One local server: answers each connection with the next of `answers`, and gives back the request lines.
    fn server(answers: impl FnOnce(u16) -> Vec<String>) -> (u16, std::sync::mpsc::Receiver<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let answers = answers(port);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (s, answer) in l.incoming().zip(answers) {
                let mut s = s.unwrap();
                let mut buf = [0u8; 2048];
                let n = std::io::Read::read(&mut s, &mut buf).unwrap();
                tx.send(String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string()).unwrap();
                std::io::Write::write_all(&mut s, answer.as_bytes()).unwrap();
            }
        });
        (port, rx)
    }

    /// A redirect to another host name (localhost after 127.0.0.1) is not followed: no second request comes, and
    /// the answer names the address and that fetching it is a new call.
    #[test]
    fn a_redirect_to_another_host_is_answered_not_followed() {
        let (port, rx) = server(|port| vec![format!("HTTP/1.1 302 Found\r\nLocation: http://localhost:{port}/anders\r\nContent-Length: 0\r\n\r\n")]);
        let r = fetch(&crate::json::parse(&format!(r#"{{"url":"http://127.0.0.1:{port}/"}}"#)).unwrap(), &|| false).unwrap();
        assert_eq!(rx.recv().unwrap(), "GET / HTTP/1.1");
        assert!(r.contains("to another host") && r.contains(&format!("http://localhost:{port}/anders")) && r.contains("new web_holen call"), "{r}");
        assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "no second request reached the server");
    }

    /// A location `//host/x` names another host (RFC 3986 5.2.2, as curl and browsers read it): not followed, and the
    /// answer names http://evil.example/x.
    #[test]
    fn a_protocol_relative_location_names_another_host() {
        let first = String::from("HTTP/1.1 301 Moved\r\nLocation: //evil.example/x\r\nContent-Length: 0\r\n\r\n");
        let (port, rx) = server(|_| vec![first, String::from("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nda")]);
        let r = fetch(&crate::json::parse(&format!(r#"{{"url":"http://127.0.0.1:{port}/a"}}"#)).unwrap(), &|| false).unwrap();
        assert_eq!(rx.recv().unwrap(), "GET /a HTTP/1.1");
        assert!(r.contains("to another host") && r.contains("to http://evil.example/x;") && r.contains("new web_holen call"), "{r}");
        assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "no second request reached the server");
    }
}
