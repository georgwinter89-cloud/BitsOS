//! settingsd (CL-1, V2-PLAN §8a.3): the settings registry of BitsOS V2. Typed keys with German and English
//! text, files on the stick (`\BITSOS2\settings\`) or a RAM fallback, a journal with undo, kernel keys bridged
//! through `/sys/bitsos/` and `CONFIG.TXT`, a JSON-lines socket API. The R8 safety switches are never keys.
#![forbid(unsafe_code)]

pub mod animset;
pub mod builtin;
pub mod change;
pub mod client;
pub mod events;
pub mod guard;
pub mod journal;
pub mod json;
pub mod key;
pub mod leash;
pub mod mcp;
pub mod mcp_tools;
pub mod owned;
pub mod owners;
pub mod peer;
pub mod proto;
pub mod providers;
pub mod redirect;
pub mod registry;
pub mod rules;
pub mod server;
pub mod store;
mod migrate;
mod sync;
pub mod tomlish;
pub mod value;
pub mod vouch;

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// settingsd's locks guard a registry, its published view and lists that every holder leaves whole; a holder that
/// panicked said so through its panic message, so the next one takes the data as it is.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `lock` for a reader of an RwLock.
pub(crate) fn read<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(PoisonError::into_inner)
}

/// `lock` for a writer of an RwLock.
pub(crate) fn write<T>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(PoisonError::into_inner)
}
