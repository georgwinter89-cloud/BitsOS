//! /etc/sudoers as far as BitsOS writes it (init, from initlib::SUDOERS): Arch's two rules `root ALL=(ALL:ALL) ALL`
//! and `%wheel ALL=(ALL:ALL) ALL`. A rule names a user or a %group, the host, the run-as list and the commands;
//! here host, run-as and commands are ALL, optionally `NOPASSWD:`. A line of another form is a parse error as sudo
//! reports it, and then sudo refuses everything ("no valid sudoers sources found"), never guesses.

use crate::users::{Group, User};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    User(String),
    Group(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub who: Who,
    /// The run-as text as `sudo -l` shows it: "ALL : ALL" or "ALL".
    pub runas: String,
    pub nopasswd: bool,
}

/// The rules, or the first line (1-based) that is not one.
pub fn parse(text: &str) -> Result<Vec<Rule>, usize> {
    let mut rules = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        rules.push(rule(line).ok_or(i + 1)?);
    }
    Ok(rules)
}

fn rule(line: &str) -> Option<Rule> {
    let (who, rest) = line.split_once(char::is_whitespace)?;
    let who = match who.strip_prefix('%') {
        Some(g) if !g.is_empty() => Who::Group(g.into()),
        Some(_) => return None,
        None => Who::User(who.into()),
    };
    let rest: String = rest.split_whitespace().collect::<Vec<_>>().join(" ");
    let rest = rest.strip_prefix("ALL")?.trim_start().strip_prefix('=')?.trim_start();
    let (runas, rest) = rest.strip_prefix('(')?.split_once(')')?;
    let parts: Vec<&str> = runas.split(':').map(str::trim).collect();
    let runas = match parts[..] {
        ["ALL"] => "ALL".to_string(),
        ["ALL", "ALL"] => "ALL : ALL".to_string(),
        _ => return None,
    };
    let rest = rest.trim();
    let (nopasswd, cmd) = match rest.strip_prefix("NOPASSWD:") {
        Some(c) => (true, c.trim()),
        None => (false, rest),
    };
    (cmd == "ALL").then_some(Rule { who, runas, nopasswd })
}

/// The rules that let `user` (with the groups the account files give) run commands.
pub fn matching<'a>(rules: &'a [Rule], user: &User, groups: &[Group]) -> Vec<&'a Rule> {
    rules
        .iter()
        .filter(|r| match &r.who {
            Who::User(n) => *n == user.name,
            Who::Group(g) => groups.iter().any(|x| x.name == *g && (x.gid == user.gid || x.members.iter().any(|m| *m == user.name))),
        })
        .collect()
}
