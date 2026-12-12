//! PK-L1a: a `.desktop` file reader after the Desktop Entry Specification 1.5
//! (specifications.freedesktop.org/desktop-entry-spec/1.5): groups, `Type=Application` only, the German name first,
//! `Exec` with its quoting and field codes, `MimeType` for the file view's "Öffnen mit". Pure (the caller reads the
//! file and checks `TryExec`); a hostile file is refused with a reason, never a panic: at most `MAX_BYTES` and
//! `MAX_LINES`, UTF-8 only. Shared by bitscomp's program library and the file view's engine (bitsfiles).

pub const MAX_BYTES: usize = 64 * 1024;
pub const MAX_LINES: usize = 4096;
/// The desktop name BitsOS answers to in `OnlyShowIn`/`NotShowIn`.
pub const DESKTOP: &str = "BitsOS";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopEntry {
    pub name: String,
    pub generic: String,
    pub comment: String,
    pub icon: String,
    /// `Exec` split into arguments, field codes expanded, the file codes dropped.
    pub exec: Vec<String>,
    /// `Exec` with its string escapes undone, for `exec_with` (the file codes kept).
    pub exec_line: String,
    /// The file's own path (`%k`).
    pub location: String,
    /// `MimeType`: the types the program opens.
    pub mime_types: Vec<String>,
    pub try_exec: String,
    pub terminal: bool,
    pub no_display: bool,
    pub hidden: bool,
    pub categories: Vec<String>,
    pub keywords: Vec<String>,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    pub wm_class: String,
    /// `Actions` (read, not shown yet).
    pub actions: Vec<String>,
    /// FP-1 `X-BitsOS-Window`: the program draws a program window of this id through bitscomp (FP-1's spec
    /// 2.1); empty: none, or a value that is no window id (a warning says so).
    pub window: String,
    /// FP-1 `X-BitsOS-Serve`: the arguments bitscomp starts the program with as the session's service; empty: none.
    pub serve: Vec<String>,
    /// What was read leniently (a bad key skipped, a boolean that is not true/false read as false): event lines.
    pub warnings: Vec<String>,
}

impl DesktopEntry {
    /// Why the entry is not shown in BitsOS's library, if it is not (`TryExec` is the caller's check).
    pub fn not_shown(&self) -> Option<&'static str> {
        if self.hidden {
            Some("Hidden=true")
        } else if self.no_display {
            Some("NoDisplay=true")
        } else if !self.only_show_in.is_empty() && !self.only_show_in.iter().any(|d| d == DESKTOP) {
            Some("OnlyShowIn without BitsOS")
        } else if self.not_show_in.iter().any(|d| d == DESKTOP) {
            Some("NotShowIn=BitsOS")
        } else {
            None
        }
    }

    /// The arguments that open `files`: the file codes `%f %u` (the first file) and `%F %U` (all of them) filled
    /// in with the paths. Unlike glib, which hands `%u %U` a `file://` URI, a URL code gets the path too: the spec
    /// allows a path for a local file ("either be passed as file: URLs or as file path"), and a path reaches the
    /// program as it is, with no URI escaping that could differ from glib's. None: the Exec takes no file, so the
    /// program cannot open one.
    pub fn exec_with(&self, files: &[String]) -> Result<Option<Vec<String>>, String> {
        let mut w = Words::new(&self.icon, &self.name, &self.location, Some(files));
        let args = w.read(&self.exec_line)?;
        Ok(w.took_file.then_some(args))
    }
}

