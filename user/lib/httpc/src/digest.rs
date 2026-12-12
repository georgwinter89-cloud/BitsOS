//! HTTP digest authentication (RFC 7616 with MD5, the form of RFC 2617): the server's challenge from a 401's
//! `WWW-Authenticate: Digest ...`, and the `Authorization` value that answers it for one request. MD5 and qop=auth
//! only (the FRITZ!Box's TR-064 login, plan/spec/tv-block.md 4.2); a challenge that asks for anything else is an
//! error, never answered in a weaker form. A challenge without qop is answered in RFC 2069's form, which RFC 7616
//! still describes.

use md5::{Digest, Md5};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Challenge {
    pub realm: String,
    pub nonce: String,
    pub opaque: Option<String>,
    /// The server offered qop=auth (else the RFC 2069 form).
    pub qop_auth: bool,
}

/// `key=value` and `key="quoted value"` pairs separated by commas, as RFC 7235 writes auth-params.
fn params(s: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    loop {
        while i < b.len() && (b[i] == b' ' || b[i] == b'\t' || b[i] == b',') {
            i += 1;
        }
        if i == b.len() {
            return Ok(out);
        }
        let start = i;
        while i < b.len() && b[i] != b'=' {
            i += 1;
        }
        let key = s[start..i].trim().to_ascii_lowercase();
        if i == b.len() || key.is_empty() {
            return Err(format!("a digest parameter without a value: {:?}", &s[start..]));
        }
        i += 1;
        while i < b.len() && b[i] == b' ' {
            i += 1;
        }
        let mut val = String::new();
        if i < b.len() && b[i] == b'"' {
            i += 1;
            loop {
                match b.get(i) {
                    None => return Err(format!("the digest parameter {key} has no closing quote")),
                    Some(b'"') => break,
                    // Whole characters, also after a backslash: a quoted value may hold UTF-8 (a realm in German),
                    // and an index inside a character would end the parse in a panic on the network's input.
                    Some(b'\\') if i + 1 < b.len() => {
                        let c = s[i + 1..].chars().next().ok_or("cut in a character")?;
                        val.push(c);
                        i += 1 + c.len_utf8();
                    }
                    Some(_) => {
                        let c = s[i..].chars().next().ok_or("cut in a character")?;
                        val.push(c);
                        i += c.len_utf8();
                    }
                }
            }
            i += 1;
        } else {
            let start = i;
            while i < b.len() && b[i] != b',' {
                i += 1;
            }
            val = s[start..i].trim().to_string();
        }
        out.push((key, val));
    }
}

impl Challenge {
    /// The challenge of a `WWW-Authenticate` value. Err for another scheme, another algorithm than MD5, a qop
    /// without `auth`, or no realm or nonce.
    pub fn parse(header: &str) -> Result<Challenge, String> {
        let h = header.trim();
        let (scheme, rest) = h.split_once(' ').unwrap_or((h, ""));
        if !scheme.eq_ignore_ascii_case("digest") {
            return Err(format!("the server asks for {scheme} authentication, not digest"));
        }
        let p = params(rest)?;
        let get = |k: &str| p.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        if let Some(a) = get("algorithm")
            && !a.eq_ignore_ascii_case("md5")
        {
            return Err(format!("the server asks for the digest algorithm {a}; only MD5 is answered"));
        }
        let qop_auth = match get("qop") {
            None => false,
            Some(q) if q.split(',').any(|o| o.trim().eq_ignore_ascii_case("auth")) => true,
            Some(q) => return Err(format!("the server asks for qop {q}; only auth is answered")),
        };
        let realm = get("realm").ok_or("the digest challenge has no realm")?;
        let nonce = get("nonce").ok_or("the digest challenge has no nonce")?;
        Ok(Challenge { realm, nonce, opaque: get("opaque"), qop_auth })
    }

