//! Wave 62: the MIME types a portal filter names (`(1, "image/png")`): a file's type by shared-mime-info's globs
//! and its parents (the engine's `Globs` and `Kin`, as the view's "Öffnen mit" finds a type), so a filter for
//! `text/plain` takes a C source too, as GTK's `g_content_type_is_a` does; `image/*` takes every image type.

use std::path::PathBuf;

use bitsfiles::{Globs, Kin};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Types {
    pub globs: Globs,
    pub kin: Kin,
}

impl Types {
    /// The database of the data dirs (XDG_DATA_HOME's and XDG_DATA_DIRS' `mime/`).
    pub fn read(dirs: &[PathBuf]) -> bitsfiles::Result<Types> {
        Ok(Types { globs: Globs::read(dirs)?, kin: Kin::read(dirs)? })
    }

    /// Whether a file named `name` is of type `want` (or a subtype; `major/*` takes every `major/…`).
    pub fn is(&self, name: &str, want: &str) -> bool {
        let Some(t) = self.globs.type_of(name) else { return false };
        let lineage = self.kin.lineage(t);
        match want.strip_suffix("/*") {
            Some(major) => lineage.iter().any(|l| l.split('/').next() == Some(major)),
            None => {
                let want = self.kin.unalias(want);
                lineage.iter().any(|l| l == want)
            }
        }
    }
}
