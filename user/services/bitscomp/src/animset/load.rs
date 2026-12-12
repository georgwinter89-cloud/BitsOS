//! Reading the installed sets: each folder under `animset::DIR` is one set, its manifest checked and its shader files
//! read and assembled (`source`) before anything is compiled. A set that fails here is refused whole with the reason.

use std::path::Path;

use super::Event;
use super::manifest::{self, Def, SHADER_MOST};
use super::source;

/// One program of a set: an event's, or a variant's that plays with an event's inputs.
#[derive(Debug)]
pub struct Prog {
    /// The event's name, or the variant's.
    pub name: String,
    /// The event whose inputs and shape it plays with.
    pub event: Event,
    pub variant: bool,
    pub def: Def,
    /// The text the renderer compiles (`source::assemble`).
    pub source: String,
    /// Which of `source::SAMPLERS` the file reads: a picture no program reads is never made (a switch's live scene
    /// is a whole extra draw of the desktop per frame).
    pub samples: [bool; 3],
}

/// A set read whole. `tag` tells the renderer's compiled programs of this set from any other.
#[derive(Debug)]
pub struct Set {
    pub tag: u64,
    pub id: String,
    pub name_de: String,
    pub name_en: String,
    pub progs: Vec<Prog>,
}

impl Set {
    /// The program `event` plays with, if the set has one.
    pub fn event(&self, event: Event) -> Option<usize> {
        self.progs.iter().position(|p| !p.variant && p.event == event)
    }

    /// The program named `name`: an event's or a variant's.
    pub fn named(&self, name: &str) -> Option<usize> {
        self.progs.iter().position(|p| p.name == name)
    }
}

/// The set folders under `dir`, sorted; Err when `dir` cannot be listed.
pub fn folders(dir: &Path) -> Result<Vec<String>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut v = Vec::new();
    for e in rd {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        if e.file_type().map_err(|err| format!("{}: {err}", e.path().display()))?.is_dir() {
            v.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    v.sort();
    Ok(v)
}

/// A shader file's text: at most `SHADER_MOST` bytes of printable ASCII (GLSL ES 1.00's character set is ASCII).
fn shader(path: &Path) -> Result<String, String> {
    let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let meta = std::fs::metadata(path).map_err(|e| format!("{name}: {e}"))?;
    if !meta.is_file() || meta.len() > SHADER_MOST as u64 {
        return Err(format!("{name}: no file of at most {SHADER_MOST} bytes"));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
    if let Some(i) = bytes.iter().position(|b| !(b.is_ascii_graphic() || matches!(b, b' ' | b'\t' | b'\n' | b'\r'))) {
        return Err(format!("{name}: byte {i} is not printable ASCII"));
    }
    String::from_utf8(bytes).map_err(|e| format!("{name}: {e}"))
}

/// Whether `body` has the word `name` (the prelude's names are reserved, so a word is that uniform).
fn names(body: &str, name: &str) -> bool {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    body.match_indices(name).any(|(i, _)| {
        let before = body.as_bytes()[..i].last().is_none_or(|b| !word(*b));
        let after = body.as_bytes().get(i + name.len()).is_none_or(|b| !word(*b));
        before && after
    })
}

/// The set in `dir/folder`; Err: why it is refused.
pub fn read(dir: &Path, folder: &str, tag: u64) -> Result<Set, String> {
    let at = dir.join(folder);
    let text = std::fs::read_to_string(at.join("set.json")).map_err(|e| format!("set.json: {e}"))?;
    let m = manifest::parse(&text, folder)?;
    let mut progs = Vec::new();
    let named = m
        .events
        .iter()
        .map(|(e, d)| (e.name().to_string(), *e, false, d))
        .chain(m.variants.iter().map(|(n, v)| (n.clone(), v.of, true, &v.def)));
    for (name, event, variant, def) in named {
        let body = shader(&at.join(&def.shader))?;
        let samples = source::SAMPLERS.map(|(n, _)| names(&body, n));
        progs.push(Prog { name, event, variant, def: def.clone(), source: source::assemble(event, &body), samples });
    }
    Ok(Set { tag, id: m.id, name_de: m.name_de, name_en: m.name_en, progs })
}
