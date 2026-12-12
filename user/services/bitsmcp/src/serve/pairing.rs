//! MC-10's one-time pairing over plain HTTP (`bitsos/pair`, host/mcp/pair.mjs): what it checks, Georg's yes at the
//! keyboard, and the write that turns plain HTTP off.

use super::{Conn, PAIR_METHOD, Stream};
use mcp_wire::{Json, b64};

/// A pairing that passed its checks.
pub(super) struct Pairing {
    id: Json,
    der: Vec<u8>,
    fp: String,
    name: String,
}

/// True when `body` is a `bitsos/pair` request (the pairing needs no gate session; a body that is not JSON is
/// not one).
pub(super) fn is_pairing(body: &[u8]) -> bool {
    std::str::from_utf8(body).ok().and_then(|t| Json::parse(t).ok()).is_some_and(|j| j.get("method").and_then(Json::as_str) == Some(PAIR_METHOD))
}

impl Conn {
    /// `bitsos/pair` (one JSON-RPC request, the token already passed): everything the one-time pairing checks
    /// before it may ask or write (TLS this start, a usable certificate, the expected server key). Err: the
    /// JSON-RPC reply that refuses it.
    pub(super) fn pairing_check(&self, body: &[u8]) -> Result<Pairing, String> {
        let j = std::str::from_utf8(body).ok().and_then(|t| Json::parse(t).ok()).unwrap_or(Json::Null);
        let id = j.get("id").cloned().unwrap_or(Json::Null);
        let params = j.get("params");
        let der = params.and_then(|p| p.get("certificate")).and_then(Json::as_str).and_then(b64::decode);
        // `expect`: the fingerprint the host was told (the console line); a different key pairs nothing.
        let expect = params.and_then(|p| p.get("expect")).and_then(Json::as_str);
        let t = &self.svc.tls;
        let checked = match (&self.s, der) {
            (Stream::Tls { .. }, _) => Err((-32000, crate::tls::Refused::Closed.text())),
            (_, None) => Err((-32602, String::from("params.certificate must be the client's DER certificate in base64"))),
            (_, Some(_)) if expect.is_some_and(|e| !e.eq_ignore_ascii_case(&t.fingerprint())) => {
                Err((-32000, format!("the service's key is sha256 {}, not the expected {}; not paired", t.fingerprint(), expect.unwrap_or(""))))
            }
            (_, Some(d)) => t.usable(&d).map(|()| d).map_err(|r| (-32000, r.text())),
        };
        match checked {
            Ok(der) => Ok(Pairing { id, fp: crate::cert::fingerprint(&der), name: mcp_wire::access::common_name(&der).unwrap_or_default(), der }),
            Err((code, msg)) => Err(self.pairing_refused(id, code, &msg)),
        }
    }

    /// MC-10: Georg's yes at the keyboard for this pairing (the installer's `pair_client`).
    pub(super) fn pairing_asked(&self, lease: &mut crate::link::Lease<'_>, p: &Pairing) -> Result<(), String> {
        use mcp_wire::gate::{Request, decode_result, encode_install};
        let args = Json::obj(vec![("fingerprint", Json::str(&p.fp)), ("name", Json::str(&p.name))]);
        let r = Request { tool: String::from(mcp_wire::access::PAIR_CLIENT), args, timeout_ms: mcp_wire::installer::DECISION_WAIT_MS, peer: self.peer.clone(), client: String::new() };
        crate::log::info(&format!("pairing {} ({}) from {}: asking at the keyboard (mcp=service)", mcp_wire::access::fp_short(&p.fp), p.name, self.peer));
        let why = match lease.command(&encode_install(&r)).map(|t| decode_result(&t)) {
            Ok(Some(Ok(Ok(_)))) => return Ok(()),
            Ok(Some(Ok(Err(e)))) => format!("{e:?}"),
            Ok(_) => String::from("the kernel's answer was not understood"),
            Err(errno) => format!("nobody can confirm it: no installer runs (errno {errno}); a pairing needs Georg's yes at the keyboard"),
        };
        Err(self.pairing_refused(p.id.clone(), -32000, &format!("not paired: {why}")))
    }

    /// The pairing itself: written to the stick, plain HTTP off from now.
    pub(super) fn pairing_done(&self, p: Pairing) -> String {
        let t = &self.svc.tls;
        match t.pair(&p.der) {
            Ok(client) => {
                crate::log::info(&format!("paired the client {client} from {} (the one-time pairing; plain HTTP is off from now)", self.peer));
                let mut c = String::new();
                b64::encode_into(t.cert(), &mut c);
                let result = Json::obj(vec![("paired", Json::Str(client)), ("server_certificate", Json::Str(c)), ("server_fingerprint", Json::Str(t.fingerprint()))]);
                Json::obj(vec![("jsonrpc", Json::str("2.0")), ("id", p.id), ("result", result)]).to_string()
            }
            Err(r) => self.pairing_refused(p.id, -32000, &r.text()),
        }
    }

    fn pairing_refused(&self, id: Json, code: i64, msg: &str) -> String {
        crate::log::warn(&format!("pairing from {} refused: {msg}", self.peer));
        let e = Json::obj(vec![("code", Json::Num(code as f64)), ("message", Json::str(msg))]);
        Json::obj(vec![("jsonrpc", Json::str("2.0")), ("id", id), ("error", e)]).to_string()
    }
}
