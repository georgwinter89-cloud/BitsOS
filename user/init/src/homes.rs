//! The person's two folders init makes: user 1000's runtime folder (/run/user/1000: bitscomp's, ctxd's and fritzd's
//! sockets, portald's bus) and their writable place on the stick. Moved out of main.rs by concern.

use super::{RUNTIME_DIR, STICK_HOME, USER_UID, mkdir_p};

impl super::Init {
    /// WY-1a CR6: user 1000's XDG_RUNTIME_DIR (bitscomp's Wayland and control sockets), theirs alone (0700), as
    /// systemd-logind makes /run/user/<uid>. One that exists is left alone; a wrong owner or mode is said.
    pub(super) fn runtime_dir(&mut self) {
        let p = self.opts.at(RUNTIME_DIR);
        match usys::stat(&p) {
            Ok(st) if st.file_type() == "directory" => {
                if st.uid != USER_UID || st.mode & 0o7777 != 0o700 {
                    self.log(&format!("{RUNTIME_DIR}: exists with owner {} mode {:o}; left alone", st.uid, st.mode & 0o7777));
                }
                return;
            }
            Ok(st) => {
                self.log(&format!("{RUNTIME_DIR}: exists as a {}, not a directory; left alone", st.file_type()));
                return;
            }
            Err(e) => self.missing(RUNTIME_DIR, e),
        }
        if let Err(e) = mkdir_p(&p, 0o700) {
            self.log(&format!("{RUNTIME_DIR}: cannot make it ({e})"));
            return;
        }
        // O_RDONLY | O_DIRECTORY | O_CLOEXEC: fchown on the directory just made, never through a symlink.
        let owned = usys::open(&p, 0o200000 | 0o2000000, 0).and_then(|fd| {
            let r = usys::fchown(fd, USER_UID, USER_UID);
            if let Err(e) = usys::close(fd) {
                self.log(&format!("{RUNTIME_DIR}: close after fchown failed ({e})"));
            }
            r
        });
        match owned {
            Ok(_) => self.log(&format!("{RUNTIME_DIR}: made (owner {USER_UID}, mode 700)")),
            Err(e) => self.log(&format!("{RUNTIME_DIR}: made, but cannot give it to user {USER_UID} ({e})")),
        }
    }

    /// YT-2: user 1000's writable place on the stick (Brave's tar profile, bitscomp's session). fs-fat gives
    /// everything below `\BITSOS2\home\` to 1000:1000 (0700/0600), so root only has to make the directory once
    /// /boot is mounted read-write; while the stick is missing or read-only it is tried again each round.
    pub(super) fn stick_home(&mut self) {
        if self.home_done || !usys::stat(&self.opts.at("/boot/BITSOS2")).is_ok_and(|s| s.file_type() == "directory") {
            return;
        }
        let p = self.opts.at(STICK_HOME);
        match usys::stat(&p) {
            Ok(st) if st.file_type() == "directory" => {
                self.home_done = true;
                return;
            }
            Ok(st) => {
                self.log(&format!("{STICK_HOME}: exists as a {}, not a directory; left alone", st.file_type()));
                self.home_done = true;
                return;
            }
            Err(usys::ENOENT) => {}
            Err(e) => self.log_repeat("stickhome_stat", &format!("{STICK_HOME}: cannot look at it ({e}); making it")),
        }
        match usys::mkdir(&p, 0o700) {
            Ok(_) | Err(usys::EEXIST) => {
                self.dedup.clear("stickhome");
                self.log(&format!("{STICK_HOME}: made (the stick gives it to user {USER_UID})"));
                self.home_done = true;
            }
            Err(e) => self.log_repeat("stickhome", &format!("{STICK_HOME}: cannot make it yet ({e}); trying again")),
        }
    }
}
