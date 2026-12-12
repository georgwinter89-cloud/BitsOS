//! DER as far as the pinned certificates need it on both sides (RFC 5280 4.1): bitsmcp writes and checks them
//! (it checks fully with webpki), the kernel reads a client certificate's name for the dialog (`access`) and, for
//! the Gaming-PC's report, counts the paired desks in bitsmcp's key folder and tells a whole certificate from one
//! still being written. The kernel has no webpki: where bitsmcp asks webpki, the kernel asks `certificate` (the
//! outer shape only), so a file shaped like a certificate that webpki refuses counts for the kernel alone. The
//! writing parts (`name`, `spki_p256`, `ecdsa_certificate`) serve every P-256 certificate a program makes.

use alloc::vec;
use alloc::vec::Vec;

/// The largest certificate taken from the key folder: a pinned self-signed P-256 certificate is about 350 bytes;
/// the cap keeps a hostile pairing request from being kept on the stick and in memory for good.
pub const CERT_MAX: usize = 16 * 1024;

/// id-ecPublicKey, prime256v1, ecdsa-with-SHA256 and commonName (the OIDs' DER contents): what a P-256
/// certificate signed with SHA-256 names.
pub const OID_EC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
pub const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
pub const OID_ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
pub const OID_CN: &[u8] = &[0x55, 0x04, 0x03];

/// One DER element: tag, definite length, contents.
pub fn element(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = vec![tag];
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let skip = bytes.iter().take_while(|&&b| b == 0).count();
        out.push(0x80 | (bytes.len() - skip) as u8);
        out.extend_from_slice(&bytes[skip..]);
    }
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

/// One DER element at the start of `b`: (tag, contents, what follows). Definite lengths up to 4 bytes only.
pub fn tlv(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let tag = *b.first()?;
    let first = *b.get(1)?;
    let (len, head) = if first < 0x80 {
        (first as usize, 2)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 {
            return None;
        }
        let mut l = 0usize;
        for i in 0..n {
            l = (l << 8) | *b.get(2 + i)? as usize;
        }
        (l, 2 + n)
    };
    let end = head.checked_add(len)?;
    Some((tag, b.get(head..end)?, b.get(end..)?))
}

/// A name of one common name (RFC 5280 4.1.2.4), as issuer or subject.
pub fn name(cn: &str) -> Vec<u8> {
    let atv = element(0x30, &[&element(0x06, &[OID_CN]), &element(0x0c, &[cn.as_bytes()])]);
    element(0x30, &[&element(0x31, &[&atv])])
}

/// A P-256 public key (the uncompressed point) as SubjectPublicKeyInfo (RFC 5480 2).
pub fn spki_p256(public: &[u8]) -> Vec<u8> {
    let alg = element(0x30, &[&element(0x06, &[OID_EC_KEY]), &element(0x06, &[OID_P256])]);
    element(0x30, &[&alg, &element(0x03, &[&[0], public])])
}

/// A version 3 certificate signed with ECDSA SHA-256 (RFC 5280 4.1). `serial` is 16 random bytes, `rest` the
/// body's fields after version, serial and algorithm (issuer, validity, subject, key, the extensions if any), and
/// `sign` gives the signer's ASN.1 signature of the body it is handed.
pub fn ecdsa_certificate<E>(mut serial: [u8; 16], rest: &[&[u8]], sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>) -> Result<Vec<u8>, E> {
    // Positive and minimal: the top bit clear, the first byte not zero.
    serial[0] = (serial[0] & 0x7f) | 0x01;
    let alg = element(0x30, &[&element(0x06, &[OID_ECDSA_SHA256])]);
    let version = element(0xa0, &[&element(0x02, &[&[2]])]);
    let serial = element(0x02, &[&serial]);
    let mut parts: Vec<&[u8]> = vec![&version, &serial, &alg];
    parts.extend_from_slice(rest);
    let tbs = element(0x30, &parts);
    let sig = sign(&tbs)?;
    Ok(element(0x30, &[&tbs, &alg, &element(0x03, &[&[0], &sig])]))
}

/// A certificate's three parts.
pub struct Parts<'a> {
    /// The signed part, the whole element (what the signature covers).
    pub tbs: &'a [u8],
    /// The signature algorithm's contents (its OID first).
    pub alg: &'a [u8],
    /// The signature's BIT STRING contents (unused-bits byte first).
    pub sig: &'a [u8],
}

/// `der` split into its parts when it is shaped like a certificate: one SEQUENCE spanning all of `der`, holding a
/// SEQUENCE (the signed part), a SEQUENCE (the algorithm) and a BIT STRING (the signature), nothing after. A file
/// cut short while it is written fails here.
pub fn certificate(der: &[u8]) -> Option<Parts<'_>> {
    let (0x30, body, []) = tlv(der)? else { return None };
    let (0x30, _, rest) = tlv(body)? else { return None };
    let tbs = &body[..body.len() - rest.len()];
    let (0x30, alg, rest) = tlv(rest)? else { return None };
    let (0x03, sig, []) = tlv(rest)? else { return None };
    Some(Parts { tbs, alg, sig })
}

/// bitsmcp's paired clients among the certificates `found` in `paired\*.der` (in the folder's order): each once,
/// never the service's own certificate `server`.
pub fn paired_clients<T: AsRef<[u8]>>(found: Vec<T>, server: &[u8]) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for c in found {
        if c.as_ref() != server && !out.iter().any(|o| o.as_ref() == c.as_ref()) {
            out.push(c);
        }
    }
    out
}

/// The kernel's count of bitsmcp's paired clients from the contents of `paired\*.der`: the files shaped like a
/// certificate, by bitsmcp's rule (a half-written `first.der`, a file of junk, a copy and the service's own
/// certificate do not count).
pub fn shaped_clients(files: Vec<Vec<u8>>, server: &[u8]) -> usize {
    paired_clients(files.into_iter().filter(|d| certificate(d).is_some()).collect(), server).len()
}

#[cfg(test)]
mod tests;
