//! plan/KNOWN-REDS.md's table of records: the one reader and writer of it. A row is one known red (a test identity of
//! the register's form and a message pattern) with its class, owner lane, dates, counts, due wave and state. The tool
//! rewrites only the table's lines and the `Counted through:` line under it; every other line of the file (the rules,
//! the notes) is the desk's prose and stays as it is. A row line must be in the form `render_row` writes, so parsing
//! and writing the file again gives the same text.
use crate::testreg::id::TestId;
use crate::util::lane_range;

pub const FILE: &str = "plan/KNOWN-REDS.md";
pub const HEADER: &str = "| Test | Pattern | Class | Owner | First seen | Last seen | Red in gate | Green alone | Beside load | Green gates | Due | State |";
const RULE: &str = "|---|---|---|---|---|---|---|---|---|---|---|---|";
const COUNTED: &str = "Counted through: ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Red only beside other work: green alone 3 of 3 (rule C1).
    Load,
    Race,
    ProductBug,
    Environment,
}

impl Class {
    pub const ALL: [Class; 4] = [Class::Load, Class::Race, Class::ProductBug, Class::Environment];

    pub fn word(self) -> &'static str {
        match self {
            Class::Load => "load",
            Class::Race => "race",
            Class::ProductBug => "product bug",
            Class::Environment => "environment",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Seen in notes, never with a failing log here: becomes `open` at its first red.
    Watch,
    Open,
    /// Rule C1's proof is recorded: green alone 5 times, 3 of them beside load, since the last red.
    Proven,
    /// Proven, and green in 3 gates in a row.
    Closed,
    /// Proven or closed, then red again with the same pattern.
    Regressed,
}

impl State {
    pub const ALL: [State; 5] = [State::Watch, State::Open, State::Proven, State::Closed, State::Regressed];

    pub fn word(self) -> &'static str {
        match self {
            State::Watch => "watch",
            State::Open => "open",
            State::Proven => "proven",
            State::Closed => "closed",
            State::Regressed => "regressed",
        }
    }

    /// A row whose red still waits for its fix: it has a due wave.
    pub fn is_open(self) -> bool {
        matches!(self, State::Open | State::Regressed)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub test: TestId,
    /// What the red's message contains; `*` stands for any text (`matching::matches`).
    pub pattern: String,
    pub class: Class,
    /// A lane code of `util.rs` (lower case; written upper case, `desk` as it is).
    pub owner: String,
    /// `yyyy-mm-dd`; a watch row has none.
    pub first: Option<String>,
    pub last: Option<String>,
    /// Reds in gate runs (`RunKind::is_gate`) that matched the pattern, in all.
    pub red_in_gate: u32,
    /// Green alone since the test's last red; `beside_load` of them at the host load `life::BESIDE_LOAD` or more.
    pub green_alone: u32,
    pub beside_load: u32,
    /// Gates in a row where the test was green, since its last red.
    pub green_gates: u32,
    /// The wave the owner fixes it in.
    pub due: Option<u32>,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub rows: Vec<Row>,
    /// The newest run (its id) whose records are in the counts; runs up to it are never counted again.
    pub counted: Option<String>,
}

/// Where the table and its counted line are in the file's lines.
struct Spans {
    header: usize,
    end: usize,
    counted: usize,
}

fn spans(lines: &[&str]) -> Result<Spans, String> {
    let at = |i: usize| format!("{FILE}:{}", i + 1);
    let mut heads = lines.iter().enumerate().filter(|(_, l)| **l == HEADER).map(|(i, _)| i);
    let header = heads.next().ok_or_else(|| format!("{FILE}: no table header line `{HEADER}`"))?;
    if let Some(i) = heads.next() {
        return Err(format!("{}: a second table header", at(i)));
    }
    if lines.get(header + 1) != Some(&RULE) {
        return Err(format!("{}: want the rule line `{RULE}` under the header", at(header + 1)));
    }
    let end = (header + 2..lines.len()).find(|&i| !lines[i].starts_with('|')).unwrap_or(lines.len());
    let counted = (end..lines.len()).find(|&i| !lines[i].trim().is_empty());
    match counted {
        Some(i) if lines[i].starts_with(COUNTED) => Ok(Spans { header, end, counted: i }),
        _ => Err(format!("{}: want the line `{COUNTED}<run id>` (or `none`) right under the table", at(counted.unwrap_or(end)))),
    }
}

/// The cells of a row line, `\|` inside a cell kept as `|`.
fn cells(line: &str) -> Option<Vec<String>> {
    let inner = line.strip_prefix("| ")?.strip_suffix(" |")?;
    let mut out = vec![String::new()];
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                out.last_mut().expect("one cell at least").push('|');
                chars.next();
            }
            '|' => out.push(String::new()),
            c => out.last_mut().expect("one cell at least").push(c),
        }
    }
    Some(out.into_iter().map(|c| c.trim().to_string()).collect())
}

/// Whether `d` is a date `yyyy-mm-dd` (the table's cells and the start in a run's id).
pub fn is_date(d: &str) -> bool {
    let p: Vec<&str> = d.split('-').collect();
    p.len() == 3
        && p[0].len() == 4
        && p[1].len() == 2
        && p[2].len() == 2
        && p.iter().all(|x| x.bytes().all(|b| b.is_ascii_digit()))
        && (1..=12).contains(&p[1].parse::<u32>().expect("digits"))
        && (1..=31).contains(&p[2].parse::<u32>().expect("digits"))
}

