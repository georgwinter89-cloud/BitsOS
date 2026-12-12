//! A fake FRITZ!Box for fritzd's tests and the scenario (fritzd's examples/fakebox.rs runs it as a program): the description and
//! GetSecurityPort on a plain port, the TR-064 actions fritzd uses behind HTTPS with the box's own certificate
//! (swappable, like a box that made a new one) and HTTP digest (MD5, qop=auth, checked here with its own formula),
//! the host list file, and a switch that takes the box off the network and back. Every action it serves is a line
//! in `calls` (and in the log file, when one is given).

#![forbid(unsafe_code)]

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Dev {
    pub name: String,
    pub mac: String,
    pub ip: String,
    pub active: bool,
    pub disallow: bool,
}

#[derive(Debug)]
pub struct BoxState {
    pub user: String,
    pub pass: String,
    pub devs: Vec<Dev>,
    /// The box answers a change but keeps the old value (a read back must notice).
    pub ignore_changes: bool,
    /// The user has the right "FRITZ!Box Einstellungen".
    pub admin: bool,
    pub calls: Vec<String>,
    pub refused_logins: u32,
    /// Connections accepted on either port (R9: none before fritz.user is set).
    pub conns: u32,
    nonces: Vec<String>,
    /// Nonces given so far: each new one differs from every earlier, also after `expire_nonces`.
    issued: u64,
}

impl BoxState {
    pub fn new(user: &str, pass: &str, devs: Vec<Dev>) -> BoxState {
        BoxState {
            user: user.into(),
            pass: pass.into(),
            devs,
            ignore_changes: false,
            admin: true,
            calls: Vec::new(),
            refused_logins: 0,
            conns: 0,
            nonces: Vec::new(),
            issued: 0,
        }
    }
}

#[derive(Debug)]
struct Cert(Mutex<Arc<CertifiedKey>>);

impl ResolvesServerCert for Cert {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.lock().unwrap().clone())
    }
}

/// A self-signed certificate like a FRITZ!Box makes (P-256, CN fritz.box) as (cert PEM, key PEM), made with the
/// openssl command line in `dir` as `name`.pem and `name`.key. No openssl is a failure with its reason, never a skip.
pub fn self_signed(dir: &Path, name: &str) -> (Vec<u8>, Vec<u8>) {
    let (key, cert) = (format!("{name}.key"), format!("{name}.pem"));
    let out = Command::new("openssl")
        .current_dir(dir)
        .args([
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-nodes",
            "-keyout",
            &key,
            "-out",
            &cert,
            "-days",
            "3650",
            "-subj",
            "/CN=fritz.box",
            "-addext",
            "subjectAltName=DNS:fritz.box",
        ])
        .output()
        .unwrap_or_else(|e| panic!("the fake box's certificate needs the openssl command line: {e}"));
    assert!(out.status.success(), "openssl: {}", String::from_utf8_lossy(&out.stderr));
    (std::fs::read(dir.join(cert)).unwrap(), std::fs::read(dir.join(key)).unwrap())
}

pub fn certified(cert_pem: &[u8], key_pem: &[u8]) -> Arc<CertifiedKey> {
    let p = rustls::crypto::ring::default_provider();
    let chain: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(cert_pem).collect::<Result<_, _>>().unwrap();
    let key = p.key_provider.load_private_key(PrivateKeyDer::from_pem_slice(key_pem).unwrap()).unwrap();
    Arc::new(CertifiedKey::new(chain, key))
}

pub struct FakeBox {
    pub http: SocketAddr,
    pub st: Arc<Mutex<BoxState>>,
    cert: Arc<Cert>,
    tls: Arc<ServerConfig>,
    sh: Arc<Shared>,
    up: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// The stop of the HTTPS listener alone (`move_https` ends it and starts another).
    https_stop: Mutex<Arc<AtomicBool>>,
}

