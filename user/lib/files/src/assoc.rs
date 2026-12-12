//! freedesktop's Association between MIME types and applications (mime-apps-spec 1.0.1): the `mimeapps.list` files
//! in their order of precedence (for XDG_CONFIG_HOME, each of XDG_CONFIG_DIRS, XDG_DATA_HOME/applications and each
//! of XDG_DATA_DIRS/applications: `<desktop>-mimeapps.list` for each name of XDG_CURRENT_DESKTOP in lower case,
//! then `mimeapps.list`), with their [Default Applications], [Added Associations] and [Removed Associations].
//! The spec's algorithm as gio runs it is open.rs `choices`.

use crate::error::{Error, Result};
use crate::mime::Kin;
use desktopentry::split_list;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    Default,
    Added,
    Removed,
}

/// One file's lines: the group, the type (unaliased) and the desktop ids, the preferred first.
#[derive(Default)]
struct List {
    lines: Vec<(Group, String, Vec<String>)>,
}

/// Every `mimeapps.list` there is, the strongest first.
pub(crate) struct Lists {
    files: Vec<List>,
}

/// The files in the spec's order of precedence.
pub(crate) fn paths(config_home: &Path, config_dirs: &[PathBuf], data_dirs: &[PathBuf], desktops: &[String]) -> Vec<PathBuf> {
    let dirs = std::iter::once(config_home.to_path_buf()).chain(config_dirs.iter().cloned()).chain(data_dirs.iter().map(|d| d.join("applications")));
    dirs.flat_map(|d| desktops.iter().map(|n| format!("{}-mimeapps.list", n.to_lowercase())).chain(std::iter::once("mimeapps.list".to_string())).map(move |f| d.join(f)).collect::<Vec<_>>()).collect()
}

impl Lists {
    /// The files of `paths` (one that is not there is empty).
    pub(crate) fn read(paths: &[PathBuf], kin: &Kin) -> Result<Lists> {
        let mut files = Vec::new();
        for p in paths {
            match std::fs::read_to_string(p) {
                Ok(t) => files.push(List::parse(&t, kin)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(Error::io(&e, p)),
            }
        }
        Ok(Lists { files })
    }

    /// The ids `group` names for `mime` in each file, the strongest file first.
    pub(crate) fn ids(&self, group: Group, mime: &str) -> Vec<Vec<String>> {
        self.files.iter().map(|f| f.lines.iter().filter(|(g, t, _)| *g == group && t == mime).flat_map(|(_, _, ids)| ids.iter().cloned()).collect()).collect()
    }
}

impl List {
    fn parse(text: &str, kin: &Kin) -> List {
        let mut l = List::default();
        let mut group = None;
        for line in text.lines().map(str::trim) {
            if let Some(g) = line.strip_prefix('[').and_then(|g| g.strip_suffix(']')) {
                group = match g {
                    "Default Applications" => Some(Group::Default),
                    "Added Associations" => Some(Group::Added),
                    "Removed Associations" => Some(Group::Removed),
                    _ => None,
                };
                continue;
            }
            let (Some(g), Some((k, v))) = (group, line.split_once('=')) else { continue };
            l.lines.push((g, kin.unalias(k.trim()).to_string(), split_list(v.trim())));
        }
        l
    }
}
