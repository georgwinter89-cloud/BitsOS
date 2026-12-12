//! A copy into the folder its source lies in, in a Windows room, as Explorer names it (Georg 27.11.):
//! `Name - Kopie.ext`, then `Name - Kopie (2).ext`, `Name - Kopie (3).ext`, ...; a folder `Name - Kopie`. The
//! extension is what follows the last dot of a file's name (one that only starts with a dot has none, a folder
//! none at all). A copy of `Name - Kopie.ext` is `Name - Kopie - Kopie.ext`, as Explorer makes it. A name is free
//! when the target's file system finds no name that meets it (FAT folds case: `NAME - KOPIE.TXT` takes it).

use crate::fsinfo::{Fold, fold_key};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

const KOPIE: &[u8] = b" - Kopie";

/// The first free copy name of `name`; `taken` holds the keys (`fold_key` by `fold`) of the names in use.
pub(crate) fn free(name: &OsStr, folder: bool, fold: Fold, taken: &[Vec<u8>]) -> OsString {
    let b = name.as_bytes();
    let cut = if folder { None } else { b.iter().rposition(|c| *c == b'.').filter(|i| *i > 0) };
    let (stem, ext) = cut.map_or((b, &b[b.len()..]), |i| b.split_at(i));
    let make = |n: u64| {
        let mut v = stem.to_vec();
        v.extend_from_slice(KOPIE);
        if n > 1 {
            v.extend_from_slice(format!(" ({n})").as_bytes());
        }
        v.extend_from_slice(ext);
        OsString::from_vec(v)
    };
    // A folder holds fewer names than u64 counts, so one of them is free.
    (1..).map(make).find(|c| !taken.contains(&fold_key(c, fold))).expect("a free number")
}
