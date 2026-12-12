//! FP-1: program windows (FP-1's spec, section 2.1). A program of its own connects to `<wayland socket>.prog`,
//! says which window it wants (its `.desktop` file's `X-BitsOS-Window`) and sends what the window shows as progwin's
//! parts; bitscomp opens the window (`bitscomp page program ID`, the 1x1 client of page_client.rs), lays the parts
//! out with the design's tokens, draws them with page_app's machinery (cached image, scroll, edited field, confirm
//! dialog) and sends back what Georg did in it as events. The file view's process (files_page) is the pattern; its
//! frame reader is shared (progwin::frame).
//!
//! A program, or its service without a window, may also ask the AI Georg set up over its line (ask.rs): bitscomp
//! hands the question on to `assist serve` and the answer back.
//!
//! Who may connect (entry.rs, judge.rs): the session's uid, and a program the library knows by a `.desktop` file
//! with the key (on the stick or of an installed package), tied to it by the kernel's record of the program
//! (SO_PEERSEC, as portal_link and assist_peer judge theirs); everybody else is refused before a frame is read.
//!
//! The desktop's services (note.rs, pick.rs, pages.rs; worker threads answer through work.rs): a judged program's
//! line, or its service's line without a window (`X-BitsOS-Serve`), may show a notification under its name, have
//! Georg pick a file in BitsOS's dialog and have a PDF made into pictures.

pub mod act;
pub mod ask;
pub mod ctl;
pub mod draw;
pub mod entry;
pub mod image;
pub mod judge;
pub mod lay;
pub mod link;
pub mod note;
pub mod page;
pub mod pages;
pub mod pick;
pub mod serve;
pub mod work;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod lay_tests;
#[cfg(test)]
mod demo_tests;
#[cfg(test)]
mod entry_tests;
#[cfg(test)]
mod line_tests;
#[cfg(test)]
mod ask_tests;
#[cfg(test)]
mod pages_tests;
#[cfg(test)]
pub(crate) mod svc_tests;

/// The page address word of a program window (`bitscomp page program ID APP_ID TITLE`).
pub const WORD: &str = "program";

/// The program windows' links and the decoder of their pictures.
#[derive(Default)]
pub struct Pwin {
    pub socket: Option<std::path::PathBuf>,
    pub links: Vec<link::Link>,
    /// The number the next link gets (its calloop source names it).
    pub next: u64,
    pub images: image::Decoder,
    /// The window ids whose service runs this session (serve.rs; started once, never stopped).
    pub serving: std::collections::HashSet<String>,
    /// The programs' questions on their way to the assistant (ask.rs).
    pub asks: ask::Asks,
    /// The programs' picks whose file dialog is open, by the dialog's id (pick.rs).
    pub picks: std::collections::HashMap<u64, pick::Asked>,
    /// The number the next pick's dialog id counts from `pick::PWIN_IDS`.
    pub next_pick: u64,
    /// The way back from the services' threads (work.rs; None until started).
    pub work: Option<smithay::reexports::calloop::channel::Sender<work::Back>>,
}

impl Pwin {
    pub fn link(&self, no: u64) -> Option<&link::Link> {
        self.links.iter().find(|l| l.no == no)
    }

    pub fn link_mut(&mut self, no: u64) -> Option<&mut link::Link> {
        self.links.iter_mut().find(|l| l.no == no)
    }
}
