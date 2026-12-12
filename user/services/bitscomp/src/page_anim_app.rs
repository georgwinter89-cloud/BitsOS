//! AS-3 in the app: the cards of the animation sets on the settings page (`page_anim`), their clicks (the choice
//! goes to settingsd like every change; a preview to the runner), the one preview drawn in its card (the chosen
//! set's loop on its own while its card is shown), and settingsd's list of the usable sets (sent when every set's
//! verdict is final, again when it changed and after settingsd was lost).

use mcpreg::Json;
use uilist::{Action, Element, Role, State};

use crate::fx::FxElement;
use crate::layout::Rect;
use crate::page::{Kind, Part};
use crate::page_anim::{self, Playing, Sets};
use crate::page_kind::PageKind;
use crate::settings_write::{Done, Req};
use crate::state::App;

/// The writer's answers to the list go to this pid (no page asked for it).
pub const LIST_PID: u32 = u32::MAX - 2;

/// What the page part of the sets keeps.
#[derive(Default)]
pub struct AnimPage {
    /// The preview a page plays in a card (the runner holds what plays; this says whose card shows it).
    pub playing: Option<Playing>,
    /// The page where Georg stopped the preview: the chosen set's loop does not start there again on its own until
    /// its card was out of view.
    pub quiet: Option<u32>,
    /// The list as last sent to settingsd (None: not since it was last reached).
    pub sent: Option<String>,
    /// The sets' verdicts and the chosen one as the pages last showed them: a new verdict redraws the cards.
    pub seen: String,
}

impl App {
    /// The cards of the settings page `pid`.
    pub(crate) fn page_anim_sets(&self, pid: u32) -> Sets {
        let mine = self.anim_page.playing.as_ref().filter(|p| p.pid == pid);
        let mut cards = page_anim::cards(self.sets.entries(), self.sets.chosen(), mine.map(|p| (p.id.as_str(), p.what.as_deref())));
        let out = self.page_anim_window_out(pid);
        for c in cards.iter_mut().filter(|c| c.playing.is_some()) {
            c.window_out = out;
        }
        Sets { cards, still: self.theme.motion == crate::theme::Motion::Off }
    }

    /// Whether page `pid`'s preview is at an event whose window the set draws now.
    fn page_anim_window_out(&self, pid: u32) -> bool {
        self.anim_page.playing.as_ref().is_some_and(|p| p.pid == pid && p.started)
            && self.sets.preview_event(crate::pacer::now()).is_some_and(page_anim::draws_window)
    }

    /// Each frame, before its elements: the pages follow the sets' verdicts, and settingsd gets the list.
    pub fn anim_page_follow(&mut self) {
        if self.anim_page.playing.as_ref().is_some_and(|p| !self.pages.by_pid.contains_key(&p.pid)) {
            self.anim_page.playing = None;
        }
        if self.anim_page.quiet.is_some_and(|q| !self.pages.by_pid.contains_key(&q)) {
            self.anim_page.quiet = None;
        }
        let seen: Vec<String> = self.sets.entries().iter().map(|e| format!("{}:{}", e.id, e.state.word())).collect();
        let seen = format!("{} {}", self.sets.chosen(), seen.join(","));
        if seen != self.anim_page.seen {
            self.anim_page.seen = seen;
            self.page_views_refresh();
        }
        self.anim_list_send();
    }

    /// settingsd's list of the sets, once every verdict is final and whenever it changed since it was sent.
    fn anim_list_send(&mut self) {
        if !self.settings_live || !self.sets.seen.scanned {
            return;
        }
        let Some(line) = page_anim::offer(self.sets.entries()) else { return };
        let text = line.to_string();
        if self.anim_page.sent.as_deref() == Some(text.as_str()) {
            return;
        }
        let Some(w) = self.settings_writer.as_ref() else { return };
        let sent = w.send(LIST_PID, Req::Choices(line));
        eprintln!("bitscomp: animation sets: the list to settingsd {}: {text}", if sent { "sent" } else { "not sent (writer gone)" });
        // Once per state: a refusal is said in its answer, a writer that ended stays ended; neither is sent again
        // every frame. A settingsd lost and found again gets it anew (`Msg::Lost`).
        self.anim_page.sent = Some(text);
    }

