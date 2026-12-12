//! The display fixtures' lines (`linuxseq/dcn/`, made by host/gaming-pc/gx-trace-dcn.py and gx-trace-dal.py), read
//! once here for the flip, its fake engine, the display's word to the power controller and the idle path (wave 58):
//!
//! - `load:<n> R|W NAME 0x<dword> 0x<value> [xN]`: a register access (`Line`, `rw`), `xN` the same access N times in
//!   a row (idle.txt's waits);
//! - `load:<n> M 0x<msg> 0x<argument> 0x<answer> 0x<value>|-`: a message of the display's mailbox (`Msg`, `msg`);
//! - `load:<n> S NAME 0x<dword> 0x<value> <why>`: a register of the display's state at a point (`state`);
//! - `# part <name>` starts a part (`part`); every other `#` line is a comment.

use alloc::string::String;

/// A register access: `write`, the register's name and BAR5 byte, the value, how many times in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line<'a> {
    pub write: bool,
    pub name: &'a str,
    pub byte: u32,
    pub value: u32,
    pub times: u32,
}

/// A message of the display's mailbox as the trace shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Msg {
    /// The `all` decode's line of the message's write.
    pub load: u32,
    pub msg: u16,
    pub arg: u32,
    pub answer: u32,
    /// The argument register after an OK, where Linux read it.
    pub value: Option<u32>,
}

fn hex(s: Option<&str>) -> Option<u32> {
    s.and_then(|s| u32::from_str_radix(s.strip_prefix("0x")?, 16).ok())
}

fn load(s: Option<&str>) -> Option<u32> {
    s?.strip_prefix("load:")?.parse().ok()
}

/// The `all` decode's line a fixture line names (`load:<n>`), None for a line without one.
pub fn load_of(l: &str) -> Option<u32> {
    load(l.split_whitespace().next())
}

/// A register access line, None for any other (a word after the value that is no `xN` too).
pub fn rw(l: &str) -> Option<Line<'_>> {
    let mut t = l.split_whitespace();
    t.next().filter(|w| !w.starts_with('#'))?;
    let write = match t.next()? {
        "W" => true,
        "R" => false,
        _ => return None,
    };
    let name = t.next()?;
    let (byte, value) = (hex(t.next())? * 4, hex(t.next())?);
    let times = match t.next() {
        None => 1,
        Some(x) => x.strip_prefix('x')?.parse().ok().filter(|n| *n > 0)?,
    };
    t.next().is_none().then_some(Line { write, name, byte, value, times })
}

/// A message line, None for any other.
pub fn msg(l: &str) -> Option<Msg> {
    let mut t = l.split_whitespace();
    let at = load(t.next())?;
    (t.next()? == "M").then_some(())?;
    let msg = u16::try_from(hex(t.next())?).ok()?;
    let (arg, answer) = (hex(t.next())?, hex(t.next())?);
    let value = match t.next()? {
        "-" => None,
        v => Some(hex(Some(v))?),
    };
    Some(Msg { load: at, msg, arg, answer, value })
}

/// A state line: (name, BAR5 byte, value).
pub fn state(l: &str) -> Option<(&str, u32, u32)> {
    let mut t = l.split_whitespace();
    load(t.next())?;
    (t.next()? == "S").then_some(())?;
    let name = t.next()?;
    Some((name, hex(t.next())? * 4, hex(t.next())?))
}

/// The lines of `text` that are no comment.
pub fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|l| !l.starts_with('#'))
}

/// The lines of the part `name` (to the next part), comments left out; Err when the fixture has no such part.
pub fn part<'a>(text: &'a str, name: &str) -> Result<impl Iterator<Item = &'a str> + 'a, String> {
    let head = alloc::format!("# part {name}");
    let mut all = text.lines();
    all.by_ref().find(|l| *l == head).ok_or_else(|| alloc::format!("the fixture has no part {name}"))?;
    Ok(all.take_while(|l| !l.starts_with("# part ")).filter(|l| !l.starts_with('#')))
}
