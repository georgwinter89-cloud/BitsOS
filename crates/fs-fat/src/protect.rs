//! The boot stick's rules (R8b), enforced here and not by callers (V2-PLAN §7, V2-LANES FS-7):
//! - writes only below `\BITSOS2\`; the root, `\EFI\` and everything else outside is read-only (EROFS);
//! - `\BITSOS2\STICK.ID` is never written, renamed, removed or created (EPERM);
//! - `\BITSOS2\SYS\` (the system generations and their NEW/TRY/OK/PIN markers) only through the narrow API of
//!   `sysapi` (RB-6, install); any other change there is EPERM;
//! - `\BITSOS2\CRASH\` (CRASHDISK: the panic record's slots, whose disk blocks the panic path writes without the
//!   file system) only through `crash_area` under the same grant: a program moving or freeing those clusters
//!   would have the next panic write into another file;
//! - `\BITSOS2\CONFIG.TXT` may be written, but no write may add or change a line of the keys only Georg sets
//!   (`wlan`, `nvme_write`, `stick_write`, `usb_msd_write`; R8a/R8d; the same rule as MC's file tools);
//! - a name matches a protected one by its long name (case-insensitive, trailing dots ignored) **or** its 8.3
//!   alias, so a Windows alias like `SYS` or a crafted entry cannot reach around a rule (V1 `fs/filealias.asm`).

use alloc::string::String;
use alloc::vec::Vec;
use uapi::errno::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// The volume's root directory.
    Root,
    /// Anything outside `\BITSOS2\` (`\EFI\` included).
    Outside,
    /// `\BITSOS2\` itself.
    Bitsos2,
    StickId,
    Config,
    /// `\BITSOS2\SYS\` and everything below it.
    Sys,
    /// `\BITSOS2\CRASH\` and everything below it (CRASHDISK): changed only under the SYS grant, shown root's.
    Crash,
    /// Everything else below `\BITSOS2\`.
    Free,
    /// `\BITSOS2\home\` and everything below it: written like `Free`, but owned by the desktop user 1000:1000
    /// with 0700/0600 (YT-2: Brave's tar profile, bitscomp's session).
    Home,
    /// `\BITSOS2\mcp\` and everything below it (INT-W17, MC-8b CR 3): written like `Free`, but shown root's
    /// with 0700/0600, so only root reads the MCP service's TLS key, its pairings and the installer's grants.
    /// `\BITSOS2\settings\` too (INT-CL3T, CL-S CR 1): settingsd's files hold the AI providers' keys in clear.
    /// `\BITSOS2\data.img` too (GP-START): all of /data, and unwritten clusters of the stick's past.
    /// `\BITSOS2\UPDATE\` too (UPDATE): where the update service looks for versions (SOURCE.TXT, a test CA).
    /// `\BITSOS2\auth\` too (STB): the sudo password's hash (bitsinstall `auth`), readable by root only.
    Private,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Root => "root",
            Class::Outside => "outside BITSOS2",
            Class::Bitsos2 => "BITSOS2",
            Class::StickId => "STICK.ID",
            Class::Config => "CONFIG.TXT",
            Class::Sys => "SYS",
            Class::Crash => "CRASH",
            Class::Free => "BITSOS2 file",
            Class::Home => "home",
            Class::Private => "root only",
        }
    }
}

/// Whether a component (shown name, 8.3 alias key) is the protected name `p` (upper case).
pub fn is(name: &[u8], alias: &[u8], p: &[u8]) -> bool {
    crate::name::fold(name) == p || alias == p
}

/// GP-START: `\BITSOS2\data.img` (and `data.img.new` while it is made) holds all of /data, and clusters fs-ext4 left
/// unwritten show what the stick held there before: root's alone, like `mcp\` (the long name only: the image is
/// only ever made by that name).
fn data_image(name: &[u8]) -> bool {
    matches!(crate::name::fold(name).as_slice(), b"DATA.IMG" | b"DATA.IMG.NEW")
}

