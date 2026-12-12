//! Program windows (FP-1, FP-1's spec, section 2.1): a program of its own describes its window as a tree of a
//! small set of parts and bitscomp draws it in the design's look. Both ends use this crate: the parts (`look`), their
//! limits (`check`), the messages (`msg`, a question to the AI among them), bitscomp's rules for a line (`line`),
//! the length frame every line of bitscomp's own processes uses (`frame`), the desktop's services beside the window
//! (`svc`), and the client half a program links (`client`).

#![forbid(unsafe_code)]

pub mod check;
pub mod client;
pub mod frame;
pub mod line;
pub mod look;
pub mod msg;
pub mod sample;
pub mod svc;

pub use client::Client;
pub use look::{Icon, ListRow, Look, Node, Role, Source};
pub use msg::{Event, Outcome, ToDesk, ToProg, VERSION};
pub use svc::{Kind, Note, Pages, Pick};

#[cfg(test)]
mod svc_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod ask_tests;