    /// settingsd's answer to the list.
    pub(crate) fn anim_list_done(&mut self, d: Done) {
        if d.ok {
            eprintln!("bitscomp: animation sets: settingsd took the list");
        } else {
            crate::report::warn("animset.list_refused", &format!("reason={}", svcevents::q(&d.text)));
        }
    }

    /// A click on a set's card. True: it was one.
    pub(crate) fn page_anim_act(&mut self, pid: u32, part: Part) -> bool {
        let (r, k) = match part {
            Part::SetLoop(r, k) | Part::SetPick(r, k) | Part::SetPlay(r, k, _) => (r, k),
            _ => return false,
        };
        let card = self.pages.by_pid.get(&pid).and_then(|s| match s.shown.model.rows.get(r).map(|x| &x.kind) {
            Some(Kind::Sets(s)) => s.cards.get(k).cloned(),
            _ => None,
        });
        let Some(card) = card else { return true };
        match part {
            Part::SetPick(..) => {
                eprintln!("bitscomp: settings page {pid}: animation set {} chosen", card.id);
                self.page_set(pid, page_anim::KEY, Json::str(&card.id));
            }
            Part::SetLoop(..) => self.page_anim_play(pid, &card.id, None, card.playing == Some(None)),
            Part::SetPlay(_, _, o) => {
                let Some((name, _)) = card.progs.get(o) else { return true };
                self.page_anim_play(pid, &card.id, Some(name.as_str()), card.playing == Some(Some(o)));
            }
            _ => {}
        }
        true
    }

    /// Asks for the preview of set `id` in this page's card (every event in turn, or `what` once; the runner starts
    /// it at the page's next frame); a click on what plays stops it, and the page stays still until its card was out
    /// of view. One preview at a time: the new one replaces any other, in any page.
    fn page_anim_play(&mut self, pid: u32, id: &str, what: Option<&str>, stop: bool) {
        if stop {
            self.page_anim_stop();
            self.anim_page.quiet = Some(pid);
        } else {
            self.anim_preview_stop();
            let was = self.anim_page.playing.replace(Playing { pid, id: id.into(), what: what.map(String::from), started: false });
            if let Some(w) = was.filter(|w| w.pid != pid) {
                self.page_view_refresh(w.pid);
            }
        }
        self.page_view_refresh(pid);
    }

    fn page_anim_stop(&mut self) {
        self.anim_preview_stop();
        if let Some(was) = self.anim_page.playing.take() {
            self.page_view_refresh(was.pid);
        }
    }

    /// The preview's element over page `pid`'s card, when this page plays it and its card is wholly shown with no
    /// dialog over it; otherwise the preview ends here (another tab, scrolled away, a search, a dialog) and the card
    /// shows its picture again. While no preview plays, the chosen set's loop is asked for in its card when that is
    /// wholly shown (not at Bewegung aus, not where Georg stopped it). Called before the page's image is made, so the
    /// image follows at once.
    pub(crate) fn page_anim_element(&mut self, pid: u32, content: Rect) -> Option<FxElement> {
        let mine = self.anim_page.playing.clone().filter(|p| p.pid == pid);
        // `ctl fx preview` took the one preview: it is no page's any more.
        if self.sets.preview_area().is_some() {
            if mine.is_some() {
                self.anim_page.playing = None;
                self.page_view_refresh(pid);
            }
            return None;
        }
        let Some(play) = mine else {
            self.page_anim_auto(pid, content);
            return None;
        };
        let Some(b) = self.page_anim_pic(pid, content, &play.id) else {
            self.page_anim_stop();
            return None;
        };
        if !play.started {
            if let Err(why) = self.anim_preview(&play.id, play.what.as_deref(), None) {
                eprintln!("bitscomp: settings page {pid}: preview of {} {:?} refused: {why}", play.id, play.what);
                self.anim_page.playing = None;
                self.page_say(pid, format!("Keine Vorschau: {why}"), true);
                self.page_view_refresh(pid);
                return None;
            }
            self.anim_page.playing = Some(Playing { started: true, ..play });
        }
        let area = crate::animset::app::px(self, b);
        let Some(shown) = self.anim_preview_element(area) else {
            // A one-event preview is over: the card shows its picture and its buttons again.
            self.anim_page.playing = None;
            self.page_view_refresh(pid);
            return None;
        };
        let out = self.page_anim_window_out(pid);
        let drawn = self.page_rows_of(pid).rows.iter().find_map(|r| match &r.kind {
            Kind::Sets(s) => s.cards.iter().find(|c| c.playing.is_some()).map(|c| c.window_out),
            _ => None,
        });
        if drawn != Some(out) {
            self.page_view_refresh(pid);
        }
        Some(shown)
    }