fn date(cell: &str) -> Result<Option<String>, String> {
    if cell == "-" {
        return Ok(None);
    }
    if is_date(cell) { Ok(Some(cell.to_string())) } else { Err(format!("date {cell:?}: want yyyy-mm-dd or -")) }
}

fn count(cell: &str, what: &str) -> Result<u32, String> {
    cell.parse().map_err(|_| format!("{what} {cell:?}: want a count"))
}

fn row_of(c: &[String]) -> Result<Row, String> {
    if c.len() != 12 {
        return Err(format!("{} cells, want 12", c.len()));
    }
    let id = c[0].strip_prefix('`').and_then(|t| t.strip_suffix('`')).ok_or("the test in backticks")?;
    let test = TestId::parse(id)?;
    if c[1].is_empty() {
        return Err("an empty pattern (`*` is any message)".into());
    }
    let class = Class::ALL.into_iter().find(|k| k.word() == c[2]).ok_or_else(|| format!("class {:?}: want load, race, product bug or environment", c[2]))?;
    let owner = c[3].to_lowercase();
    if lane_range(&owner).is_none() {
        return Err(format!("owner {:?}: no lane code of util.rs", c[3]));
    }
    let state = State::ALL.into_iter().find(|s| s.word() == c[11]).ok_or_else(|| format!("state {:?}: want watch, open, proven, closed or regressed", c[11]))?;
    let due = match c[10].as_str() {
        "-" => None,
        d => Some(d.strip_prefix('W').and_then(|n| n.parse().ok()).ok_or_else(|| format!("due {d:?}: want W<wave> or -"))?),
    };
    let row = Row {
        test,
        pattern: c[1].clone(),
        class,
        owner,
        first: date(&c[4])?,
        last: date(&c[5])?,
        red_in_gate: count(&c[6], "red in gate")?,
        green_alone: count(&c[7], "green alone")?,
        beside_load: count(&c[8], "beside load")?,
        green_gates: count(&c[9], "green gates")?,
        due,
        state,
    };
    if state != State::Watch && (row.first.is_none() || row.last.is_none()) {
        return Err(format!("state {}: the row needs its first and last seen dates", state.word()));
    }
    if row.first > row.last && row.last.is_some() {
        return Err("first seen after last seen".into());
    }
    if matches!(state, State::Open | State::Regressed | State::Proven) && due.is_none() {
        return Err(format!("state {}: the row needs a due wave", state.word()));
    }
    if row.beside_load > row.green_alone {
        return Err("more green beside load than green alone".into());
    }
    Ok(row)
}

fn owner_cell(o: &str) -> String {
    if o == "desk" { o.to_string() } else { o.to_uppercase() }
}

pub fn render_row(r: &Row) -> String {
    let opt = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".into());
    let cells = [
        format!("`{}`", r.test),
        r.pattern.replace('|', "\\|"),
        r.class.word().to_string(),
        owner_cell(&r.owner),
        opt(&r.first),
        opt(&r.last),
        r.red_in_gate.to_string(),
        r.green_alone.to_string(),
        r.beside_load.to_string(),
        r.green_gates.to_string(),
        r.due.map_or("-".into(), |d| format!("W{d}")),
        r.state.word().to_string(),
    ];
    format!("| {} |", cells.join(" | "))
}

/// The table of the file's text. Every error names its line.
pub fn parse(text: &str) -> Result<Table, String> {
    let lines: Vec<&str> = text.lines().collect();
    let sp = spans(&lines)?;
    let mut rows: Vec<Row> = Vec::new();
    for (i, l) in lines.iter().enumerate().take(sp.end).skip(sp.header + 2) {
        let bad = |why: String| format!("{FILE}:{}: {why}: {l}", i + 1);
        let row = cells(l).ok_or_else(|| bad("want `| cell | ... |`".into())).and_then(|c| row_of(&c).map_err(bad))?;
        if render_row(&row) != *l {
            return Err(format!("{FILE}:{}: not in the table's form; it is written `{}`", i + 1, render_row(&row)));
        }
        if rows.iter().any(|r| r.test == row.test && r.pattern == row.pattern) {
            return Err(format!("{FILE}:{}: a second row of {} with the pattern {:?}", i + 1, row.test, row.pattern));
        }
        rows.push(row);
    }
    let c = lines[sp.counted][COUNTED.len()..].trim();
    let counted = match c {
        "none" => None,
        id if !id.is_empty() && !id.contains(' ') => Some(id.to_string()),
        _ => return Err(format!("{FILE}:{}: want `{COUNTED}<run id>` or `{COUNTED}none`", sp.counted + 1)),
    };
    Ok(Table { rows, counted })
}

/// `text` with its table and counted line replaced by `t`'s; every other line kept.
pub fn render(t: &Table, text: &str) -> Result<String, String> {
    let lines: Vec<&str> = text.lines().collect();
    let sp = spans(&lines)?;
    let mut out: Vec<String> = lines[..sp.header + 2].iter().map(|l| l.to_string()).collect();
    out.extend(t.rows.iter().map(render_row));
    out.extend(lines[sp.end..sp.counted].iter().map(|l| l.to_string()));
    out.push(format!("{COUNTED}{}", t.counted.as_deref().unwrap_or("none")));
    out.extend(lines[sp.counted + 1..].iter().map(|l| l.to_string()));
    let mut s = out.join("\n");
    if text.ends_with('\n') {
        s.push('\n');
    }
    Ok(s)
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
