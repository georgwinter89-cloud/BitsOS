//! The connection to the FRITZ!Box over TR-064 (plan/spec/tv-block.md 4.2): the description at the box's port
//! 49000 (plain HTTP, no login), `DeviceInfo:GetSecurityPort` for the HTTPS port, and every call with a login over
//! HTTPS with the box's certificate pinned (`httpc::pin`) and HTTP digest (`httpc::digest`). One request per
//! connection; every exchange ends after `EXCHANGE`.

use crate::error::BoxError;
use crate::xml;
use httpc::digest::{self, Challenge};
use httpc::{Conn, Ctl, NetError, Url, http};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const DEVICE_INFO: &str = "urn:dslforum-org:service:DeviceInfo:1";
pub const HOSTS: &str = "urn:dslforum-org:service:Hosts:1";
pub const HOST_FILTER: &str = "urn:dslforum-org:service:X_AVM-DE_HostFilter:1";
pub const LAN_SECURITY: &str = "urn:dslforum-org:service:LANConfigSecurity:1";
/// The port of the description on every FRITZ!Box (AVM's TR-064 first steps).
pub const DESC_PORT: u16 = 49000;

/// One exchange (connect, request, answer) on the LAN; the box answers in milliseconds.
const EXCHANGE: Duration = Duration::from_secs(5);
const CONNECT: Duration = Duration::from_secs(3);
/// The most an answer of the box may hold (the host list of a large home network is some 100 KB).
const BUDGET: usize = 4 << 20;

static NEVER: fn() -> bool = || false;

/// The login of the box's user for BitsOS (Einstellungen › Heimnetz › Fernseher-Sperre).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    pub user: String,
    pub password: String,
}

struct Found {
    services: Vec<(String, String)>,
    tls_port: u16,
}

struct Answer {
    status: u16,
    challenge: Option<String>,
    body: Vec<u8>,
}

/// The link to one box: where its description is, what was found there, and the last digest challenge (its nonce
/// is used again with the next count, so a call needs one request while the box keeps it).
pub struct Link {
    at: SocketAddr,
    found: Option<Found>,
    auth: Option<(Challenge, u32)>,
}

fn net(e: NetError) -> BoxError {
    match e {
        NetError::Tls(m) | NetError::Clock(m) => BoxError::Tls(m),
        NetError::Protocol(m) => BoxError::Protocol(m),
        NetError::TooBig => BoxError::Protocol("the answer is larger than 4 MB".into()),
        other => BoxError::Unreachable(other.to_string()),
    }
}

impl Link {
    pub fn new(at: SocketAddr) -> Link {
        Link { at, found: None, auth: None }
    }