/// The class of a child of a directory of class `parent`, named `name` with alias key `alias`.
pub fn child_class(parent: Class, name: &[u8], alias: &[u8]) -> Class {
    match parent {
        Class::Root => {
            if is(name, alias, b"BITSOS2") {
                Class::Bitsos2
            } else {
                Class::Outside
            }
        }
        Class::Bitsos2 => {
            if is(name, alias, b"STICK.ID") {
                Class::StickId
            } else if is(name, alias, b"SYS") {
                Class::Sys
            } else if is(name, alias, b"CRASH") {
                Class::Crash
            } else if is(name, alias, b"HOME") {
                Class::Home
            } else if is(name, alias, b"MCP") || is(name, alias, b"SETTINGS") || is(name, alias, b"UPDATE") || is(name, alias, b"AUTH") || data_image(name) {
                Class::Private
            } else if is(name, alias, b"CONFIG.TXT") {
                Class::Config
            } else {
                Class::Free
            }
        }
        Class::Sys => Class::Sys,
        Class::Crash => Class::Crash,
        Class::Home => Class::Home,
        Class::Private => Class::Private,
        Class::Outside => Class::Outside,
        // Below a file nothing exists; below CONFIG.TXT or STICK.ID as a directory (a stick made elsewhere):
        // treat the subtree like its top.
        c => c,
    }
}

/// The questions the volume asks before a change.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// The volume may be written at all (the identified stick, mounted read-write).
    pub rw: bool,
    /// The stick rules apply (false only for a plain volume in tests).
    pub stick: bool,
    /// The caller holds the SYS grant (`sysapi`).
    pub sys: bool,
}

impl Rules {
    fn base(&self) -> Result<(), i64> {
        if self.rw { Ok(()) } else { Err(EROFS) }
    }
    /// Creating a child of class `child` in a directory of class `dir`.
    pub fn create(&self, dir: Class, child: Class) -> Result<(), i64> {
        self.base()?;
        if !self.stick {
            return Ok(());
        }
        match (dir, child) {
            (Class::Root | Class::Outside, _) => Err(EROFS),
            (_, Class::StickId) => Err(EPERM),
            (Class::Sys | Class::Crash, _) | (_, Class::Sys | Class::Crash) => self.sys_ok(),
            _ => Ok(()),
        }
    }
    /// Removing (or renaming away) a node of class `c`.
    pub fn remove(&self, c: Class) -> Result<(), i64> {
        self.base()?;
        if !self.stick {
            return Ok(());
        }
        match c {
            Class::Root | Class::Outside | Class::Bitsos2 => Err(EROFS),
            Class::StickId => Err(EPERM),
            Class::Sys | Class::Crash => self.sys_ok(),
            Class::Config | Class::Free | Class::Home | Class::Private => Ok(()),
        }
    }
    /// Changing the content (or size, or time) of a node of class `c`.
    pub fn write(&self, c: Class) -> Result<(), i64> {
        self.base()?;
        if !self.stick {
            return Ok(());
        }
        match c {
            Class::Root | Class::Outside | Class::Bitsos2 => Err(EROFS),
            Class::StickId => Err(EPERM),
            Class::Sys | Class::Crash => self.sys_ok(),
            Class::Config | Class::Free | Class::Home | Class::Private => Ok(()),
        }
    }
    /// The write-back of content `write` admitted earlier (it runs on the flusher's thread, which never holds
    /// the SYS grant): as `write`, except that SYS content passes. A SYS file's pages get dirty only through
    /// `write_at`/`truncate` under the grant, since opening one for writing (and so a writable shared mapping)
    /// is refused without it.
    pub fn writeback(&self, c: Class) -> Result<(), i64> {
        match c {
            Class::Sys | Class::Crash => Rules { sys: true, ..*self }.write(c),
            _ => self.write(c),
        }
    }
    fn sys_ok(&self) -> Result<(), i64> {
        if self.sys { Ok(()) } else { Err(EPERM) }
    }
}

