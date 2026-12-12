//! Strings made by libxcrypt 4.5.2 on CachyOS (crypt_gensalt("$y$", count, bytes) and crypt), so BitsOS's hashes
//! are the ones Arch's /etc/shadow holds.

use yescrypt::{Bad, crypt, hash, verify};

const VECTORS: &[(&[u8], &str)] = &[
    (b"", "$y$j9T$.2U.1EE/4Q.07ck0AoU1D.$SmJZIbjHRp4Z4W4wxy1fs7FwUQaU7p33Xm6oOyuYI22"),
    (b"Georg", "$y$j9T$k2XAnEHBqQ1Ct2aMXFKNa/$8T/6ZPzmP6YqHRdz2WrbCOG7iIFddSihPkfr.2gsn8D"),
    ("geheim passwort ä".as_bytes(), "$y$j9T$zzzzzzzzzzzzzzzzzzzzz1$6Z3iGet6bWoPi8p2DnnKYvIrJdqgMomGEQ9sLv7mGKD"),
    (&[b'x'; 100], "$y$j9T$n34PoBLMgFrQVl4Rn34Po/$2.QmMDn25QARgBv86uaV66q2PV9TpNZ/YzaHUtYw1B6"),
    // cost 1 (N = 1024, r = 8): no pre-hash; cost 7 (N = 65536... r = 32) is left out for its 256 MiB.
    (b"low", "$y$j75$V7qMYJaNbVKOeh4PhtqPk/$uDse5bunyQ07ckEfFP0nE3CV0d.dKGkdbPzHamKcZe."),
    (b"pw", "$y$j9T$$35/RtcSpQnsp9pKBilplwTCR/Z6e.uNV.3aZKZzHYd6"),
    (b"pw", "$y$j9T$..$yX2pru4WdkLjzf8h8t0wHE1QZMS82STty/SKjrNleI2"),
];

/// yescrypt's hashes equal libxcrypt's for the same password and setting.
#[test]
fn matches_libxcrypt() {
    for (pw, want) in VECTORS {
        assert_eq!(crypt(pw, want).as_deref(), Ok(*want), "password {pw:?}");
        assert_eq!(verify(pw, want), Ok(true));
    }
}

/// A new hash uses libxcrypt's default yescrypt setting.
#[test]
fn hash_is_the_default_setting() {
    let salt: [u8; 16] = core::array::from_fn(|i| i as u8);
    assert_eq!(hash(b"", &salt).as_deref(), Ok(VECTORS[0].1));
    let salt = *b"0123456789abcdef";
    assert_eq!(hash(b"Georg", &salt).as_deref(), Ok(VECTORS[1].1));
}

/// A wrong password or a cut hash string never verifies.
#[test]
fn wrong_passwords_and_cut_strings() {
    let good = VECTORS[1].1;
    assert_eq!(verify(b"georg", good), Ok(false));
    assert_eq!(verify(b"Georg ", good), Ok(false));
    assert_eq!(verify(b"Georg", &good[..good.len() - 1]), Ok(false));
    assert_eq!(verify(b"Georg", "$y$j9T$k2XAnEHBqQ1Ct2aMXFKNa/"), Err(Bad::Form));
    assert_eq!(verify(b"Georg", "$y$j9T$k2XAnEHBqQ1Ct2aMXFKNa/$"), Err(Bad::Form));
}

/// Other schemes and bad salts are refused.
#[test]
fn other_schemes_and_bad_salts_are_refused() {
    for s in ["$6$salt$hash", "!", "*", "", "$y$", "$y$j9T", "$y$j9T$abc$x", "$y$j9T$a$x", "$y$j9T$/$x", "$y$~9T$..$x"] {
        assert!(verify(b"pw", s).is_err(), "{s:?} counted as a hash");
    }
    // classic scrypt (flavour 0) is not offered for passwords
    assert!(matches!(crypt(b"pw", "$y$.9T$..$"), Err(Bad::Refused(_))));
}