impl Drop for FakeBox {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

struct Shared {
    st: Arc<Mutex<BoxState>>,
    /// What GetSecurityPort answers: the HTTPS listener's port.
    https_port: AtomicU16,
    log: Option<std::path::PathBuf>,
}

impl FakeBox {
    /// Listens on `http` and `https` (port 0: any) with the certificate `cert_pem`/`key_pem`.
    pub fn start(
        http: &str,
        https: &str,
        cert_pem: &[u8],
        key_pem: &[u8],
        st: BoxState,
        log: Option<std::path::PathBuf>,
    ) -> FakeBox {
        let lh = TcpListener::bind(http).unwrap();
        let ls = TcpListener::bind(https).unwrap();
        let (ha, sa) = (lh.local_addr().unwrap(), ls.local_addr().unwrap());
        let st = Arc::new(Mutex::new(st));
        let cert = Arc::new(Cert(Mutex::new(certified(cert_pem, key_pem))));
        let cfg = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_cert_resolver(cert.clone()),
        );
        let up = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let https_stop = Arc::new(AtomicBool::new(false));
        let sh = Arc::new(Shared { st: st.clone(), https_port: AtomicU16::new(sa.port()), log });
        for (l, tls, own) in [(lh, None, None), (ls, Some(cfg.clone()), Some(https_stop.clone()))] {
            let (up, stop, sh) = (up.clone(), stop.clone(), sh.clone());
            std::thread::spawn(move || accept_loop(l, tls, &up, &stop, own.as_deref(), &sh));
        }
        FakeBox { http: ha, st, cert, tls: cfg, sh, up, stop, https_stop: Mutex::new(https_stop) }
    }

    /// The box restarts its HTTPS on another port: the old one refuses connections, GetSecurityPort names the new.
    pub fn move_https(&self) {
        let mut own = self.https_stop.lock().unwrap();
        own.store(true, Ordering::SeqCst);
        let ip = self.http.ip();
        let l = TcpListener::bind((ip, 0)).unwrap();
        self.sh.https_port.store(l.local_addr().unwrap().port(), Ordering::SeqCst);
        *own = Arc::new(AtomicBool::new(false));
        let (tls, up, stop, mine, sh) =
            (self.tls.clone(), self.up.clone(), self.stop.clone(), own.clone(), self.sh.clone());
        std::thread::spawn(move || accept_loop(l, Some(tls), &up, &stop, Some(&mine), &sh));
        // The old listener closes within its poll; a test acts after this returns.
        std::thread::sleep(Duration::from_millis(100));
    }

    /// The box forgets every nonce it gave (as a real box does after a while): an answer to one is refused with a
    /// new challenge.
    pub fn expire_nonces(&self) {
        self.st.lock().unwrap().nonces.clear();
    }

    /// The box makes a new certificate.
    pub fn set_cert(&self, cert_pem: &[u8], key_pem: &[u8]) {
        *self.cert.0.lock().unwrap() = certified(cert_pem, key_pem);
    }

    /// Off the network (connections refused) or back on the same ports.
    pub fn set_up(&self, up: bool) {
        self.up.store(up, Ordering::SeqCst);
        // The listeners notice within their poll; a test acts after this returns.
        std::thread::sleep(Duration::from_millis(100));
    }

    pub fn calls(&self) -> Vec<String> {
        self.st.lock().unwrap().calls.clone()
    }

    pub fn dev(&self, mac: &str) -> Dev {
        self.st.lock().unwrap().devs.iter().find(|d| d.mac == mac).unwrap().clone()
    }
}

fn accept_loop(
    mut l: TcpListener,
    tls: Option<Arc<ServerConfig>>,
    up: &AtomicBool,
    stop: &AtomicBool,
    own: Option<&AtomicBool>,
    sh: &Arc<Shared>,
) {
    let at = l.local_addr().unwrap();
    l.set_nonblocking(true).unwrap();
    let done = || stop.load(Ordering::SeqCst) || own.is_some_and(|o| o.load(Ordering::SeqCst));
    while !done() {
        if !up.load(Ordering::SeqCst) {
            drop(l);
            while !up.load(Ordering::SeqCst) && !done() {
                std::thread::sleep(Duration::from_millis(10));
            }
            l = loop {
                match TcpListener::bind(at) {
                    Ok(l) => break l,
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            };
            l.set_nonblocking(true).unwrap();
            continue;
        }
        match l.accept() {
            Ok((s, _)) => {
                sh.st.lock().unwrap().conns += 1;
                let (tls, sh) = (tls.clone(), sh.clone());
                std::thread::spawn(move || serve(s, tls, &sh));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

struct Req {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// An in argument of the SOAP body.
    fn arg(&self, name: &str) -> String {
        let (open, close) = (format!("<{name}>"), format!("</{name}>"));
        self.body
            .split_once(&open)
            .and_then(|(_, r)| r.split_once(&close))
            .map(|(v, _)| v.to_string())
            .unwrap_or_default()
    }
}

fn read_req(s: &mut dyn Read) -> Option<Req> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).ok()? == 0 {
            return None;
        }
        head.push(b[0]);
    }
    let text = String::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_string(), first.next()?.to_string());
    let headers: Vec<(String, String)> =
        lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
    let len = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, v)| v.parse().unwrap_or(0));
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).ok()?;
    Some(Req { method, target, headers, body: String::from_utf8_lossy(&body).into_owned() })
}