/// Keys only Georg's own edit may add or change (R8a; MC's GUARDED_KEYS). `wlan` is free since 21.10. (R8d).
/// MC-10 (Georg 27.10.): `mcp` (who serves MCP) and `mcp_confirmer` (`test` lets a program answer the
/// installer's dialogs) too.
/// NV-2p (Georg 5.11.): `nvme_data`, the window into the Windows SSD; `bitsdisk` adds it, typed at the real keyboard
/// (`with_keyboard_line`). Dropping it is allowed: the disk is then read-only and /data on the stick.
/// Georg 6.11.: `nvme_boot`, the one EFI System partition the window's disk may hold (BitsOS's own).
/// GP-GUARD (14.11.): `gp_net` and `gp_stick`, the Gaming-PC profile's two tier lines. They are all that releases
/// anything under that profile, and with `gp_stick=on` CONFIG.TXT is writable: without the guard a program or a
/// remote client could give a stick that has `gp_stick=on` alone the network at its next start, or put back a tier
/// Georg took away. No other machine reads the two keys.
/// GP-DISK (15.11.): `gp_nvme`, the one NVMe controller of the Gaming-PC that may get a driver: a program or a
/// remote client must not name a disk for the driver, nor move the line to another one.
pub const GUARDED_KEYS: &[&str] = &["nvme_write", "nvme_data", "nvme_boot", "stick_write", "usb_msd_write", "mcp", "mcp_confirmer", "gp_net", "gp_stick", "gp_nvme"];

/// NV-2p: the one guarded line the kernel is writing right now for Georg (key, value), and only while it does.
static KEYBOARD_LINE: ksync::SpinLock<Option<(String, String)>> = ksync::SpinLock::named("fat.keyboard_line", None);

/// NV-2p: runs `f` (one append to CONFIG.TXT and its fsync, nothing else) while `key=value` counts as allowed. Only
/// crates/drivers/nvme's `/dev/bitsos/disksetup` calls it, after it read Georg's typed code out of the input sink
/// itself; nothing a program or MCP hands in reaches it. A program writing in that moment could add only this very
/// line.
pub fn with_keyboard_line<R>(key: &str, value: &str, f: impl FnOnce() -> R) -> R {
    *KEYBOARD_LINE.lock() = Some((String::from(key), String::from(value)));
    let r = f();
    *KEYBOARD_LINE.lock() = None;
    r
}

/// MC-10, W65-8: guarded keys whose value may not even go: `mcp=service` is the one line that switches remote
/// access on (bitsmcp with TLS and pairing; the kernel's own plain server is gone since wave 65). Dropping it
/// from afar would shut the desk out until someone writes it again at the machine: that is Georg's to do on the
/// stick himself, never a program's.
pub const FIXED_KEYS: &[&str] = &["mcp"];

/// CONFIG.TXT names whose values the file tools never show (the kernel's `config::is_secret`, WL-4 CR 4).
pub const SECRET_KEYS: &[&str] = &["token", "wlan_psk", "claude_api_key"];

/// What a secret's value reads as (read_file/stat), and in a new CONFIG.TXT: "keep the stick's value".
pub const REDACTED: &str = "***";

/// The secret key a CONFIG.TXT line sets, with the byte where its value starts (as the parsers read the name:
/// trimmed, exact; a BOM before it tolerated).
fn secret_line(line: &[u8]) -> Option<(&'static str, usize)> {
    let eq = line.iter().position(|&b| b == b'=')?;
    let name = core::str::from_utf8(&line[..eq]).ok()?;
    let name = name.trim().trim_start_matches('\u{feff}').trim();
    SECRET_KEYS.iter().copied().find(|k| *k == name).map(|k| (k, eq + 1))
}

/// WL-4 CR 4: `text` with every secret line's value replaced by `***` (comments on such a line go too; a `\r`
/// line end stays). Everything else is unchanged.
pub fn redact_config(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for (i, line) in text.split(|&b| b == b'\n').enumerate() {
        if i > 0 {
            out.push(b'\n');
        }
        match secret_line(line) {
            Some((_, at)) => {
                out.extend_from_slice(&line[..at]);
                out.extend_from_slice(REDACTED.as_bytes());
                if line.ends_with(b"\r") {
                    out.push(b'\r');
                }
            }
            None => out.extend_from_slice(line),
        }
    }
    out
}