/// Parses a whole file's bytes; `location` is its path (`%k`).
pub fn parse(bytes: &[u8], location: &str) -> Result<DesktopEntry, String> {
    if bytes.len() > MAX_BYTES {
        return Err(format!("larger than {} KiB", MAX_BYTES / 1024));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| format!("not UTF-8 (byte {})", e.valid_up_to()))?;
    let mut warnings = Vec::new();
    let main = main_group(text, &mut warnings)?;
    let get = |k: &str| main.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
    let local = |k: &str| {
        ["de_DE", "de"].iter().find_map(|l| get(&format!("{k}[{l}]"))).or_else(|| get(k)).map(unescape)
    };
    match get("Type") {
        Some("Application") => {}
        Some(t) => return Err(format!("Type={t}, not an application")),
        None => return Err("no Type".into()),
    }
    let name = local("Name").filter(|n| !n.trim().is_empty()).ok_or("no Name")?;
    // The spec says `true`/`false`; `False` (seen in the wild: Ghidra's file) is read as well; anything else is
    // false with a warning (one sloppy line does not take the program out of the library).
    let mut boolean = |k: &str| match get(k).map(str::to_ascii_lowercase).as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(v) => {
            warnings.push(format!("{k}={v} is not true or false: read as false"));
            false
        }
    };
    let (terminal, no_display, hidden) = (boolean("Terminal"), boolean("NoDisplay"), boolean("Hidden"));
    let list = |k: &str| get(k).map(split_list).unwrap_or_default();
    let mut e = DesktopEntry {
        generic: local("GenericName").unwrap_or_default(),
        comment: local("Comment").unwrap_or_default(),
        icon: get("Icon").map(unescape).unwrap_or_default(),
        try_exec: get("TryExec").map(unescape).unwrap_or_default(),
        terminal,
        no_display,
        hidden,
        categories: list("Categories"),
        keywords: ["Keywords[de_DE]", "Keywords[de]", "Keywords"].iter().find_map(|k| get(k)).map(split_list).unwrap_or_default(),
        only_show_in: list("OnlyShowIn"),
        not_show_in: list("NotShowIn"),
        wm_class: get("StartupWMClass").map(unescape).unwrap_or_default(),
        actions: list("Actions"),
        mime_types: list("MimeType"),
        window: String::new(),
        serve: Vec::new(),
        location: location.to_string(),
        name,
        exec: Vec::new(),
        exec_line: String::new(),
        warnings,
    };
    e.window = get(WINDOW_KEY).map_or_else(String::new, |v| match unescape(v) {
        v if window_id_ok(&v) => v,
        v => {
            e.warnings.push(format!("{WINDOW_KEY}={:?} is no window id (a-z 0-9 . _ -, at most {MAX_WINDOW_ID} bytes): ignored", v.chars().take(64).collect::<String>()));
            String::new()
        }
    });
    e.serve = match get(SERVE_KEY).map(|v| serve_args(&unescape(v))) {
        None => Vec::new(),
        Some(Ok(a)) => a,
        Some(Err(why)) => {
            e.warnings.push(format!("{SERVE_KEY}: {why}: ignored"));
            Vec::new()
        }
    };
    e.exec_line = unescape(get("Exec").ok_or("no Exec")?);
    e.exec = exec_args(&e.exec_line, &e.icon, &e.name, location)?;
    if e.exec.is_empty() {
        return Err("Exec names no program".into());
    }
    Ok(e)
}

/// FP-1's keys of a program with a window of its own (FP-1's spec, section 2.1).
pub const WINDOW_KEY: &str = "X-BitsOS-Window";
pub const SERVE_KEY: &str = "X-BitsOS-Serve";
pub const MAX_WINDOW_ID: usize = 64;

/// Whether `id` may name a program window: lower-case letters, digits, `.`, `_`, `-`, beginning with a letter or a
/// digit, at most `MAX_WINDOW_ID` bytes. It is also the name of the program's data folder (`/data/appdata/<id>`),
/// so it is never `.`, `..` or a path.
pub fn window_id_ok(id: &str) -> bool {
    id.len() <= MAX_WINDOW_ID
        && id.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
}

/// `X-BitsOS-Serve`'s value as arguments: words split at spaces, no quoting and no field codes (the service gets
/// no files), at most 16 words of at most 256 bytes.
fn serve_args(v: &str) -> Result<Vec<String>, String> {
    let words: Vec<String> = v.split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        return Err("no arguments".into());
    }
    if words.len() > 16 || words.iter().any(|w| w.len() > 256) {
        return Err("more than 16 words or a word over 256 bytes".into());
    }
    if let Some(w) = words.iter().find(|w| w.chars().any(|c| c.is_control() || matches!(c, '%' | '"' | '\'' | '\\'))) {
        return Err(format!("{:?} holds a field code, a quote or a control character", w.chars().take(64).collect::<String>()));
    }
    Ok(words)
}