fn serve(tcp: TcpStream, tls: Option<Arc<ServerConfig>>, sh: &Shared) {
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    match tls {
        None => {
            let mut s = tcp;
            if let Some(r) = read_req(&mut s) {
                let a = plain(&r, sh);
                // A client that left needs no answer.
                if s.write_all(&a).is_err() {}
            }
        }
        Some(cfg) => {
            let mut s = StreamOwned::new(ServerConnection::new(cfg).unwrap(), tcp);
            // A client that refused the certificate ends the handshake here.
            let Some(r) = read_req(&mut s) else { return };
            let a = secure(&r, sh);
            // Like Georg's FRITZ!Box 7590 (measured 10.12.): it never sends close_notify, it just closes.
            if s.write_all(&a).is_ok() && s.flush().is_err() {}
        }
    }
}

fn http(status: &str, extra: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}", body.len()).into_bytes()
}

const DESC: &str = "<?xml version=\"1.0\"?><root xmlns=\"urn:dslforum-org:device-1-0\"><device><deviceType>urn:dslforum-org:device:InternetGatewayDevice:1</deviceType><serviceList>\
<service><serviceType>urn:dslforum-org:service:DeviceInfo:1</serviceType><controlURL>/upnp/control/deviceinfo</controlURL></service>\
<service><serviceType>urn:dslforum-org:service:Hosts:1</serviceType><controlURL>/upnp/control/hosts</controlURL></service>\
<service><serviceType>urn:dslforum-org:service:X_AVM-DE_HostFilter:1</serviceType><controlURL>/upnp/control/x_hostfilter</controlURL></service>\
<service><serviceType>urn:dslforum-org:service:LANConfigSecurity:1</serviceType><controlURL>/upnp/control/lanconfigsecurity</controlURL></service>\
</serviceList></device></root>";

fn action(r: &Req) -> String {
    r.header("SOAPACTION")
        .and_then(|a| a.trim_matches('"').split_once('#'))
        .map(|(_, a)| a.to_string())
        .unwrap_or_default()
}

fn ok(action: &str, out: &[(&str, String)]) -> Vec<u8> {
    let args: String = out.iter().map(|(k, v)| format!("<{k}>{v}</{k}>")).collect();
    http(
        "200 OK",
        "",
        &format!(
            "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><u:{action}Response xmlns:u=\"x\">{args}</u:{action}Response></s:Body></s:Envelope>"
        ),
    )
}

fn fault(code: u32, what: &str) -> Vec<u8> {
    http(
        "500 Internal Server Error",
        "",
        &format!(
            "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail><UPnPError xmlns=\"urn:dslforum-org:control-1-0\"><errorCode>{code}</errorCode><errorDescription>{what}</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>"
        ),
    )
}

fn plain(r: &Req, sh: &Shared) -> Vec<u8> {
    match (r.method.as_str(), r.target.as_str()) {
        ("GET", "/tr64desc.xml") => http("200 OK", "", DESC),
        ("POST", "/upnp/control/deviceinfo") if action(r) == "GetSecurityPort" => {
            ok("GetSecurityPort", &[("NewSecurityPort", sh.https_port.load(Ordering::SeqCst).to_string())])
        }
        _ => http("401 Unauthorized", "", ""),
    }
}

