//! One of every part, in neutral words, and the test program's echo of every event: the test program shows this
//! window, and the wire tests of both ends go through it, so a part added to the types without being added here
//! fails `every_kind_is_in_the_sample` (the kinds are counted from the types' own lists).

use crate::look::{Icon, ListRow, Look, Node, Role, Source};
use crate::msg::Event;

/// A 1x1 PNG (one green pixel): a picture sent as bytes.
pub const PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08,
    0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xb0, 0xbd, 0xd3, 0x02, 0x00, 0x02,
    0xf7, 0x01, 0x9e, 0x47, 0x7d, 0x54, 0x01, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn s(t: &str) -> String {
    t.to_string()
}

/// The "Notizen" window: every part once, its last text part `echo` (the events the window got).
pub fn look(echo: &str) -> Look {
    let rows = (1..=40).map(|i| ListRow { text: format!("Notiz {i}"), detail: if i % 3 == 0 { format!("Zeile {i}") } else { String::new() }, badge: if i == 2 { s("neu") } else { String::new() } }).collect();
    let page = vec![
        Node::Tabs { id: s("tabs"), tabs: vec![s("Alle"), s("Heute"), s("Archiv")], chosen: 0 },
        Node::Heading { id: s("title"), text: s("Notizen") },
        Node::Row {
            id: s("summary"),
            children: vec![
                Node::Number { id: s("count"), value: s("40"), unit: s("Notizen"), label: s("insgesamt"), role: Role::Accent },
                Node::Badge { id: s("state"), text: s("gespeichert"), role: Role::Muted },
                Node::Badge { id: s("late"), text: s("2 überfällig"), role: Role::Warn },
            ],
        },
        Node::Card {
            id: s("new"),
            role: Role::Plain,
            children: vec![
                Node::Field { id: s("note"), label: s("Neue Notiz"), text: String::new(), hint: s("Text eingeben") },
                Node::Row {
                    id: s("actions"),
                    children: vec![
                        Node::Button { id: s("add"), text: s("Hinzufügen"), role: Role::Accent, enabled: true },
                        Node::Button { id: s("clear"), text: s("Alle löschen"), role: Role::Warn, enabled: true },
                        Node::Button { id: s("later"), text: s("Später"), role: Role::Plain, enabled: false },
                        Node::IconButton { id: s("search"), icon: Icon::Search, label: s("Suchen"), role: Role::Plain },
                        Node::Toggle { id: s("pinned"), label: s("Nur angeheftete"), on: false },
                    ],
                },
                Node::Progress { id: s("sync"), permille: 640, label: s("Abgleich 64 %") },
            ],
        },
        Node::Image { id: s("pixel"), source: Source::bytes(PIXEL_PNG), alt: s("Ein grüner Punkt") },
        Node::List { id: s("notes"), rows, selected: Some(1) },
        Node::Empty { id: s("none"), title: s("Keine archivierten Notizen"), text: s("Archivierte Notizen erscheinen hier.") },
        Node::Text { id: s("echo"), text: echo.to_string(), role: Role::Muted },
        Node::Confirm { id: s("ask"), title: s("Alle Notizen löschen?"), lines: vec![s("40 Notizen gehen verloren.")], ok: s("Löschen") },
    ];
    Look {
        root: Node::Side {
            id: s("side"),
            items: vec![s("Notizen"), s("Einstellungen")],
            chosen: 0,
            children: vec![Node::Column { id: s("page"), children: vec![Node::Scroll { id: s("body"), children: page }] }],
        },
    }
}

/// What the test program writes into its echo for `e` (one line).
pub fn echo_line(e: &Event) -> String {
    match e {
        Event::Pressed { id } => format!("gedrückt: {id}"),
        Event::RowChosen { id, row } => format!("Zeile {row} in {id}"),
        Event::TabChosen { id, index } => format!("Reiter {index} in {id}"),
        Event::Toggled { id, on } => format!("{id}: {}", if *on { "an" } else { "aus" }),
        Event::FieldChanged { id, text } => format!("{id}: {text}"),
        Event::FieldSubmitted { id, text } => format!("{id} fertig: {text}"),
        Event::Answered { id, ok } => format!("{id}: {}", if *ok { "ja" } else { "nein" }),
        Event::Key { key, .. } => format!("Taste {key}"),
        Event::Geometry { width, height, scale_percent, dark } => format!("Fenster {width}x{height} bei {scale_percent} %{}", if *dark { ", dunkel" } else { "" }),
        Event::ImageFailed { id, why } => format!("Bild {id}: {why}"),
        Event::Closed => "geschlossen".into(),
        Event::Picked { id, name, kind, .. } => format!("{id}: Datei {name} ({})", kind.word()),
        Event::Page { id, index, count, .. } => format!("{id}: Seite {} von {count}", index + 1),
        Event::Cancelled { id } => format!("{id}: abgebrochen"),
        Event::Refused { id, why } => format!("{id} abgelehnt: {why}"),
    }
}