    /// The chosen set's loop, asked for in its card while nothing plays and the card is wholly shown.
    fn page_anim_auto(&mut self, pid: u32, content: Rect) {
        let chosen = self.sets.chosen().to_string();
        if self.page_anim_pic(pid, content, &chosen).is_none() {
            self.anim_page.quiet.take_if(|q| *q == pid);
            return;
        }
        let still = self.theme.motion == crate::theme::Motion::Off;
        if self.anim_page.playing.is_some() || self.anim_page.quiet == Some(pid) || still {
            return;
        }
        self.anim_page.playing = Some(Playing { pid, id: chosen, what: None, started: false });
        self.page_view_refresh(pid);
        self.needs_frame = true;
    }

    /// Where set `id`'s picture stands on page `pid`, when it is wholly shown with no dialog over it (only a usable
    /// set's card has one).
    fn page_anim_pic(&mut self, pid: u32, content: Rect, id: &str) -> Option<Rect> {
        let dialog = self.pages.by_pid.get(&pid).is_none_or(|s| s.confirm.is_some() || s.kind != PageKind::Settings);
        if dialog {
            return None;
        }
        let lay = self.page_layout(pid, content)?;
        let rows = &self.page_rows_of(pid).rows;
        lay.parts.iter().find_map(|(part, b)| match part {
            Part::SetLoop(r, k) => match rows.get(*r).map(|x| &x.kind) {
                Some(Kind::Sets(s)) if s.cards.get(*k).is_some_and(|c| c.id == id) => Some(*b),
                _ => None,
            },
            _ => None,
        })
    }
}

/// DB1: the row of the sets in the page's element list: one item per card (selected: the chosen set; disabled: one
/// that is not usable, its line as its value), with "Wählen", its picture's preview and each program's "Vorschau".
pub(crate) fn ui_row(row: Element, s: &Sets, i: usize, ctl: &dyn Fn(Element, Part) -> Element) -> Element {
    let mut e = row;
    for (k, c) in s.cards.iter().enumerate() {
        let usable = c.state == page_anim::CardState::Ready;
        let item = Element::new(Role::Item, c.name.clone(), [0; 4]).key(format!("set:{}", c.id)).value(page_anim::line(c).0);
        let mut item = item.state_if(State::Selected, c.chosen).state_if(State::Disabled, !usable);
        if usable {
            if !c.chosen {
                item = item.child(ctl(Element::new(Role::Button, page_anim::PICK, [0; 4]).key("pick").acts(&[Action::Choose, Action::Press]), Part::SetPick(i, k)));
            }
            let all = Element::new(Role::Picture, page_anim::PLAY, [0; 4]).key("loop").state_if(State::Checked, c.playing == Some(None));
            item = item.child(ctl(all.acts(&[Action::Press]), Part::SetLoop(i, k)));
            for (o, (name, text)) in c.progs.iter().enumerate() {
                let b = Element::new(Role::Button, format!("Vorschau: {text}"), [0; 4]).key(format!("play:{name}")).state_if(State::Checked, c.playing == Some(Some(o)));
                item = item.child(ctl(b.acts(&[Action::Press]), Part::SetPlay(i, k, o)));
            }
        }
        e = e.child(item);
    }
    e
}

#[cfg(test)]
#[path = "page_anim_app_tests.rs"]
mod tests;
