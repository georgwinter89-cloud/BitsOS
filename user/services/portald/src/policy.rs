//! The session bus's policy (busd's engine): any program of the person may connect, call anyone and hear
//! anything, nothing may be owned but the portal's name. busd cannot tell portald from a program (one uid, one
//! gid), so the name is portald's because portald owns it before the bus can be reached (`bus::Own`) and never lets
//! it be replaced; the bus ends with portald, so nobody takes the name over.

use busd::config::Config;
use busd::policy::{Ids, Policy};

/// The portal's well-known name.
pub const NAME: &str = "org.freedesktop.portal.Desktop";

/// Later rules outrank earlier ones in one context (busd's rank): the allow of the name beats the deny of all.
const XML: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <deny own="*"/>
    <allow own="org.freedesktop.portal.Desktop"/>
  </policy>
</busconfig>
"#;

/// The policy for a bus that runs as `uid`: its clients may connect, those of any other user may not (busd's
/// default for a user no rule names).
pub fn for_uid(uid: u32) -> Result<Policy, String> {
    let config = Config::parse(XML).map_err(|e| format!("the bus's policy: {e}"))?;
    Ok(Policy::new(&config, &Ids::parse("", ""), uid))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bus lets only its own user connect (not another user, not root) and nobody own a name but the portal's.
    #[test]
    fn only_the_person_connects_and_only_the_portal_name_is_owned() {
        let p = for_uid(1000).unwrap();
        assert!(p.may_connect(1000, &[1000]));
        assert!(!p.may_connect(1001, &[1001]), "another user");
        assert!(!p.may_connect(0, &[0]), "not even root: the bus is the person's");
        let peer = p.for_peer(1000, &[1000]);
        assert!(peer.may_own(NAME));
        for other in ["org.mpris.MediaPlayer2.brave", "org.freedesktop.portal.Desktop2", "org.kde.StatusNotifierWatcher", "org.a11y.Bus"] {
            assert!(!peer.may_own(other), "{other} may not be owned");
        }
    }
}
