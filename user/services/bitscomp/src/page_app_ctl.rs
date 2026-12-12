//! WY-5b: what the control socket asks of bitscomp's pages (split from page_app in wave 60, when the file view's
//! page kind made that file grow): `ctl hot` (every visible control and where it is), `ctl page` (each page's
//! state) and the messages cleared.

use crate::page::{Kind, Part, part_name};
use crate::page_kind::PageKind;
use crate::settings_write::Req;
use crate::state::App;

impl App {
    /// `ctl hot` lines of every visible page's controls: `page pid=N NAME at=X,Y`.
    pub fn page_hot(&self) -> String {
        let s = self.theme.scale;
        let mut out = String::new();
        for p in self.drawn_placements().into_iter().filter(|p| p.visible) {
            let Some(pid) = self.page_pid(&p.win) else { continue };
            if self.page_kind(pid) == PageKind::Files {
                continue;
            }
            let dialog = self.pages.by_pid.get(&pid).and_then(|s| s.confirm.as_ref());
            if self.page_kind(pid) == PageKind::Programme {
                out.push_str(&self.prog_hot(pid, self.content_rect(p.frame), dialog));
                continue;
            }
            if self.page_kind(pid) == PageKind::System {
                out.push_str(&self.sys_hot(pid, self.content_rect(p.frame), dialog));
                continue;
            }
            if self.page_kind(pid) == PageKind::Program {
                out.push_str(&self.pwin_hot(pid, self.content_rect(p.frame), dialog));
                continue;
            }
            let Some(lay) = self.page_layout(pid, self.content_rect(p.frame)) else { continue };
            let parts = dialog.map_or_else(|| lay.parts.clone(), |d| crate::page_confirm::parts(lay.content, d));
            let rows = &self.page_rows_of(pid).rows;
            for (part, b) in &parts {
                let (x, y) = (((b.x + b.w / 2) as f64 * s).round(), ((b.y + b.h / 2) as f64 * s).round());
                out.push_str(&format!("page pid={pid} {} at={x},{y}\n", part_name(rows, *part)));
            }
        }
        out
    }

    pub fn page_clear_msgs(&mut self) {
        for s in self.pages.by_pid.values_mut() {
            s.msg = None;
        }
        self.prog.note = None;
        self.page_dialogs_drop(None, "");
        self.needs_frame = true;
    }

    /// `ctl page`: each page's state.
    pub fn page_report(&self) -> String {
        let mut v: Vec<_> = self.pages.by_pid.iter().collect();
        v.sort_by_key(|(p, _)| **p);
        let mut out = String::new();
        for (pid, s) in v {
            if s.kind == PageKind::Programme {
                out.push_str(&self.prog_report(*pid));
                continue;
            }
            let rows = &self.page_rows_of(*pid).rows;
            let edit = s.edit.as_ref().map_or("none".to_string(), |(p, e)| match p {
                // CL-5: a key being typed is not reported, nor its length.
                Part::Field(r) if matches!(rows.get(*r).map(|r| &r.kind), Some(Kind::Secret { .. })) => format!("{}:hidden", part_name(rows, *p)),
                _ => format!("{}:{:?}", part_name(rows, *p), e.text),
            });
            let dialog = s.confirm.as_ref().map_or("none".to_string(), |d| {
                if d.ask.key.is_empty() {
                    return format!("own:{:?}:focus={}", d.title, if d.on_ok { "ok" } else { "cancel" });
                }
                format!("{}:{}:focus={}", if matches!(d.ask.req, Req::Undo { .. }) { "undo" } else { "set" }, d.ask.key, if d.on_ok { "ok" } else { "cancel" })
            });
            let msg = s.msg.as_ref().map_or("none".to_string(), |(m, err)| format!("{}{m:?}", if *err { "error:" } else { "" }));
            out.push_str(&format!(
                "page pid={pid} address={} prefix={} scroll={} edit={edit} dialog={dialog} msg={msg} live={} busy={}{}\n",
                s.address,
                if s.prefix.is_empty() { "-" } else { &s.prefix },
                s.scroll,
                self.settings_live && self.settings_writer.is_some(),
                self.pages.busy,
                match s.kind {
                    PageKind::Ki => self.ki_report(),
                    PageKind::WerHatWas => self.wer_report(),
                    PageKind::Update => self.upd_report(),
                    PageKind::TvBlock => self.tvp_report(),
                    PageKind::System => self.sys_report(*pid),
                    PageKind::Files => String::new(),
                    PageKind::Program => self.pwin_report(*pid),
                    _ => self.page_tabs_report(*pid),
                }
            ));
        }
        out.push_str("end");
        out
    }
}
