//! Standard base64 (RFC 4648 with padding) for data that comes from programs as text (DevTools screenshots) and,
//! FP-1, for a program window's picture bytes (progwin), both ways.

/// The encoder is mcpreg's, the one assist sends pictures with (wave 68 had built a second one here).
pub fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    mcpreg::base64_into(data, &mut out);
    out
}

/// The decoder is mcpreg's too, the one assist reads a program's pictures with.
pub fn decode(s: &str) -> Result<Vec<u8>, String> {
    mcpreg::base64_decode(s)
}

#[cfg(test)]
mod tests {
    #[test]
    fn known_values() {
        assert_eq!(super::decode("").unwrap(), b"");
        assert_eq!(super::decode("Zg==").unwrap(), b"f");
        assert_eq!(super::decode("Zm8=").unwrap(), b"fo");
        assert_eq!(super::decode("Zm9vYmFy").unwrap(), b"foobar");
        assert_eq!(super::decode("iVBORw0KGgo=").unwrap(), b"\x89PNG\r\n\x1a\n");
        assert!(super::decode("Zm9v!").is_err());
        assert!(super::decode("Z").is_err());
        assert!(super::decode("Zg==Zg").is_err());
    }

    /// Encode writes RFC 4648's padded form, and decode reads every length back unchanged.
    #[test]
    fn encode_is_decodes_inverse() {
        assert_eq!(super::encode(b""), "");
        assert_eq!(super::encode(b"f"), "Zg==");
        assert_eq!(super::encode(b"fo"), "Zm8=");
        assert_eq!(super::encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(super::encode(b"\x89PNG\r\n\x1a\n"), "iVBORw0KGgo=");
        let all: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        for n in 0..all.len() {
            assert_eq!(super::decode(&super::encode(&all[..n])).unwrap(), &all[..n], "{n}");
        }
    }
}