/// The `[Desktop Entry]` group's keys (first value of a key given twice); every line is checked. A bad key is
/// skipped with a warning (real files have sloppy lines in action and X- groups); a broken structure refuses the file.
fn main_group(text: &str, warnings: &mut Vec<String>) -> Result<Vec<(String, String)>, String> {
    let mut group: Option<&str> = None;
    let mut seen_main = false;
    let mut keys = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        if n >= MAX_LINES {
            return Err(format!("more than {MAX_LINES} lines"));
        }
        let line = raw.trim_end_matches('\r');
        let t = line.trim_start();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(g) = t.strip_prefix('[') {
            let g = g.trim_end().strip_suffix(']').ok_or_else(|| format!("line {}: an unclosed group header", n + 1))?;
            if g.contains(['[', ']']) || g.chars().any(char::is_control) {
                return Err(format!("line {}: a bad group name", n + 1));
            }
            if group.is_none() && g != "Desktop Entry" {
                return Err(format!("the first group is [{g}], not [Desktop Entry]"));
            }
            if g == "Desktop Entry" && seen_main {
                return Err("[Desktop Entry] twice".into());
            }
            seen_main |= g == "Desktop Entry";
            group = Some(g);
            continue;
        }
        let Some(g) = group else { return Err(format!("line {}: a key before any group", n + 1)) };
        let (k, v) = t.split_once('=').ok_or_else(|| format!("line {}: neither a key nor a group", n + 1))?;
        let k = k.trim_end();
        let base = k.split('[').next().unwrap_or("");
        let key_ok = !base.is_empty() && base.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && (base.len() == k.len() || k.ends_with(']'));
        if !key_ok {
            warnings.push(format!("line {}: a bad key {:?} skipped", n + 1, k.chars().take(64).collect::<String>()));
            continue;
        }
        if g == "Desktop Entry" && !keys.iter().any(|(key, _): &(String, String)| key == k) {
            keys.push((k.to_string(), v.trim_start().to_string()));
        }
    }
    if !seen_main {
        return Err("no [Desktop Entry] group".into());
    }
    Ok(keys)
}

/// The string escapes of a value (`\s \n \t \r \\`); an unknown escape keeps its backslash (the Exec layer reads it).
pub fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// A `;`-separated list (`\;` is a literal `;`), empty parts left out.
pub fn split_list(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut it = v.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some(';') => cur.push(';'),
                Some(o) => {
                    cur.push('\\');
                    cur.push(o);
                }
                None => cur.push('\\'),
            },
            ';' => {
                let p = unescape(cur.trim());
                if !p.is_empty() {
                    out.push(p);
                }
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    let p = unescape(cur.trim());
    if !p.is_empty() {
        out.push(p);
    }
    out
}

/// `Exec` (string escapes already undone) into arguments: double quotes with `\" \` \$ \\` inside them, the field
/// codes (`%f %F %u %U` and the deprecated `%d %D %n %N %v %m` dropped, `%i` = `--icon ICON`, `%c` = the name, `%k`
/// = the file's location, `%%` = `%`; inside quotes too, as glib reads them); an unknown code outside quotes or an
/// unterminated quote is refused.
pub fn exec_args(exec: &str, icon: &str, name: &str, location: &str) -> Result<Vec<String>, String> {
    Words::new(icon, name, location, None).read(exec)
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// `s` as one word for a POSIX shell: in single quotes, a `'` in it as `'\''` (glib's g_shell_quote).
fn shell_quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// An Exec line while it is read: the arguments so far, the word being read, and what the field codes expand to.
struct Words<'a> {
    out: Vec<String>,
    cur: String,
    /// A word exists once a quote opened it or a character went in (`""` is an empty argument).
    word: bool,
    /// Whether the word was only a dropped field code (then no argument is left of it).
    only_code: bool,
    icon: &'a str,
    name: &'a str,
    location: &'a str,
    /// The files the file codes stand for (`exec_with`); None drops the codes (`exec_args`).
    files: Option<&'a [String]>,
    /// Whether a file code was met.
    took_file: bool,
}

