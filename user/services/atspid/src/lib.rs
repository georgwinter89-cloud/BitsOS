//! Durchblick DB5a: foreign programs (Brave, LibreOffice, Steam) into the element list. atspid runs the
//! accessibility bus (busd, Rust) with the registry part programs need, reads a program's AT-SPI tree on request
//! and answers contract C3 on /run/bitsos/atspi.sock.
#![forbid(unsafe_code)]

pub mod act;
pub mod atspi;
pub mod c3;
pub mod client;
pub mod focus;
pub mod ids;
pub mod map;
pub mod peer;
pub mod read;
pub mod registry;
pub mod serve;
pub mod settings;

/// The registry's and the C3 side's maps and lists are left whole by every holder; one that panicked said so
/// through its panic message, so the next one takes the data as it is.
pub(crate) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