    /// One request and its whole answer; `tls` for HTTPS on the box's security port.
    fn exchange(
        &self,
        url: &Url,
        tls: Option<&Arc<httpc::tls::ClientConfig>>,
        method: &str,
        target: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<Answer, NetError> {
        let ctl = Ctl { deadline: Some(Instant::now() + EXCHANGE), idle: None, budget: BUDGET, cancel: &NEVER };
        let addr = SocketAddr::new(self.at.ip(), url.port);
        let conn = Conn::open(url, &[addr], tls, CONNECT, ctl)?;
        let mut r = http::send(conn, method, url, target, headers, body)?;
        let challenge = r.header("WWW-Authenticate").map(str::to_string);
        // The box frames some answers by the close and never sends close_notify (httpc's read_all_to_close).
        Ok(Answer { status: r.status, challenge, body: r.read_all_to_close()? })
    }

    fn url(&self, https: bool, port: u16) -> Result<Url, BoxError> {
        let host = match self.at.ip() {
            std::net::IpAddr::V4(a) => a.to_string(),
            std::net::IpAddr::V6(a) => format!("[{a}]"),
        };
        Url::parse(&format!("{}://{host}:{port}/", if https { "https" } else { "http" }))
            .map_err(|e| BoxError::Protocol(format!("the box's address: {e:?}")))
    }

    /// The description and the HTTPS port, asked once and kept until a call fails to reach the box.
    fn find(&mut self) -> Result<&Found, BoxError> {
        if self.found.is_none() {
            let url = self.url(false, self.at.port())?;
            let a = self.exchange(&url, None, "GET", "/tr64desc.xml", &[], None).map_err(net)?;
            if a.status != 200 {
                return Err(BoxError::NotFritz(format!("tr64desc.xml: HTTP {}", a.status)));
            }
            let desc = String::from_utf8_lossy(&a.body);
            let services = xml::services(&desc).map_err(BoxError::NotFritz)?;
            let ctrl = control(&services, DEVICE_INFO)?;
            let body = xml::envelope(DEVICE_INFO, "GetSecurityPort", &[]);
            let a = self
                .exchange(
                    &url,
                    None,
                    "POST",
                    &ctrl,
                    &soap_headers(DEVICE_INFO, "GetSecurityPort"),
                    Some(body.as_bytes()),
                )
                .map_err(net)?;
            let out = answer(a, "GetSecurityPort")?;
            let port = arg(&out, "NewSecurityPort")?
                .parse::<u16>()
                .map_err(|e| BoxError::Protocol(format!("NewSecurityPort: {e}")))?;
            self.found = Some(Found { services, tls_port: port });
        }
        self.found.as_ref().ok_or_else(|| BoxError::Protocol("the description was not kept".into()))
    }

    /// A request with the login over HTTPS: the cached challenge answered first, a new one once more. `pin` is the
    /// box's certificate hash; None takes the certificate of this first contact and sets it.
    fn with_login(
        &mut self,
        login: &Login,
        pin: &mut Option<[u8; 32]>,
        method: &str,
        target: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<Answer, BoxError> {
        let port = self.find()?.tls_port;
        let url = self.url(true, port)?;
        let (tls, seen) = httpc::pin::config(*pin).map_err(BoxError::Tls)?;
        for fresh in [false, true] {
            let mut h = headers.to_vec();
            if let Some((c, nc)) = &mut self.auth {
                *nc += 1;
                let cn = digest::cnonce().map_err(BoxError::Protocol)?;
                h.push(("Authorization".into(), c.answer(&login.user, &login.password, method, target, *nc, &cn)));
            }
            let a = match self.exchange(&url, Some(&tls), method, target, &h, body) {
                Ok(a) => a,
                Err(e) => {
                    return Err(match (seen.get(), *pin) {
                        (Some(s), Some(p)) if s != p => BoxError::CertChanged(s),
                        _ => {
                            self.found = None;
                            net(e)
                        }
                    });
                }
            };
            if pin.is_none() {
                *pin = seen.get();
            }
            if a.status != 401 {
                return Ok(a);
            }
            let answered = self.auth.as_ref().is_some_and(|(_, nc)| *nc > 0);
            let header = a.challenge.ok_or_else(|| BoxError::Protocol("401 without a digest challenge".into()))?;
            self.auth = Some((Challenge::parse(&header).map_err(BoxError::Protocol)?, 0));
            if fresh && answered {
                self.auth = None;
                return Err(BoxError::Login);
            }
        }
        self.auth = None;
        Err(BoxError::Login)
    }

    /// `action` of `service` with its in arguments; its out arguments.
    pub fn call(
        &mut self,
        login: &Login,
        pin: &mut Option<[u8; 32]>,
        service: &str,
        action: &str,
        args: &[(&str, &str)],
    ) -> Result<Vec<(String, String)>, BoxError> {
        let target = control(&self.find()?.services, service)?;
        let body = xml::envelope(service, action, args);
        let a = self.with_login(login, pin, "POST", &target, &soap_headers(service, action), Some(body.as_bytes()))?;
        answer(a, action)
    }

    /// A file of the box over HTTPS (the host list's path from `X_AVM-DE_GetHostListPath`).
    pub fn file(&mut self, login: &Login, pin: &mut Option<[u8; 32]>, path: &str) -> Result<Vec<u8>, BoxError> {
        if !path.starts_with('/') {
            return Err(BoxError::Protocol(format!("the box named the file {path:?}, not a path on it")));
        }
        let a = self.with_login(login, pin, "GET", path, &[], None)?;
        if a.status != 200 {
            return Err(BoxError::Protocol(format!("{path}: HTTP {}", a.status)));
        }
        Ok(a.body)
    }
}

fn soap_headers(service: &str, action: &str) -> Vec<(String, String)> {
    vec![
        ("Content-Type".into(), "text/xml; charset=\"utf-8\"".into()),
        ("SOAPACTION".into(), format!("\"{service}#{action}\"")),
    ]
}

fn control(services: &[(String, String)], service: &str) -> Result<String, BoxError> {
    services
        .iter()
        .find(|(t, _)| t == service)
        .map(|(_, u)| u.clone())
        .ok_or_else(|| BoxError::NotFritz(format!("the box offers no {service}")))
}

/// An action's answer: its out arguments, or the fault it is.
fn answer(a: Answer, action: &str) -> Result<Vec<(String, String)>, BoxError> {
    let text = String::from_utf8_lossy(&a.body);
    if a.status == 200 {
        return xml::response(&text, action).map_err(BoxError::Protocol);
    }
    match xml::fault(&text) {
        Some((606, _)) => Err(BoxError::NotAllowed),
        Some((code, what)) => Err(BoxError::Fault(code, what)),
        None if a.status == 403 => Err(BoxError::NotAllowed),
        None => Err(BoxError::Protocol(format!("{action}: HTTP {}", a.status))),
    }
}

/// The out argument `name`.
pub fn arg(out: &[(String, String)], name: &str) -> Result<String, BoxError> {
    out.iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
        .ok_or_else(|| BoxError::Protocol(format!("the answer has no {name}")))
}