    /// The `Authorization` value for `method` on `uri` (the request target as sent), the `nc`-th use of this
    /// nonce, with the client nonce `cnonce`.
    pub fn answer(&self, user: &str, password: &str, method: &str, uri: &str, nc: u32, cnonce: &str) -> String {
        let ha1 = md5_hex(&format!("{user}:{}:{password}", self.realm));
        let ha2 = md5_hex(&format!("{method}:{uri}"));
        let nc = format!("{nc:08x}");
        let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let mut v = format!("Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", algorithm=MD5", quote(user), quote(&self.realm), quote(&self.nonce), quote(uri));
        if self.qop_auth {
            let response = md5_hex(&format!("{ha1}:{}:{nc}:{cnonce}:auth:{ha2}", self.nonce));
            v.push_str(&format!(", qop=auth, nc={nc}, cnonce=\"{}\", response=\"{response}\"", quote(cnonce)));
        } else {
            let response = md5_hex(&format!("{ha1}:{}:{ha2}", self.nonce));
            v.push_str(&format!(", response=\"{response}\""));
        }
        if let Some(o) = &self.opaque {
            v.push_str(&format!(", opaque=\"{}\"", quote(o)));
        }
        v
    }
}

fn md5_hex(s: &str) -> String {
    Md5::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// A fresh client nonce: 16 random bytes from the system's source, as hex.
pub fn cnonce() -> Result<String, String> {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut b).map_err(|_| "no random bytes from the system".to_string())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worked example of RFC 2617 section 3.5 gives this response; a wrong HA1, HA2 or field order would not.
    #[test]
    fn the_rfc_example_gives_its_response() {
        let c = Challenge::parse(r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#).unwrap();
        assert!(c.qop_auth);
        let a = c.answer("Mufasa", "Circle Of Life", "GET", "/dir/index.html", 1, "0a4f113b");
        assert!(a.contains(r#"response="6629fae49393a05397450978507c4ef1""#), "{a}");
        assert!(a.contains("nc=00000001") && a.contains(r#"cnonce="0a4f113b""#) && a.contains(r#"opaque="5ccc069c403ebaf9f0171e9517f40e41""#), "{a}");
        assert!(a.starts_with(r#"Digest username="Mufasa", realm="testrealm@host.com""#), "{a}");
    }

    /// The FRITZ!Box's form parses (unquoted algorithm, quoted qop); without qop the RFC 2069 response is used
    /// (RFC 2617 3.2.2.1: MD5(HA1:nonce:HA2), no nc or cnonce sent).
    #[test]
    fn the_boxs_challenge_and_the_form_without_qop() {
        let c = Challenge::parse(r#"Digest realm="F!Box SOAP-Auth", nonce="2F0E0A1CB41B87E8", algorithm=MD5, qop="auth""#).unwrap();
        assert_eq!(c, Challenge { realm: "F!Box SOAP-Auth".into(), nonce: "2F0E0A1CB41B87E8".into(), opaque: None, qop_auth: true });
        let old = Challenge::parse(r#"digest realm="r", nonce="n""#).unwrap();
        let a = old.answer("u", "p", "POST", "/x", 1, "c");
        let ha1 = md5_hex("u:r:p");
        let ha2 = md5_hex("POST:/x");
        assert!(a.ends_with(&format!(r#"response="{}""#, md5_hex(&format!("{ha1}:n:{ha2}")))), "{a}");
        assert!(!a.contains("nc=") && !a.contains("cnonce"), "{a}");
    }

    /// What is not answered: another scheme, another algorithm, a qop without auth, a missing nonce or realm, a
    /// quote that never closes. Answering them in a weaker form would hand the password's hash to a stranger.
    #[test]
    fn what_is_not_answered() {
        for (h, says) in [
            ("Basic realm=\"x\"", "Basic"),
            ("Digest realm=\"r\", nonce=\"n\", algorithm=SHA-256", "SHA-256"),
            ("Digest realm=\"r\", nonce=\"n\", qop=\"auth-int\"", "auth-int"),
            ("Digest realm=\"r\"", "nonce"),
            ("Digest nonce=\"n\"", "realm"),
            ("Digest nonce=\"n\", realm=\"r", "quote"),
        ] {
            let e = Challenge::parse(h).unwrap_err();
            assert!(e.contains(says), "{h}: {e}");
        }
    }

    /// A backslash before a character beyond ASCII keeps the whole character; taking one byte of it would cut the
    /// character and panic on the next step, so any device at the gateway's port could end fritzd with one 401.
    #[test]
    fn an_escaped_character_beyond_ascii_is_kept_whole() {
        let c = Challenge::parse("Digest realm=\"x\\äy\", nonce=\"n\\\"\\€\"").unwrap();
        assert_eq!((c.realm.as_str(), c.nonce.as_str()), ("xäy", "n\"€"));
    }

    /// A quote or backslash in the user name is escaped, so it cannot end the field and add another.
    #[test]
    fn a_quote_in_the_user_name_stays_inside_its_field() {
        let c = Challenge::parse(r#"Digest realm="r", nonce="n", qop=auth"#).unwrap();
        let a = c.answer("a\"b\\", "p", "GET", "/", 1, "c");
        assert!(a.starts_with(r#"Digest username="a\"b\\", realm="r""#), "{a}");
        assert_eq!(cnonce().unwrap().len(), 32);
        assert_ne!(cnonce().unwrap(), cnonce().unwrap());
    }
}
