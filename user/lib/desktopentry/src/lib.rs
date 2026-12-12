//! PK-L1a's `.desktop` reader, moved out of bitscomp in wave 60 so the program library and the file view's "Öffnen
//! mit" read programs one way (build rule 1): the entry itself (`entry`) and the command BitsOS starts for one
//! (`launch`). std only; it reads the file system only in `launch`'s `exe` checks the caller passes and in
//! `link`'s walk through a package's links.

#![forbid(unsafe_code)]

mod entry;
mod launch;
mod link;

pub use entry::{DESKTOP, DesktopEntry, MAX_BYTES, MAX_LINES, MAX_WINDOW_ID, SERVE_KEY, WINDOW_KEY, exec_args, parse, split_list, unescape, window_id_ok};
pub use launch::{BITSRUN, in_root, package_argv, package_root, stick_argv};
pub use link::{MAX_LINKS, Refused, VIEW_LIB32, VIEW_LINKS, VIEW_TOP_RO, resolve};

#[cfg(test)]
mod tests;