fn md5(s: &str) -> String {
    use md5::Digest;
    md5::Md5::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// `key="value"` of an Authorization header.
fn auth_param(h: &str, key: &str) -> String {
    let pat = format!("{key}=");
    h.split(", ")
        .find_map(|p| p.trim_start_matches("Digest ").strip_prefix(&pat))
        .unwrap_or_default()
        .trim_matches('"')
        .to_string()
}

fn challenge(st: &mut BoxState) -> Vec<u8> {
    st.issued += 1;
    let n = format!("{:016X}", 0x2F0E_0A1C_0000_0000u64 + st.issued);
    st.nonces.push(n.clone());
    http(
        "401 Unauthorized",
        &format!("WWW-Authenticate: Digest realm=\"F!Box SOAP-Auth\", nonce=\"{n}\", algorithm=MD5, qop=\"auth\"\r\n"),
        "",
    )
}

/// Whether the request carries a right digest answer for one of this box's nonces.
fn authorized(r: &Req, st: &BoxState) -> bool {
    let Some(h) = r.header("Authorization") else { return false };
    let p = |k| auth_param(h, k);
    if p("username") != st.user
        || p("realm") != "F!Box SOAP-Auth"
        || !st.nonces.contains(&p("nonce"))
        || p("uri") != r.target
        || p("qop") != "auth"
    {
        return false;
    }
    let ha1 = md5(&format!("{}:F!Box SOAP-Auth:{}", st.user, st.pass));
    let ha2 = md5(&format!("{}:{}", r.method, r.target));
    p("response") == md5(&format!("{ha1}:{}:{}:{}:auth:{ha2}", p("nonce"), p("nc"), p("cnonce")))
}

fn hostlist(devs: &[Dev]) -> String {
    let items: String = devs.iter().enumerate().map(|(i, d)| format!("<Item><Index>{}</Index><IPAddress>{}</IPAddress><MACAddress>{}</MACAddress><Active>{}</Active><HostName>{}</HostName></Item>", i + 1, d.ip, d.mac, u8::from(d.active), d.name)).collect();
    format!("<?xml version=\"1.0\"?><List>{items}</List>")
}

fn secure(r: &Req, sh: &Shared) -> Vec<u8> {
    let mut st = sh.st.lock().unwrap();
    if r.method == "GET" && r.target == "/devicehostlist.lua?sid=f00d" {
        // Framed by the close, without Content-Length, as the real box sends it (measured 10.12.).
        return format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/xml; charset=utf-8\r\n\r\n{}",
            hostlist(&st.devs)
        )
        .into_bytes();
    }
    if !authorized(r, &st) {
        if r.header("Authorization").is_some() {
            st.refused_logins += 1;
        }
        return challenge(&mut st);
    }
    let a = action(r);
    let line = match a.as_str() {
        "GetSpecificHostEntry" => format!("{a} {}", r.arg("NewMACAddress")),
        "GetWANAccessByIP" => format!("{a} {}", r.arg("NewIPv4Address")),
        "DisallowWANAccessByIP" => format!("{a} {} {}", r.arg("NewIPv4Address"), r.arg("NewDisallow")),
        _ => a.clone(),
    };
    st.calls.push(line.clone());
    if let Some(p) = &sh.log {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap();
        writeln!(f, "{line}").unwrap();
    }
    match a.as_str() {
        "GetSpecificHostEntry" => match st.devs.iter().find(|d| d.mac == r.arg("NewMACAddress")) {
            Some(d) => ok(
                &a,
                &[
                    ("NewIPAddress", d.ip.clone()),
                    ("NewAddressSource", "DHCP".into()),
                    ("NewLeaseTimeRemaining", "0".into()),
                    ("NewInterfaceType", "802.11".into()),
                    ("NewActive", u8::from(d.active).to_string()),
                    ("NewHostName", d.name.clone()),
                ],
            ),
            None => fault(714, "NoSuchEntryInArray"),
        },
        "GetWANAccessByIP" => match st.devs.iter().find(|d| !d.ip.is_empty() && d.ip == r.arg("NewIPv4Address")) {
            Some(d) => ok(
                &a,
                &[
                    ("NewDisallow", u8::from(d.disallow).to_string()),
                    ("NewWANAccess", if d.disallow { "denied" } else { "granted" }.into()),
                ],
            ),
            None => fault(714, "NoSuchEntryInArray"),
        },
        "DisallowWANAccessByIP" if !st.admin => fault(606, "Action Not Authorized"),
        "DisallowWANAccessByIP" => {
            let (ip, v) = (r.arg("NewIPv4Address"), r.arg("NewDisallow") == "1");
            let keep = st.ignore_changes;
            match st.devs.iter_mut().find(|d| d.ip == ip) {
                Some(d) => {
                    if !keep {
                        d.disallow = v;
                    }
                    ok(&a, &[])
                }
                None => fault(714, "NoSuchEntryInArray"),
            }
        }
        "X_AVM-DE_GetHostListPath" => ok(&a, &[("NewX_AVM-DE_HostListPath", "/devicehostlist.lua?sid=f00d".into())]),
        "GetInfo" => ok(&a, &[("NewModelName", "FRITZ!Box 7590".into()), ("NewSoftwareVersion", "154.08.20".into())]),
        "X_AVM-DE_GetCurrentUser" => {
            let access = if st.admin { "readwrite" } else { "read" };
            let rights = format!(
                "&lt;rights&gt;&lt;path&gt;BoxAdmin&lt;/path&gt;&lt;access&gt;{access}&lt;/access&gt;&lt;path&gt;Phone&lt;/path&gt;&lt;access&gt;readwrite&lt;/access&gt;&lt;/rights&gt;"
            );
            ok(&a, &[("NewX_AVM-DE_CurrentUsername", st.user.clone()), ("NewX_AVM-DE_CurrentUserRights", rights)])
        }
        _ => fault(401, "Invalid Action"),
    }
}
