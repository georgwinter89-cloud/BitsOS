//! A file's MIME type from its name, by shared-mime-info's glob list (`<data dir>/mime/globs2`, freedesktop's
//! Shared MIME-info Database: `weight:type:glob[:flags]`, the highest weight first, then the longest pattern; a
//! pattern matches without case unless its flags say `cs`; `__NOGLOBS__` takes a type's patterns of the data
//! dirs below away). The data dirs are XDG_DATA_HOME's and XDG_DATA_DIRS', the first the strongest. A type's kin
//! are its `aliases` (an old name for a type) and `subclasses` (`type parent`): a program for a parent opens the
//! type too, after the type's own (gio's g_content_type_get_parents: the parents the list names, no implied ones).

use crate::error::{Error, Result};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Glob {
    weight: u32,
    mime: String,
    pattern: String,
    case_sensitive: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Globs {
    list: Vec<Glob>,
}

impl Globs {
    /// The glob lists of `data_dirs` (a dir without one has none).
    pub fn read(data_dirs: &[PathBuf]) -> Result<Globs> {
        let mut g = Globs::default();
        let mut blocked: Vec<String> = Vec::new();
        for dir in data_dirs {
            let p = dir.join("mime/globs2");
            let text = match std::fs::read_to_string(&p) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(Error::io(&e, &p)),
            };
            let here = Globs::parse(&text);
            let mut noglobs = Vec::new();
            for glob in here.list {
                if glob.pattern == "__NOGLOBS__" {
                    noglobs.push(glob.mime);
                } else if !blocked.contains(&glob.mime) {
                    g.list.push(glob);
                }
            }
            blocked.extend(noglobs);
        }
        Ok(g)
    }

    /// One globs2 text; lines that do not read (comments, a damaged line) carry no pattern.
    pub fn parse(text: &str) -> Globs {
        let list = text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let mut f = l.splitn(4, ':');
                let weight = f.next()?.parse().ok()?;
                let mime = f.next()?.to_string();
                let pattern = f.next()?.to_string();
                let case_sensitive = f.next().is_some_and(|flags| flags.split(',').any(|x| x == "cs"));
                (!mime.is_empty() && !pattern.is_empty()).then_some(Glob { weight, mime, pattern, case_sensitive })
            })
            .collect();
        Globs { list }
    }

    /// The type of a file named `name`, if a pattern matches it.
    pub fn type_of(&self, name: &str) -> Option<&str> {
        self.list
            .iter()
            .filter(|g| if g.case_sensitive { glob_matches(&g.pattern, name) } else { glob_matches(&g.pattern.to_lowercase(), &name.to_lowercase()) })
            .max_by(|a, b| a.weight.cmp(&b.weight).then(a.pattern.len().cmp(&b.pattern.len())).then(b.mime.cmp(&a.mime)))
            .map(|g| g.mime.as_str())
    }
}

/// The aliases and parents of the types (`<data dir>/mime/aliases`, `<data dir>/mime/subclasses`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kin {
    aliases: Vec<(String, String)>,
    parents: Vec<(String, String)>,
}

impl Kin {
    /// The lists of `data_dirs` (a dir without them has none); the first dir's alias of a name wins.
    pub fn read(data_dirs: &[PathBuf]) -> Result<Kin> {
        let mut k = Kin::default();
        for dir in data_dirs {
            for (file, to) in [("aliases", &mut k.aliases), ("subclasses", &mut k.parents)] {
                let p = dir.join("mime").join(file);
                let text = match std::fs::read_to_string(&p) {
                    Ok(t) => t,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(Error::io(&e, &p)),
                };
                to.extend(pairs(&text));
            }
        }
        Ok(k)
    }

    /// The type an alias stands for (the name itself where it is none).
    pub fn unalias<'a>(&'a self, mime: &'a str) -> &'a str {
        self.aliases.iter().find(|(a, _)| a == mime).map_or(mime, |(_, t)| t.as_str())
    }

