//! The actions fritzd uses (plan/spec/tv-block.md 4.2), on one `Link` with one login and the pin: the TV by its
//! MAC, its internet access read and set (and read back), the device list, and what the settings page's status
//! line names.

use crate::error::BoxError;
use crate::tr64::{DEVICE_INFO, HOST_FILTER, HOSTS, LAN_SECURITY, Link, Login, arg};
use crate::xml::{self, Host};

/// One conversation: the link, the login and the pinned certificate (set on first contact).
pub struct Fritz<'a> {
    pub link: &'a mut Link,
    pub login: &'a Login,
    pub pin: &'a mut Option<[u8; 32]>,
}

impl Fritz<'_> {
    fn call(&mut self, service: &str, action: &str, args: &[(&str, &str)]) -> Result<Vec<(String, String)>, BoxError> {
        self.link.call(self.login, self.pin, service, action, args)
    }

    /// The device with `mac` as the box knows it now: its current IPv4 address (none: `ip` None), online or not.
    pub fn tv(&mut self, mac: &str) -> Result<Host, BoxError> {
        let out = match self.call(HOSTS, "GetSpecificHostEntry", &[("NewMACAddress", mac)]) {
            Err(BoxError::Fault(714, _)) => return Err(BoxError::UnknownTv),
            r => r?,
        };
        let ip = arg(&out, "NewIPAddress")?;
        Ok(Host {
            name: arg(&out, "NewHostName")?,
            mac: mac.to_ascii_uppercase(),
            ip: Some(ip).filter(|s| !s.is_empty()),
            online: arg(&out, "NewActive")? == "1",
        })
    }

    /// Whether the internet is blocked for `ip` (the truth for the bar).
    pub fn blocked(&mut self, ip: &str) -> Result<bool, BoxError> {
        let out = self.call(HOST_FILTER, "GetWANAccessByIP", &[("NewIPv4Address", ip)])?;
        match arg(&out, "NewDisallow")?.as_str() {
            "1" => Ok(true),
            "0" => Ok(false),
            v => Err(BoxError::Protocol(format!("NewDisallow is {v:?}"))),
        }
    }

    /// Blocks or frees `ip` and reads it back; only the read value counts.
    pub fn set_blocked(&mut self, ip: &str, block: bool) -> Result<(), BoxError> {
        self.call(
            HOST_FILTER,
            "DisallowWANAccessByIP",
            &[("NewIPv4Address", ip), ("NewDisallow", if block { "1" } else { "0" })],
        )?;
        if self.blocked(ip)? != block {
            return Err(BoxError::NotTaken);
        }
        Ok(())
    }

    /// The box's device list.
    pub fn hosts(&mut self) -> Result<Vec<Host>, BoxError> {
        let out = self.call(HOSTS, "X_AVM-DE_GetHostListPath", &[])?;
        let path = arg(&out, "NewX_AVM-DE_HostListPath")?;
        let body = self.link.file(self.login, self.pin, &path)?;
        xml::hosts(&String::from_utf8_lossy(&body)).map_err(BoxError::Protocol)
    }

    /// (model, FRITZ!OS version, whether the user may change the box's settings).
    pub fn probe(&mut self) -> Result<(String, String, bool), BoxError> {
        let info = self.call(DEVICE_INFO, "GetInfo", &[])?;
        let user = self.call(LAN_SECURITY, "X_AVM-DE_GetCurrentUser", &[])?;
        let may = xml::may_change(&arg(&user, "NewX_AVM-DE_CurrentUserRights")?).map_err(BoxError::Protocol)?;
        Ok((arg(&info, "NewModelName")?, arg(&info, "NewSoftwareVersion")?, may))
    }
}
