//! PNG for the kernel and the host, no_std + alloc: the writer MCP's `screen` and the still pictures' build use
//! (`encode`, with its own deflate), the checked reader (`decode`), and the boot screen's still picture rule (`still`)
//! that the build and the kernel share.
#![cfg_attr(target_os = "none", no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

mod deflate;
pub mod decode;
pub mod encode;
pub mod still;

pub use decode::{Png, decode_rgb, parse};
pub use encode::{PngError, crc32, encode_rgb, encode_rgb_text, xrgb_to_rgb};

#[cfg(test)]
mod tests;
