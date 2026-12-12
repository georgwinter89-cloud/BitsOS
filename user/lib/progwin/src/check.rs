//! The limits a look must keep, checked at both ends (the client before it sends, bitscomp before it lays anything
//! out): a program must not be able to freeze bitscomp's loop or fill its memory. Each number says why it is that.

use crate::look::{Look, Node, Source};

/// The deepest nesting: a window of columns in cards in a side bar's page is six deep; twenty-four leaves room.
pub const MAX_DEPTH: usize = 24;
/// Parts in one look besides list rows: a full window of controls is a few hundred.
pub const MAX_PARTS: usize = 4096;
/// List rows in one look, all lists together: a long list is virtualised, but every row is held in bitscomp's
/// memory (about 100 bytes each) and parsed on its loop (measured: FP-1's spec, section 2.1).
pub const MAX_ROWS: usize = 100_000;
/// Bytes of one text (a paragraph, a row, a label); the window shows a screen of it, not a book.
pub const MAX_TEXT: usize = 4096;
/// Bytes of an id: a name, not a payload.
pub const MAX_ID: usize = 64;
/// Tabs of a tab bar, items of a side bar.
pub const MAX_CHOICES: usize = 64;
/// Pictures in one look (each one decoded and held in bitscomp's memory).
pub const MAX_IMAGES: usize = 32;
/// Bytes of one picture sent as bytes (Georg 07.12., FP-1's spec, section 2.1).
pub const MAX_IMAGE: usize = 4 << 20;

/// Whether `id` may name a part: letters, digits, `.`, `_`, `-`, at most `MAX_ID` bytes.
pub fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn text(what: &str, id: &str, t: &str, lines: bool) -> Result<(), String> {
    if t.len() > MAX_TEXT {
        return Err(format!("{what} of part {id} is {} bytes long (at most {MAX_TEXT})", t.len()));
    }
    if t.chars().any(|c| c.is_control() && !(lines && c == '\n')) {
        return Err(format!("{what} of part {id} holds a control character"));
    }
    Ok(())
}

/// The bytes of a picture sent as base64, when they fit `MAX_IMAGE`.
pub fn image_bytes(id: &str, b64: &str) -> Result<Vec<u8>, String> {
    if b64.len() > MAX_IMAGE.div_ceil(3) * 4 {
        return Err(format!("the picture of part {id} is larger than {} MiB", MAX_IMAGE >> 20));
    }
    let b = bitsact::base64::decode(b64).map_err(|e| format!("the picture of part {id}: {e}"))?;
    if b.len() > MAX_IMAGE {
        return Err(format!("the picture of part {id} is larger than {} MiB", MAX_IMAGE >> 20));
    }
    Ok(b)
}

/// A picture's file below the program's data folder: a relative path that never climbs out of it.
pub fn image_path_ok(p: &str) -> bool {
    !p.is_empty() && p.len() <= MAX_TEXT && !p.starts_with('/') && !p.split('/').any(|c| c == "..") && !p.chars().any(char::is_control)
}

fn choice(id: &str, n: usize, chosen: u32, what: &str) -> Result<(), String> {
    if n > MAX_CHOICES {
        return Err(format!("part {id} has {n} {what} (at most {MAX_CHOICES})"));
    }
    if (chosen as usize) >= n.max(1) {
        return Err(format!("part {id} chooses {what} {chosen} of {n}"));
    }
    Ok(())
}

/// One part's own fields.
fn part(n: &Node, rows: &mut usize, images: &mut usize, confirms: &mut usize) -> Result<(), String> {
    let id = n.id();
    match n {
        Node::Column { .. } | Node::Row { .. } | Node::Scroll { .. } | Node::Card { .. } => Ok(()),
        Node::Heading { text: t, .. } | Node::Badge { text: t, .. } | Node::Button { text: t, .. } => text("the text", id, t, false),
        Node::Text { text: t, .. } => text("the text", id, t, true),
        Node::Number { value, unit, label, .. } => [value, unit, label].iter().try_for_each(|t| text("a text", id, t, false)),
        Node::IconButton { label, .. } | Node::Toggle { label, .. } => text("the label", id, label, false),
        Node::Field { label, text: t, hint, .. } => [label, t, hint].iter().try_for_each(|t| text("a text", id, t, false)),
        Node::List { rows: r, selected, .. } => {
            *rows += r.len();
            if *rows > MAX_ROWS {
                return Err(format!("the look has more than {MAX_ROWS} list rows"));
            }
            if let Some(s) = selected.filter(|s| *s as usize >= r.len()) {
                return Err(format!("list {id} selects row {s} of {}", r.len()));
            }
            r.iter().try_for_each(|r| [&r.text, &r.detail, &r.badge].iter().try_for_each(|t| text("a row", id, t, false)))
        }
        Node::Tabs { tabs: items, chosen, .. } | Node::Side { items, chosen, .. } => {
            choice(id, items.len(), *chosen, "items")?;
            items.iter().try_for_each(|t| text("an item", id, t, false))
        }
        Node::Image { source, alt, .. } => {
            *images += 1;
            if *images > MAX_IMAGES {
                return Err(format!("the look has more than {MAX_IMAGES} pictures"));
            }
            text("the alt text", id, alt, false)?;
            match source {
                Source::File(p) if !image_path_ok(p) => Err(format!("the picture of part {id} is no path inside the program's folder")),
                Source::File(_) => Ok(()),
                Source::Bytes(b) => image_bytes(id, b).map(drop),
            }
        }
        Node::Progress { permille, label, .. } => {
            if *permille > 1000 {
                return Err(format!("progress {id} is at {permille} of 1000"));
            }
            text("the label", id, label, false)
        }
        Node::Empty { title, text: t, .. } => {
            text("the title", id, title, false)?;
            text("the text", id, t, true)
        }
        Node::Confirm { title, lines, ok, .. } => {
            *confirms += 1;
            if *confirms > 1 {
                return Err("the look has more than one confirm dialog".into());
            }
            if lines.len() > 16 {
                return Err(format!("confirm dialog {id} has {} lines (at most 16)", lines.len()));
            }
            [title, ok].into_iter().chain(lines).try_for_each(|t| text("a text", id, t, false))
        }
    }
}

/// Whether `look` keeps every limit and its ids are unique; the reason when not.
pub fn check(look: &Look) -> Result<(), String> {
    let mut ids = std::collections::HashSet::new();
    let (mut parts, mut rows, mut images, mut confirms) = (0usize, 0usize, 0usize, 0usize);
    let mut err: Option<String> = None;
    look.root.walk(&mut |n, depth| {
        if err.is_some() {
            return;
        }
        parts += 1;
        let r = if depth >= MAX_DEPTH {
            Err(format!("part {} is nested {} deep (at most {MAX_DEPTH})", n.id(), depth + 1))
        } else if parts > MAX_PARTS {
            Err(format!("the look has more than {MAX_PARTS} parts"))
        } else if !id_ok(n.id()) {
            Err(format!("{:?} is no part id (letters, digits, . _ -, at most {MAX_ID} bytes)", n.id().chars().take(MAX_ID).collect::<String>()))
        } else if !ids.insert(n.id()) {
            Err(format!("the id {} is given twice", n.id()))
        } else {
            part(n, &mut rows, &mut images, &mut confirms)
        };
        err = r.err();
    });
    err.map_or(Ok(()), Err)
}
