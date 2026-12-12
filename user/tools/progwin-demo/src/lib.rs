//! FP-1's test program: the window `progwin-demo` shows progwin's sample (every part once, in neutral words) and
//! answers each event with its echo line in the window's last text part and on stdout. A toggle, a tab, a row
//! follow the click, so a click shows on the part that was clicked; "Alle löschen" asks its question again.

#![forbid(unsafe_code)]

use std::io::Write;

use progwin::{Event, Look, Node, Role};

/// The window's id (`X-BitsOS-Window` of progwin-demo.desktop).
pub const WINDOW: &str = "progwin-demo";

/// The look before any event.
pub fn first() -> Look {
    progwin::sample::look("Noch nichts geschehen.")
}

/// The parts that change for event `e` in `look` (the echo first); the caller sends them as patches.
pub fn patches(look: &Look, e: &Event) -> Vec<Node> {
    let mut out = vec![Node::Text { id: "echo".into(), text: progwin::sample::echo_line(e), role: Role::Muted }];
    let found = |id: &str| look.root.find(id).cloned();
    let changed = match e {
        Event::Toggled { id, on } => found(id).map(|mut n| {
            if let Node::Toggle { on: o, .. } = &mut n {
                *o = *on;
            }
            n
        }),
        Event::TabChosen { id, index } => found(id).map(|mut n| {
            if let Node::Tabs { chosen, .. } | Node::Side { chosen, .. } = &mut n {
                *chosen = *index;
            }
            n
        }),
        Event::RowChosen { id, row } => found(id).map(|mut n| {
            if let Node::List { selected, .. } = &mut n {
                *selected = Some(*row);
            }
            n
        }),
        Event::Pressed { id } if id == "clear" => found("ask"),
        _ => None,
    };
    // A side bar holds the page: its patch carries the echo already.
    match changed {
        Some(mut n @ Node::Side { .. }) => match n.replace(out.remove(0)) {
            Ok(()) => out.push(n),
            // A side bar without the echo: both go.
            Err(echo) => out.extend([echo, n]),
        },
        Some(n) => out.push(n),
        None => {}
    }
    out
}

/// Runs the window on `c` until it is closed (Ok) or the line ends (Err with bitscomp's reason).
pub fn run(c: &mut progwin::Client, echo: &mut impl Write) -> Result<(), String> {
    c.look(&first())?;
    loop {
        let e = c.next()?;
        writeln!(echo, "{}", progwin::sample::echo_line(&e)).map_err(|err| format!("the echo: {err}"))?;
        if e == Event::Closed {
            return Ok(());
        }
        let shown = c.shown().ok_or("no look shown")?.clone();
        for p in patches(&shown, &e) {
            c.patch(&p)?;
        }
    }
}

#[cfg(test)]
mod tests;
