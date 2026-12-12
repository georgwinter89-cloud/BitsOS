use super::*;
use alloc::vec::Vec;

/// A certificate's shape with `n` as its serial (no real signature: the shape is what the kernel checks).
fn shaped(n: u8) -> Vec<u8> {
    let tbs = element(0x30, &[&element(0x02, &[&[n]])]);
    let alg = element(0x30, &[&element(0x06, &[&[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]])]);
    element(0x30, &[&tbs, &alg, &element(0x03, &[&[0, 1, 2, 3]])])
}

/// Every length form `element` writes (short, one to three length bytes) reads back whole through `tlv`, and `tlv`
/// refuses more than four length bytes and the indefinite form.
#[test]
fn lengths_round_trip() {
    for len in [0usize, 2, 127, 128, 200, 300, 70_000] {
        let e = element(0x04, &[&alloc::vec![7u8; len]]);
        let (tag, body, rest) = tlv(&e).unwrap();
        assert_eq!((tag, body.len(), rest.len()), (0x04, len, 0));
    }
    assert!(tlv(&[0x04, 0x85, 0, 0, 0, 0, 1]).is_none(), "more than four length bytes");
    assert!(tlv(&[0x04, 0x80]).is_none(), "indefinite length");
}

/// `element` writes each length in its minimal DER form (X.690 8.1.3): one byte below 128, else 0x81 or 0x82 and
/// the bytes, as webpki and OpenSSL want them in a certificate.
#[test]
fn lengths_are_written_minimal() {
    assert_eq!(element(0x04, &[&[1, 2]]), [0x04, 2, 1, 2]);
    assert_eq!(&element(0x04, &[&[0; 127]])[..2], [0x04, 127]);
    assert_eq!(&element(0x04, &[&[0; 200]])[..3], [0x04, 0x81, 200]);
    assert_eq!(&element(0x04, &[&[0; 300]])[..4], [0x04, 0x82, 1, 44]);
}

/// A certificate cut at any length, one with bytes after it and plain junk are no certificate: the kernel's report
/// never shows the key of a `server.crt` still being written.
#[test]
fn a_certificate_cut_short_is_no_certificate() {
    let c = shaped(1);
    let p = certificate(&c).unwrap();
    assert_eq!(p.sig, [0, 1, 2, 3]);
    assert_eq!(tlv(p.tbs).unwrap().0, 0x30, "the signed part whole");
    for cut in 0..c.len() {
        assert!(certificate(&c[..cut]).is_none(), "cut at {cut}");
    }
    let mut longer = c.clone();
    longer.push(0);
    assert!(certificate(&longer).is_none(), "something after the certificate");
    assert!(certificate(b"no certificate").is_none());
}

/// The files of bitsmcp's own tests (user/services/bitsmcp/src/keys.rs): a half-written first pairing, junk, the
/// same desk twice and a copy of the service's own certificate count as one paired desk.
#[test]
fn the_kernel_counts_paired_desks_by_bitsmcps_rule() {
    let (server, desk, other) = (shaped(1), shaped(2), shaped(3));
    let half = alloc::vec![0x30, 0x82, 0x01];
    let junk = b"no certificate".to_vec();
    assert_eq!(shaped_clients(alloc::vec![half.clone()], &server), 0, "a half-written first.der: nobody paired");
    assert_eq!(shaped_clients(alloc::vec![junk.clone(), server.clone()], &server), 0);
    let all = alloc::vec![half, desk.clone(), junk, desk.clone(), server.clone()];
    assert_eq!(shaped_clients(all, &server), 1);
    assert_eq!(shaped_clients(alloc::vec![desk.clone(), other], &server), 2);
    assert_eq!(paired_clients(alloc::vec![&desk[..], &server[..], &desk[..]], &server), [&desk[..]]);
}

/// Whatever the random bytes, the serial is a positive INTEGER of 16 bytes (top bit clear, first byte not zero),
/// the signer signs exactly the body the certificate carries, and its signature is the BIT STRING after the
/// algorithm. A negative or padded serial is refused by webpki, a mismatched body by every phone.
#[test]
fn a_written_certificate_has_a_positive_serial_and_the_signed_body() {
    for random in [[0xff; 16], [0; 16]] {
        let mut signed = Vec::new();
        let c = ecdsa_certificate(random, &[&name("a"), &spki_p256(&[4, 1, 2])], |tbs| -> Result<Vec<u8>, ()> {
            signed = tbs.to_vec();
            Ok(alloc::vec![9, 9])
        })
        .unwrap();
        let p = certificate(&c).unwrap();
        assert_eq!(p.tbs, &signed[..]);
        assert_eq!(p.sig, [0, 9, 9]);
        let (_, body, _) = tlv(p.tbs).unwrap();
        let (_, _, after_version) = tlv(body).unwrap();
        let (tag, serial, _) = tlv(after_version).unwrap();
        assert_eq!((tag, serial.len()), (0x02, 16));
        assert!(serial[0] & 0x80 == 0 && serial[0] != 0, "{serial:?}");
    }
    assert_eq!(ecdsa_certificate([1; 16], &[], |_| Err("no key")), Err("no key"));
}
