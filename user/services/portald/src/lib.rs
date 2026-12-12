//! portald: the person's session bus (busd, Rust) and the one portal BitsOS serves on it, xdg-desktop-portal's
//! `org.freedesktop.portal.FileChooser` (version 4, as 1.20 has it). Each OpenFile, SaveFile and SaveFiles goes to
//! bitscomp's file dialog over the line of plan/CONTRACTS.md section 8 (one connection per request); the answer
//! comes back to the program as the Request object's Response. Any other portal answers the D-Bus standard
//! "unknown interface".
#![forbid(unsafe_code)]

pub mod bus;
pub mod chooser;
pub mod desk;
pub mod options;
pub mod policy;
pub mod request;
pub mod serve;
pub mod wire;

/// The maps of the requests are left whole by every holder; one that panicked said so through its panic message,
/// so the next one takes the data as it is.
pub(crate) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