/// The way back for a CONFIG.TXT built from a redacted read: a secret line whose value is `***` takes the value
/// `old` has for that key (last line wins, as the parsers read it), or goes when `old` has none.
pub fn unredact_config(old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(new.len());
    let mut first = true;
    for line in new.split(|&b| b == b'\n') {
        let mut line: Vec<u8> = line.to_vec();
        if let Some((key, at)) = secret_line(&line) {
            let cr = line.ends_with(b"\r");
            let value = &line[at..line.len() - cr as usize];
            if core::str::from_utf8(value).is_ok_and(|v| v.split('#').next().unwrap_or("").trim() == REDACTED) {
                match effective(old, key) {
                    Some(v) => {
                        line.truncate(at);
                        line.extend_from_slice(v.as_bytes());
                        if cr {
                            line.push(b'\r');
                        }
                    }
                    None => continue,
                }
            }
        }
        if !first {
            out.push(b'\n');
        }
        first = false;
        out.extend_from_slice(&line);
    }
    out
}

/// The largest CONFIG.TXT the guard reads (a text of a few lines; above this a write is EFBIG, so a program
/// can never make the kernel hold a 4 GiB copy).
pub const CONFIG_MAX: u64 = 1 << 20;

/// The guarded lines of a CONFIG.TXT text (key lower case, value trimmed), sorted: every line that might be one
/// of the keys, read more loosely than the parsers do (case, a BOM), so nothing slips past as "not a key". MCP's
/// file tools ask it too.
pub fn guarded_lines(text: &[u8]) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = text
        .split(|&b| b == b'\n')
        .filter_map(|l| {
            let l = String::from_utf8_lossy(l);
            let l = l.trim().trim_start_matches('\u{feff}');
            let (k, val) = l.split_once('=')?;
            let k = k.trim().to_ascii_lowercase();
            GUARDED_KEYS.contains(&k.as_str()).then(|| (k, String::from(val.trim())))
        })
        .collect();
    v.sort();
    v
}

/// The value `key` has for the kernel and bitsboot (`kexec::boot::config`, bitsboot `pure::config::get`:
/// `#` starts a comment, spaces around name and value ignored, exact name, the last line wins).
fn effective<'a>(text: &'a [u8], key: &str) -> Option<&'a str> {
    let mut found = None;
    for raw in text.split(|&b| b == b'\n') {
        // A line that is not UTF-8 is skipped by bitsboot and makes the kernel read no key at all.
        let Ok(line) = core::str::from_utf8(raw) else { continue };
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some((k, v)) = line.split_once('=')
            && k.trim() == key
        {
            found = Some(v.trim());
        }
    }
    found
}

/// R8a: the guarded lines of `new` must all be in `old` (dropping one is allowed, adding or changing one is
/// not), and the value each guarded key has for the parsers (last line wins) must stay as it was or go: a
/// reordering or a dropped duplicate may not flip `nvme_write=off` / `nvme_write=on`. A `FIXED_KEYS` value
/// may not go either (MC-10). Err names the key.
pub fn config_guard(old: &[u8], new: &[u8]) -> Result<(), String> {
    let permit = KEYBOARD_LINE.lock().clone();
    config_guard_with(old, new, permit.as_ref())
}

