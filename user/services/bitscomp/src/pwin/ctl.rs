//! `ctl prog`: what each program window shows, as text (the way `ctl werhatwas` reports its page): one line per
//! line (program, pid, window, page, rows laid out, the window whose service it is, its open file request and its
//! PDF being converted), then one line per thing drawn in the last frame, in drawing
//! order, with its part id, kind, words and rectangle (logical px). `ctl hot` names the clickable parts.

use crate::layout::Rect;
use crate::page_confirm::Dialog;
use crate::pwin::lay::{Hit, Item, Paint, Pic};
use crate::state::App;

fn low<T: std::fmt::Debug>(v: T) -> String {
    format!("{v:?}").to_lowercase()
}

/// One drawn thing as a line.
pub fn item_line(it: &Item) -> String {
    let (kind, rest) = match &it.paint {
        Paint::Card(r) => ("card", format!("role={}", low(r))),
        Paint::Heading(t) => ("heading", format!("text={t:?}")),
        Paint::Text(lines, r) => ("text", format!("role={} text={:?}", low(r), lines.join(" "))),
        Paint::Number { value, unit, label, role } => ("number", format!("role={} value={value:?} unit={unit:?} label={label:?}", low(role))),
        Paint::Badge(t, r) => ("badge", format!("role={} text={t:?}", low(r))),
        Paint::Button { text, role, enabled } => ("button", format!("role={} text={text:?} enabled={enabled}", low(role))),
        Paint::IconButton(i, r) => ("icon_button", format!("role={} icon={}", low(r), low(i))),
        Paint::Toggle { label, on } => ("toggle", format!("label={label:?} on={on}")),
        Paint::Field { label, text, hint } => ("field", format!("label={label:?} text={text:?} hint={hint:?}")),
        Paint::Row { text, detail, badge, selected, index } => ("row", format!("index={index} text={text:?} detail={detail:?} badge={badge:?} selected={selected}")),
        Paint::Tab { text, chosen } => ("tab", format!("text={text:?} chosen={chosen}")),
        Paint::Side { text, chosen } => ("side", format!("text={text:?} chosen={chosen}")),
        Paint::Image { alt, pic } => ("image", format!("alt={alt:?} pic={}", match pic {
            Pic::Ready(w, h) => format!("{w}x{h}"),
            Pic::Waiting => "waiting".into(),
            Pic::Failed => "failed".into(),
        })),
        Paint::Progress { permille, label } => ("progress", format!("permille={permille} label={label:?}")),
        Paint::Empty { title, lines } => ("empty", format!("title={title:?} text={:?}", lines.join(" "))),
    };
    let r = it.rect;
    format!("item id={} kind={kind} {rest} at={},{},{},{}", it.id, r.x, r.y, r.w, r.h)
}

/// A clickable part's name in `ctl hot`.
pub fn hit_name(h: &Hit) -> String {
    match h {
        Hit::Press(id) => format!("press={id}"),
        Hit::Row(id, r) => format!("row={id}={r}"),
        Hit::Tab(id, i) => format!("tab={id}={i}"),
        Hit::Toggle(id, _) => format!("toggle={id}"),
        Hit::Field(id) => format!("field={id}"),
    }
}

pub fn ctl(app: &mut App, words: &[&str]) -> Option<Result<String, String>> {
    if words.first().copied()? != "prog" {
        return None;
    }
    let only = words.get(1).copied();
    let mut out = String::new();
    for l in app.pwin.links.iter().filter(|l| only.is_none_or(|w| l.program().is_some_and(|a| a.window == w))) {
        let window = l.shown.as_ref().map_or("-", |a| a.window.as_str());
        let page = app.pwin_page_of(l.no).map_or("-".to_string(), |p| p.to_string());
        let laid = l.win.laid.as_ref().map(|(.., laid)| laid);
        let serves = l.serves.as_ref().map_or("-", |a| a.window.as_str());
        let picks: Vec<&str> = app.pwin.picks.values().filter(|q| q.link == l.no).map(|q| q.id.as_str()).collect();
        let pages = l.pages.as_ref().map_or("-", |j| j.id.as_str());
        out.push_str(&format!(
            "prog line={} exe={} pid={} window={window} page={page} look={} items={} rows_laid={} serves={serves} pick={} pages={pages}\n",
            l.no,
            l.judged.exe,
            l.judged.pid,
            l.line.look().is_some(),
            laid.map_or(0, |x| x.items.len()),
            laid.map_or(0, |x| x.rows_laid),
            if picks.is_empty() { "-".to_string() } else { picks.join(",") }
        ));
        for it in laid.map_or(&[][..], |x| &x.items[..]) {
            out.push_str(&item_line(it));
            out.push('\n');
        }
    }
    out.push_str("end");
    Some(Ok(out))
}

impl App {
    /// `ctl hot` lines of program window `pid`: its clickable parts, or its question's buttons.
    pub(crate) fn pwin_hot(&self, pid: u32, c: Rect, dialog: Option<&Dialog>) -> String {
        let s = self.theme.scale;
        let at = |b: &Rect| (((b.x + b.w / 2) as f64 * s).round(), ((b.y + b.h / 2) as f64 * s).round());
        let mut out = String::new();
        if let Some(d) = dialog {
            for (p, b) in crate::page_confirm::parts(c, d) {
                let (x, y) = at(&b);
                out.push_str(&format!("page pid={pid} {} at={x},{y}\n", if p == crate::page::Part::DialogOk { "ok" } else { "cancel" }));
            }
            return out;
        }
        let Some(l) = self.pwin_no_of(pid).and_then(|no| self.pwin.link(no)) else { return out };
        for (h, b) in l.win.laid.iter().filter(|(lc, ..)| *lc == c).flat_map(|(.., laid)| &laid.hits) {
            let (x, y) = at(b);
            out.push_str(&format!("page pid={pid} {} at={x},{y}\n", hit_name(h)));
        }
        out
    }

    /// `ctl page`'s words for program window `pid`.
    pub(crate) fn pwin_report(&self, pid: u32) -> String {
        let window = self.pwin_window_of(pid).unwrap_or("-");
        let line = self.pwin_no_of(pid).map_or("-".to_string(), |n| n.to_string());
        let field = self.pwin_no_of(pid).and_then(|no| self.pwin.link(no)).and_then(|l| l.win.edit.clone()).unwrap_or_else(|| "-".into());
        format!(" window={window} line={line} field={field}")
    }
}