impl<'a> Words<'a> {
    fn new(icon: &'a str, name: &'a str, location: &'a str, files: Option<&'a [String]>) -> Words<'a> {
        Words { out: Vec::new(), cur: String::new(), word: false, only_code: false, icon, name, location, files, took_file: false }
    }

    /// The whole line into arguments.
    fn read(&mut self, exec: &str) -> Result<Vec<String>, String> {
        let mut it = exec.chars().peekable();
        while let Some(c) = it.next() {
            match c {
                ' ' | '\t' | '\n' => self.finish(),
                '"' => self.quoted(&mut it)?,
                '%' => self.code(it.next().ok_or("Exec: a lone % at the end")?)?,
                '\\' => {
                    // Outside quotes the spec wants reserved characters quoted; a backslash keeps the next one as is.
                    if let Some(n) = it.next() {
                        self.cur.push(n);
                    }
                    self.word = true;
                    self.only_code = false;
                }
                o => {
                    self.cur.push(o);
                    self.word = true;
                    self.only_code = false;
                }
            }
        }
        self.finish();
        Ok(std::mem::take(&mut self.out))
    }

    /// A file code (`%f %F %u %U`): with files, the first (`one`) or all of them; the arguments they make.
    fn file_code(&mut self, all: bool) -> Option<Vec<String>> {
        self.took_file = true;
        let files = self.files?;
        Some(if all { files.to_vec() } else { files.iter().take(1).cloned().collect() })
    }

    fn finish(&mut self) {
        if self.word && !(self.only_code && self.cur.is_empty()) {
            self.out.push(std::mem::take(&mut self.cur));
        }
        self.cur.clear();
        self.word = false;
        self.only_code = false;
    }

    /// A quoted part, its opening quote read already.
    fn quoted(&mut self, it: &mut Chars) -> Result<(), String> {
        let (mut any, mut dropped) = (false, false);
        loop {
            match it.next() {
                None => return Err("Exec: an unterminated quote".into()),
                Some('"') => break,
                Some('\\') => match it.next() {
                    Some(e @ ('"' | '`' | '$' | '\\')) => {
                        self.cur.push(e);
                        any = true;
                    }
                    Some(o) => {
                        self.cur.push('\\');
                        self.cur.push(o);
                        any = true;
                    }
                    None => return Err("Exec: an unterminated quote".into()),
                },
                Some('%') => self.quoted_code(it, &mut any, &mut dropped),
                Some(o) => {
                    self.cur.push(o);
                    any = true;
                }
            }
        }
        // `""` is an empty argument; `"%U"` alone leaves none, like `%U` outside quotes.
        if any || !dropped {
            self.only_code = false;
        } else {
            self.only_code = !self.word || self.only_code;
        }
        self.word = true;
        Ok(())
    }

    /// The spec forbids field codes inside quotes; real files have them (`sh -c "x %U"`), and glib reads them
    /// there too: dropped or expanded as outside, an unknown one kept as it is.
    fn quoted_code(&mut self, it: &mut Chars, any: &mut bool, dropped: &mut bool) {
        match it.peek().copied() {
            Some('%') => {
                it.next();
                self.cur.push('%');
                *any = true;
            }
            Some(c @ ('f' | 'F' | 'u' | 'U')) => {
                it.next();
                match self.file_code(matches!(c, 'F' | 'U')) {
                    // Inside quotes the files stay one argument, separated by spaces, each quoted for a shell as
                    // glib's g_shell_quote does before it reads the line: `sh -c "x %f"` hands sh a name as one
                    // word, never as code (`$(..)`, `;` in a downloaded file's name).
                    Some(files) if !files.is_empty() => {
                        self.cur.push_str(&files.iter().map(|f| shell_quoted(f)).collect::<Vec<_>>().join(" "));
                        *any = true;
                    }
                    _ => *dropped = true,
                }
            }
            Some('d' | 'D' | 'n' | 'N' | 'v' | 'm') => {
                it.next();
                *dropped = true;
            }
            Some('i') => {
                it.next();
                if !self.icon.is_empty() {
                    self.cur.push_str("--icon ");
                    self.cur.push_str(self.icon);
                    *any = true;
                }
            }
            Some('c') => {
                it.next();
                self.cur.push_str(self.name);
                *any = true;
            }
            Some('k') => {
                it.next();
                self.cur.push_str(self.location);
                *any = true;
            }
            _ => {
                self.cur.push('%');
                *any = true;
            }
        }
    }

    /// A field code outside quotes, its % read already.
    fn code(&mut self, code: char) -> Result<(), String> {
        match code {
            '%' => {
                self.cur.push('%');
                self.word = true;
            }
            c @ ('f' | 'F' | 'u' | 'U') => match self.file_code(matches!(c, 'F' | 'U')).as_deref() {
                Some([first, rest @ ..]) => {
                    // The first joins the word the code stands in; further files are arguments of their own.
                    self.cur.push_str(first);
                    self.word = true;
                    self.only_code = false;
                    for f in rest {
                        self.finish();
                        self.out.push(f.clone());
                    }
                }
                _ => {
                    self.only_code = !self.word || self.only_code;
                    self.word = true;
                }
            },
            'd' | 'D' | 'n' | 'N' | 'v' | 'm' => {
                self.only_code = !self.word || self.only_code;
                self.word = true;
            }
            'i' => {
                if !self.icon.is_empty() {
                    self.finish();
                    self.out.push("--icon".into());
                    self.out.push(self.icon.into());
                }
            }
            'c' => {
                self.cur.push_str(self.name);
                self.word = true;
            }
            'k' => {
                self.cur.push_str(self.location);
                self.word = true;
            }
            o => return Err(format!("Exec: an unknown field code %{o}")),
        }
        Ok(())
    }
}