/// `config_guard` with NV-2p's one permitted line.
pub fn config_guard_with(old: &[u8], new: &[u8], permit: Option<&(String, String)>) -> Result<(), String> {
    let before = guarded_lines(old);
    for line in guarded_lines(new) {
        if !before.contains(&line) && permit != Some(&line) {
            return Err(line.0);
        }
    }
    for &k in GUARDED_KEYS {
        if let Some(v) = effective(new, k)
            && effective(old, k) != Some(v)
            && !permit.is_some_and(|p| p.0 == k && p.1 == v)
        {
            return Err(String::from(k));
        }
    }
    for &k in FIXED_KEYS {
        if effective(new, k) != effective(old, k) {
            return Err(String::from(k));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    #[test]
    fn secrets_redacted_and_kept() {
        let old = b"token=abc\nwlan_psk = correct horse # mine\r\ntz=UTC\nwlan_pskx=1\n";
        let r = redact_config(old);
        assert_eq!(r, b"token=***\nwlan_psk =***\r\ntz=UTC\nwlan_pskx=1\n".to_vec());
        // A file built from the redacted read keeps the stick's values; a new real value wins.
        assert_eq!(unredact_config(old, &r), b"token=abc\nwlan_psk =correct horse\r\ntz=UTC\nwlan_pskx=1\n".to_vec());
        assert_eq!(unredact_config(old, b"token=new\nwlan_psk=***\n"), b"token=new\nwlan_psk=correct horse\n".to_vec());
        // Without an old value the redacted line goes.
        assert_eq!(unredact_config(b"", b"token=t\nwlan_psk=***\nx=1"), b"token=t\nx=1".to_vec());
        assert_eq!(redact_config(b""), b"".to_vec());
    }

    /// NV-2p: `nvme_data` is guarded like `nvme_write`; only the one permitted line passes, and only while permitted.
    #[test]
    fn the_window_key() {
        let line = "S1:GUID:34816:1000";
        let (old, new) = (&b"a=1\n"[..], format!("a=1\nnvme_data={line}\n"));
        assert!(config_guard(old, new.as_bytes()).is_err(), "added");
        assert!(config_guard(new.as_bytes(), b"a=1\nnvme_data=S1:GUID:0:1000\n").is_err(), "changed");
        assert!(config_guard(new.as_bytes(), b"a=2\n").is_ok(), "dropped: the disk is read-only again");
        assert!(config_guard(b"nvme_data=x\nnvme_data=y\n", b"nvme_data=y\nnvme_data=x\n").is_err(), "last line wins");
        let permit = (String::from("nvme_data"), String::from(line));
        assert!(config_guard_with(old, new.as_bytes(), Some(&permit)).is_ok());
        assert!(config_guard_with(old, b"nvme_data=other\n", Some(&permit)).is_err(), "only the very line");
        assert!(config_guard_with(old, b"nvme_write=on\n", Some(&permit)).is_err(), "never another key");
        assert!(with_keyboard_line("nvme_data", line, || config_guard(old, new.as_bytes())).is_ok());
        assert!(config_guard(old, new.as_bytes()).is_err(), "the permit ends with the call");
    }

    #[test]
    fn classes() {
        assert_eq!(child_class(Class::Root, b"bitsos2", b"BITSOS2"), Class::Bitsos2);
        assert_eq!(child_class(Class::Root, b"Something", b"BITSOS2"), Class::Bitsos2, "by alias");
        assert_eq!(child_class(Class::Root, b"EFI", b"EFI"), Class::Outside);
        assert_eq!(child_class(Class::Bitsos2, b"Stick.Id", b"STICK~1.ID"), Class::StickId);
        assert_eq!(child_class(Class::Bitsos2, b"x", b"STICK.ID"), Class::StickId);
        assert_eq!(child_class(Class::Bitsos2, b"sys.", b"SYS"), Class::Sys);
        assert_eq!(child_class(Class::Bitsos2, b"config.txt", b"CONFIG.TXT"), Class::Config);
        assert_eq!(child_class(Class::Bitsos2, b"bin", b"BIN"), Class::Free);
        assert_eq!(child_class(Class::Sys, b"5", b"5"), Class::Sys);
        assert_eq!(child_class(Class::Free, b"CONFIG.TXT", b"CONFIG.TXT"), Class::Free);
        assert_eq!(child_class(Class::Bitsos2, b"home", b"HOME"), Class::Home);
        assert_eq!(child_class(Class::Bitsos2, b"x", b"HOME"), Class::Home, "by alias");
        assert_eq!(child_class(Class::Home, b"SYS", b"SYS"), Class::Home, "inherited");
        assert_eq!(child_class(Class::Free, b"home", b"HOME"), Class::Free, "only directly below BITSOS2");
        assert_eq!(child_class(Class::Bitsos2, b"Mcp", b"MCP"), Class::Private);
        assert_eq!(child_class(Class::Private, b"paired", b"PAIRED"), Class::Private, "inherited");
        assert_eq!(child_class(Class::Free, b"mcp", b"MCP"), Class::Free, "only directly below BITSOS2");
        assert_eq!(child_class(Class::Bitsos2, b"settings", b"SETTINGS"), Class::Private);
        assert_eq!(child_class(Class::Bitsos2, b"Settings.", b"SETTIN~1"), Class::Private, "by its long name");
        // GP-START: the data image is root's alone, the half-made one too; a look-alike name is not.
        assert_eq!(child_class(Class::Bitsos2, b"data.img", b"DATA.IMG"), Class::Private);
        assert_eq!(child_class(Class::Bitsos2, b"Data.Img.New", b"DATAIM~1.NEW"), Class::Private);
        assert_eq!(child_class(Class::Bitsos2, b"data.img2", b"DATA.IMG"), Class::Free);
        assert_eq!(child_class(Class::Root, b"data.img", b"DATA.IMG"), Class::Outside, "only below BITSOS2");
        assert_eq!(child_class(Class::Bitsos2, b"x", b"SETTINGS"), Class::Private, "by alias");
        assert_eq!(child_class(Class::Private, b"ai.toml", b"AI.TOML"), Class::Private, "inherited");
        assert_eq!(child_class(Class::Free, b"settings", b"SETTINGS"), Class::Free, "only directly below BITSOS2");
        assert_eq!(child_class(Class::Bitsos2, b"settings2", b"SETTIN~1"), Class::Free, "another name");
        assert_eq!(child_class(Class::Bitsos2, b"UPDATE", b"UPDATE"), Class::Private, "UPDATE: the token's folder");
        assert_eq!(child_class(Class::Bitsos2, b"x", b"UPDATE"), Class::Private, "by alias");
        assert_eq!(child_class(Class::Private, b"TOKEN", b"TOKEN"), Class::Private, "inherited");
        assert_eq!(child_class(Class::Bitsos2, b"auth", b"AUTH"), Class::Private, "STB: the sudo password's folder");
        assert_eq!(child_class(Class::Private, b"shadow", b"SHADOW"), Class::Private, "inherited");
        assert_eq!(child_class(Class::Free, b"auth", b"AUTH"), Class::Free, "only directly below BITSOS2");
        assert_eq!(child_class(Class::Bitsos2, b"updates", b"UPDATES"), Class::Free, "another name");
    }

    #[test]
    fn rules() {
        let r = Rules { rw: true, stick: true, sys: false };
        assert_eq!(r.create(Class::Root, Class::Outside), Err(EROFS));
        assert_eq!(r.create(Class::Outside, Class::Outside), Err(EROFS));
        assert_eq!(r.create(Class::Bitsos2, Class::Free), Ok(()));
        assert_eq!(r.create(Class::Bitsos2, Class::StickId), Err(EPERM));
        assert_eq!(r.create(Class::Bitsos2, Class::Sys), Err(EPERM));
        assert_eq!(r.create(Class::Sys, Class::Sys), Err(EPERM));
        assert_eq!(r.remove(Class::Bitsos2), Err(EROFS));
        assert_eq!(r.remove(Class::StickId), Err(EPERM));
        assert_eq!(r.write(Class::Config), Ok(()));
        assert_eq!(r.create(Class::Home, Class::Home), Ok(()));
        assert_eq!(r.write(Class::Home), Ok(()));
        assert_eq!(r.remove(Class::Home), Ok(()));
        assert_eq!(r.create(Class::Private, Class::Private), Ok(()));
        assert_eq!(r.write(Class::Private), Ok(()));
        assert_eq!(r.remove(Class::Private), Ok(()));
        let s = Rules { sys: true, ..r };
        assert_eq!(s.create(Class::Sys, Class::Sys), Ok(()));
        assert_eq!(s.remove(Class::Sys), Ok(()));
        assert_eq!(s.create(Class::Bitsos2, Class::StickId), Err(EPERM), "the grant never opens STICK.ID");
        assert_eq!(s.write(Class::Outside), Err(EROFS));
        let ro = Rules { rw: false, ..s };
        assert_eq!(ro.write(Class::Free), Err(EROFS));
        let plain = Rules { rw: true, stick: false, sys: false };
        assert_eq!(plain.create(Class::Root, Class::Outside), Ok(()));
    }

    #[test]
    fn config() {
        assert!(config_guard(b"nvme_write=on\n", b"nvme_write=on\nscreen=x\n").is_ok());
        assert!(config_guard(b"nvme_write=on\n", b"").is_ok(), "dropping a line is allowed");
        assert_eq!(config_guard(b"", b"nvme_write=on\n"), Err(String::from("nvme_write")));
        assert_eq!(config_guard(b"nvme_write=off\n", b"nvme_write=on\n"), Err(String::from("nvme_write")));
        assert_eq!(config_guard(b"", b" NVME_WRITE = on \r\n"), Err(String::from("nvme_write")));
        assert!(config_guard(b"", b"#nvme_write=on\n").is_ok());
        assert!(config_guard(b"tz=UTC\n", b"tz=Europe/Berlin\n").is_ok(), "tz is no guarded key");
        assert_eq!(config_guard(b"x=1\n", "\u{feff}stick_write=on\n".as_bytes()), Err(String::from("stick_write")));
    }

    /// MC-10: `mcp` and `mcp_confirmer` are guarded; `mcp` cannot even be dropped (switching remote access off is
    /// Georg's to do on the stick), `mcp_confirmer=test` can (the safe side). The retired values `kernel` and
    /// `both` are a change like any other.
    #[test]
    fn mcp_keys_are_guarded() {
        let k = |s: &str| Err(String::from(s));
        assert_eq!(config_guard(b"screen=1\n", b"mcp=service\n"), k("mcp"));
        assert_eq!(config_guard(b"mcp=service\n", b"mcp=kernel\n"), k("mcp"));
        assert_eq!(config_guard(b"mcp=service\n", b""), k("mcp"), "dropping it would switch remote access off from afar");
        assert_eq!(config_guard(b"mcp=service\n", b"MCP = service\nmcp=both\n"), k("mcp"));
        assert!(config_guard(b"mcp=service\n", b"mcp=service\nscreen=2\n").is_ok());
        assert_eq!(config_guard(b"", b"mcp_confirmer=test\n"), k("mcp_confirmer"));
        assert_eq!(config_guard(b"mcp_confirmer=bitscomp\n", b"mcp_confirmer=test\n"), k("mcp_confirmer"));
        assert!(config_guard(b"mcp_confirmer=test\n", b"").is_ok(), "dropping test is the safe side");
        assert!(config_guard(b"", b"").is_ok());
    }

    /// GP-GUARD: only Georg's own edit adds or changes a tier line of the Gaming-PC profile; a write may keep it
    /// or drop it (the safe side: less is released at the next start).
    #[test]
    fn tier_lines_are_guarded() {
        let k = |s: &str| Err(String::from(s));
        // A stick with gp_stick=on alone: nobody but Georg gives it the network.
        assert_eq!(config_guard(b"gp_stick=on\n", b"gp_stick=on\ngp_net=on\n"), k("gp_net"));
        assert_eq!(config_guard(b"token=t\ngp_net=on\n", b"token=t\ngp_net=on\ngp_stick=on\n"), k("gp_stick"));
        assert_eq!(config_guard(b"", b"gp_net=on\n"), k("gp_net"));
        assert_eq!(config_guard(b"gp_net=off\n", b"gp_net=on\n"), k("gp_net"));
        assert_eq!(config_guard(b"gp_stick=off\ngp_stick=on\n", b"gp_stick=on\n"), Ok(()), "the value it had");
        assert_eq!(config_guard(b"gp_stick=on\ngp_stick=off\n", b"gp_stick=on\n"), k("gp_stick"), "a dropped last line may not turn it on");
        // A line Georg removed cannot come back, in any spelling.
        for line in ["GP_NET=on\n", " gp_net = on \r\n", "\u{feff}gp_net=on", "gp_net=on # desk\n"] {
            assert_eq!(config_guard(b"gp_stick=on\nscreen=1\n", format!("gp_stick=on\nscreen=1\n{line}").as_bytes()), k("gp_net"), "{line:?}");
        }
        // Keeping, dropping and changing free lines beside them stays allowed.
        assert!(config_guard(b"gp_net=on\ngp_stick=on\n", b"gp_net=on\ngp_stick=on\nloglevel=info\n").is_ok());
        assert!(config_guard(b"gp_net=on\ngp_stick=on\n", b"gp_stick=on\n").is_ok(), "dropping the network tier");
        assert!(config_guard(b"gp_net=on\ngp_stick=on\n", b"").is_ok());
        assert!(GUARDED_KEYS.contains(&"gp_net") && GUARDED_KEYS.contains(&"gp_stick"));
        // GP-DISK: the named controller the same way: never added, never moved, dropping it is the safe side.
        assert_eq!(config_guard(b"gp_stick=on\n", b"gp_stick=on\ngp_nvme=81:00.0/1d97:5236\n"), k("gp_nvme"));
        assert_eq!(config_guard(b"gp_nvme=81:00.0/1d97:5236\n", b"gp_nvme=86:00.0/144d:a80a\n"), k("gp_nvme"));
        assert_eq!(config_guard(b"gp_nvme=81:00.0/1d97:5236\n", b"GP_NVME = 81:00.0/1d97:5236\r\n"), Ok(()), "the value it had");
        assert!(config_guard(b"gp_nvme=81:00.0/1d97:5236\n", b"").is_ok());
    }

    #[test]
    fn config_evasions() {
        let w = |k: &str| Err(String::from(k));
        // Case, spaces, CRLF, a BOM, a comment after the value: all still the key.
        for k in GUARDED_KEYS {
            for line in [format!("{}=on\n", k.to_ascii_uppercase()), format!("  {k}  =  on  \r\n"), format!("\u{feff}{k}=on"), format!("{k}=on # x\n")] {
                assert_eq!(config_guard(b"screen=1\n", line.as_bytes()), w(k), "{line:?}");
            }
        }
        // Last line wins: reordering or dropping one of two lines may not flip the value.
        assert_eq!(config_guard(b"nvme_write=on\nnvme_write=off\n", b"nvme_write=off\nnvme_write=on\n"), w("nvme_write"));
        assert_eq!(config_guard(b"nvme_write=on\nnvme_write=off\n", b"nvme_write=on\n"), w("nvme_write"));
        assert!(config_guard(b"nvme_write=on\nnvme_write=off\n", b"nvme_write=on\nnvme_write=off\nscreen=2\n").is_ok());
        assert!(config_guard(b"nvme_write=on\nnvme_write=off\n", b"nvme_write=off\n").is_ok(), "the value it had");
        assert!(config_guard(b"nvme_write=on\nnvme_write=off\n", b"").is_ok(), "dropping every line: off by default");
        // A repeated identical line changes nothing.
        assert!(config_guard(b"nvme_write=off\n", b"nvme_write=off\nnvme_write=off\n").is_ok());
        // Commented and unrelated lines stay free.
        assert!(config_guard(b"nvme_write=off\n", b"nvme_write=off\n#nvme_write=on\nscreen=2560x1440\n").is_ok());
        assert!(config_guard(b"nvme_write=off\n", b"nvme_write=off\nnvme_writex=on\n").is_ok());
        // Unicode white space around the name counts for the parsers (str::trim) and here.
        assert_eq!(config_guard(b"nvme_write=on\nnvme_write=off\n", "nvme_write=off\nnvme_write\u{a0}=on\n".as_bytes()), w("nvme_write"));
    }
}