    /// `mime` (unaliased) and its parents, the nearest first, each once.
    pub fn lineage(&self, mime: &str) -> Vec<String> {
        let mut out = vec![self.unalias(mime).to_string()];
        let mut i = 0;
        while i < out.len() {
            let found: Vec<String> = self.parents.iter().filter(|(t, _)| *t == out[i]).map(|(_, p)| self.unalias(p).to_string()).collect();
            for p in found {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
            i += 1;
        }
        out
    }
}

/// The `a b` lines of an aliases or subclasses list (comments and lines that do not read carry none).
fn pairs(text: &str) -> impl Iterator<Item = (String, String)> + '_ {
    text.lines().filter(|l| !l.starts_with('#')).filter_map(|l| {
        let mut f = l.split_whitespace();
        let (a, b) = (f.next()?, f.next()?);
        f.next().is_none().then(|| (a.to_string(), b.to_string()))
    })
}

/// fnmatch without flags: `*`, `?` and `[...]` (with `!` for "not" and `a-z` ranges). Iterative: a `*` is tried
/// again one character further only from the last one, so a pattern with many never takes exponential time.
/// Wave 62: the file dialog's filters match with it too (the portal's globs are case-sensitive, as this is).
pub fn glob_matches(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut pi, mut ni) = (0, 0);
    // The pattern after the last `*` and the name position it was tried at.
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if p.get(pi) == Some(&'*') {
            pi += 1;
            star = Some((pi, ni));
            continue;
        }
        if let Some(next) = one(&p, pi, n[ni]) {
            pi = next;
            ni += 1;
            continue;
        }
        match star {
            Some((sp, sn)) => {
                star = Some((sp, sn + 1));
                pi = sp;
                ni = sn + 1;
            }
            None => return false,
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Whether the pattern element at `pi` (not a `*`) matches `c`: the index after it if so.
fn one(p: &[char], pi: usize, c: char) -> Option<usize> {
    match p.get(pi)? {
        '?' => Some(pi + 1),
        '[' => match class(&p[pi + 1..]) {
            Some((negate, set, len)) => (in_class(set, c) != negate).then_some(pi + 1 + len),
            // An unclosed bracket is a plain character.
            None => (c == '[').then_some(pi + 1),
        },
        x => (*x == c).then_some(pi + 1),
    }
}

/// A bracket class after its `[`: whether it is negated, its set, and its length up to and with its `]`.
fn class(p: &[char]) -> Option<(bool, &[char], usize)> {
    let negate = p.first() == Some(&'!');
    let body = if negate { &p[1..] } else { p };
    // A `]` right after the opening is a member, not the end.
    let end = body.iter().skip(1).position(|c| *c == ']')? + 1;
    Some((negate, &body[..end], end + 1 + usize::from(negate)))
}

fn in_class(set: &[char], c: char) -> bool {
    let mut i = 0;
    while i < set.len() {
        if i + 2 < set.len() && set[i + 1] == '-' {
            if (set[i]..=set[i + 2]).contains(&c) {
                return true;
            }
            i += 3;
        } else {
            if set[i] == c {
                return true;
            }
            i += 1;
        }
    }
    false
}

/// The person's data dirs from this process's XDG_DATA_HOME and XDG_DATA_DIRS. `home` is passed, not read from
/// HOME: V2 starts bitscomp's file view with HOME=/, and its home is the person's /data/home/<uid>.
pub fn data_dirs_of_env(home: &Path) -> Vec<PathBuf> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    data_dirs(home, var("XDG_DATA_HOME").as_deref(), var("XDG_DATA_DIRS").as_deref())
}

/// XDG_DATA_HOME (else `$HOME/.local/share`) and XDG_DATA_DIRS (else /usr/local/share and /usr/share).
fn data_dirs(home: &Path, data_home: Option<&str>, data_dirs: Option<&str>) -> Vec<PathBuf> {
    let mut v = vec![data_home.filter(|d| d.starts_with('/')).map_or_else(|| home.join(".local/share"), PathBuf::from)];
    let dirs = data_dirs.filter(|d| !d.is_empty()).unwrap_or("/usr/local/share:/usr/share");
    v.extend(dirs.split(':').filter(|d| d.starts_with('/')).map(PathBuf::from));
    v
}
