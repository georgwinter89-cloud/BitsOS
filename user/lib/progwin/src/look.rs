//! The parts a program window is built from (FP-1's spec, section 2.1). A program describes, bitscomp draws: no part
//! carries a colour, a font, a pixel size or a position. A part names a role where it has one, and bitscomp's theme
//! decides what the role looks like; bitscomp lays the parts out in the window it owns.

use serde::{Deserialize, Serialize};

/// What a part stands for; the theme picks its look (tokens: text, accent, warnung, text_dim).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[default]
    Plain,
    Accent,
    Warn,
    Muted,
}

/// The small pictures an icon button shows; bitscomp draws them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Icon {
    Add,
    Remove,
    Edit,
    Close,
    Back,
    Forward,
    Check,
    Search,
    Refresh,
    More,
}

/// Where a picture comes from: a file below the program's own data folder (`/data/appdata/<window id>/`, a
/// relative path that never leaves it), or the bytes of a PNG or JPEG (base64, at most `MAX_IMAGE` bytes).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    File(String),
    Bytes(String),
}

impl Source {
    /// A picture's bytes as the line carries them (base64).
    pub fn bytes(b: &[u8]) -> Source {
        Source::Bytes(bitsact::base64::encode(b))
    }
}

/// One row of a list: its text, a second line, a badge at its end (each may be empty but the text).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListRow {
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub badge: String,
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_plain(r: &Role) -> bool {
    *r == Role::Plain
}

/// A part. Every part has an id, unique in its look: events name it, a patch replaces the part by it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Node {
    /// Parts one under the other.
    Column { id: String, children: Vec<Node> },
    /// Parts side by side.
    Row { id: String, children: Vec<Node> },
    /// Parts one under the other in an area that scrolls on its own (it takes the room its column leaves).
    Scroll { id: String, children: Vec<Node> },
    /// A raised card around parts one under the other.
    Card {
        id: String,
        #[serde(default, skip_serializing_if = "is_plain")]
        role: Role,
        children: Vec<Node>,
    },
    Heading { id: String, text: String },
    /// Text; a `\n` starts a new line, long lines wrap.
    Text {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "is_plain")]
        role: Role,
    },
    /// A single big number with its unit and a small label under it ("412,80" "EUR" "diese Woche").
    Number {
        id: String,
        value: String,
        unit: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        label: String,
        #[serde(default, skip_serializing_if = "is_plain")]
        role: Role,
    },
    Badge {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "is_plain")]
        role: Role,
    },
    Button {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "is_plain")]
        role: Role,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        enabled: bool,
    },
    /// A square button with a picture; `label` is what it does (shown on hover and in the text dump).
    IconButton {
        id: String,
        icon: Icon,
        label: String,
        #[serde(default, skip_serializing_if = "is_plain")]
        role: Role,
    },
    Toggle { id: String, label: String, on: bool },
    /// A line of text Georg types into; `hint` shows while it is empty.
    Field {
        id: String,
        label: String,
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        hint: String,
    },
    /// Rows of which one may be selected; only the rows on screen are laid out and drawn.
    List {
        id: String,
        rows: Vec<ListRow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<u32>,
    },
    /// A row of tabs, one chosen.
    Tabs { id: String, tabs: Vec<String>, chosen: u32 },
    /// A side bar of items, one chosen, with its page's parts beside it.
    Side { id: String, items: Vec<String>, chosen: u32, children: Vec<Node> },
    Image {
        id: String,
        source: Source,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        alt: String,
    },
    /// How far something is, in thousandths.
    Progress {
        id: String,
        permille: u16,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        label: String,
    },
    /// What an empty list or page shows: what is missing and what to do next.
    Empty {
        id: String,
        title: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
    },
    /// A question over the window: Abbrechen and `ok`. bitscomp draws it inside the window with the program's
    /// name under it; at most one per look.
    Confirm {
        id: String,
        title: String,
        lines: Vec<String>,
        ok: String,
    },
}

/// What a program sends to be drawn: its whole window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Look {
    pub root: Node,
}

impl Node {
    pub fn id(&self) -> &str {
        match self {
            Node::Column { id, .. }
            | Node::Row { id, .. }
            | Node::Scroll { id, .. }
            | Node::Card { id, .. }
            | Node::Heading { id, .. }
            | Node::Text { id, .. }
            | Node::Number { id, .. }
            | Node::Badge { id, .. }
            | Node::Button { id, .. }
            | Node::IconButton { id, .. }
            | Node::Toggle { id, .. }
            | Node::Field { id, .. }
            | Node::List { id, .. }
            | Node::Tabs { id, .. }
            | Node::Side { id, .. }
            | Node::Image { id, .. }
            | Node::Progress { id, .. }
            | Node::Empty { id, .. }
            | Node::Confirm { id, .. } => id,
        }
    }

    /// The part's kind as the wire and the text dump name it.
    pub fn kind(&self) -> &'static str {
        match self {
            Node::Column { .. } => "column",
            Node::Row { .. } => "row",
            Node::Scroll { .. } => "scroll",
            Node::Card { .. } => "card",
            Node::Heading { .. } => "heading",
            Node::Text { .. } => "text",
            Node::Number { .. } => "number",
            Node::Badge { .. } => "badge",
            Node::Button { .. } => "button",
            Node::IconButton { .. } => "icon_button",
            Node::Toggle { .. } => "toggle",
            Node::Field { .. } => "field",
            Node::List { .. } => "list",
            Node::Tabs { .. } => "tabs",
            Node::Side { .. } => "side",
            Node::Image { .. } => "image",
            Node::Progress { .. } => "progress",
            Node::Empty { .. } => "empty",
            Node::Confirm { .. } => "confirm",
        }
    }

    pub fn children(&self) -> &[Node] {
        match self {
            Node::Column { children, .. } | Node::Row { children, .. } | Node::Scroll { children, .. } | Node::Card { children, .. } | Node::Side { children, .. } => children,
            _ => &[],
        }
    }

    pub fn children_mut(&mut self) -> Option<&mut Vec<Node>> {
        match self {
            Node::Column { children, .. } | Node::Row { children, .. } | Node::Scroll { children, .. } | Node::Card { children, .. } | Node::Side { children, .. } => Some(children),
            _ => None,
        }
    }

    /// The part `id` in this tree (itself included).
    pub fn find(&self, id: &str) -> Option<&Node> {
        if self.id() == id {
            return Some(self);
        }
        self.children().iter().find_map(|c| c.find(id))
    }

    /// Puts `part` in the place of the part with its id; `part` comes back when there is none.
    pub fn replace(&mut self, part: Node) -> Result<(), Node> {
        if self.id() == part.id() {
            *self = part;
            return Ok(());
        }
        let mut part = part;
        for c in self.children_mut().into_iter().flatten() {
            match c.replace(part) {
                Ok(()) => return Ok(()),
                Err(p) => part = p,
            }
        }
        Err(part)
    }

    /// Every part of the tree, this one first, depth first.
    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&'a Node, usize)) {
        fn go<'a>(n: &'a Node, depth: usize, f: &mut impl FnMut(&'a Node, usize)) {
            f(n, depth);
            for c in n.children() {
                go(c, depth + 1, f);
            }
        }
        go(self, 0, f)
    }
}
