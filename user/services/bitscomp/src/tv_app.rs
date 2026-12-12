//! Wave 70 (TB): the TV item in the top bar (plan/spec/tv-block.md 2 and 4.4). What fritzd's link says (`tv_link`)
//! is kept here, as fritzd sent it; the item exists only while that state says set up (a login and a TV chosen;
//! grey while the box has not named the TV yet). A click while
//! blocked opens the list of free times under the item (as the "+N" list of minimised windows, min_row.rs); a
//! choice sends `free` with its end, a click while free sends `block`. While the list is open, `looking` goes to
//! fritzd at once and every `LOOK_EVERY`, so a change made in the box's own page reaches the open list within
//! seconds (spec 4.3). Nothing changes the item but fritzd's next state line: the bar shows the box's truth, not
//! what bitscomp sent.

use std::sync::mpsc;
use std::time::Duration;

use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::reexports::calloop::LoopHandle;

use crate::chrome::Part as C;
use crate::desk::Spot;
use crate::layout::Rect;
use crate::state::App;
use crate::tv::{self, Click, Shown};
use crate::tv_link::{Cmd, Msg, Op};

#[derive(Default)]
pub struct Tv {
    /// fritzd's last state line on the live link; None without a link or before its first line.
    pub state: Option<tv::State>,
    /// The live watch connection's number.
    pub(crate) link: Option<u64>,
    /// The command thread's queue (None: no thread, no commands).
    pub(crate) cmd: Option<mpsc::Sender<Cmd>>,
    pub list_open: bool,
    /// The next `looking` while the list is open (monotonic).
    pub(crate) look_next: Option<Duration>,
    /// The list's (or the tooltip's) image and what it shows.
    pub(crate) image: Option<(crate::tv_draw::OverLook, MemoryRenderBuffer)>,
    /// The settings page's answers (tv_page).
    pub page: crate::tv_page::Data,
    pub built: crate::ki::Built,
}

/// The list's lines under the item (logical): as wide as the item, at least `LIST_W`, inside the output `w`.
pub fn list_rects(item: Rect, w: i32, t: &crate::theme::Theme) -> Vec<Rect> {
    let (lw, lh, gap) = (item.w.max(t.bl(LIST_W)), t.bl(40.0), t.bl(4.0));
    let x = item.x.min(w - lw - t.bl(8.0)).max(0);
    (0..tv::FREE.len())
        .map(|k| Rect { x, y: item.y + item.h + t.bl(12.0) + k as i32 * (lh + gap), w: lw, h: lh })
        .collect()
}

/// The list's narrowest width (board px).
const LIST_W: f32 = 220.0;
/// How often an open list tells fritzd so; fritzd's fast poll lasts two of these (core.rs `LOOK_FOR`).
pub const LOOK_EVERY: Duration = Duration::from_secs(5);

impl App {
    pub fn tv_start(&mut self, handle: &LoopHandle<'static, App>) {
        match crate::tv_link::start(handle, crate::tv_link::SOCKET.into()) {
            Ok(c) => self.tv.cmd = Some(c),
            Err(e) => crate::report::error("tv.link_unstarted", e),
        }
    }

    pub fn tv_msg(&mut self, m: Msg) {
        match m {
            Msg::Up(n) => {
                self.tv.link = Some(n);
                self.tv.state = None;
            }
            Msg::Line(n, Ok(s)) if self.tv.link == Some(n) => {
                if s.blocked != Some(true) {
                    self.tv.list_open = false;
                }
                self.tv.state = Some(s);
                // Also a line equal to the last: fritzd sends one after it took new settings (run.rs).
                self.tvp_changed();
            }
            Msg::Line(n, Err(why)) if self.tv.link == Some(n) => eprintln!("bitscomp: fritz: a line not taken: {why}"),
            Msg::Down(n, why) if self.tv.link == Some(n) => {
                eprintln!("bitscomp: fritz: link {n} ended: {why}");
                self.tv.link = None;
                self.tv.state = None;
                self.tv.list_open = false;
            }
            // A line of a connection that ended already.
            Msg::Line(..) | Msg::Down(..) => return,
            Msg::Answer(Op::Block | Op::Free, Err(why)) => self.notice(format!("Fernseher: {why}")),
            Msg::Answer(Op::Block | Op::Free, Ok(_)) => return,
            // Only a faster poll is lost (the command thread wrote why); the bar shows nothing of it.
            Msg::Answer(Op::Looking, _) => return,
            Msg::Answer(op, r) => return self.tvp_answer(op, r),
        }
        self.chrome_dirty();
    }

    /// The item as fritzd's state shows it; None: no item.
    pub fn tv_shown(&self) -> Option<Shown> {
        tv::shown(self.tv.state.as_ref()?, &|t| self.install_hm(t))
    }

    /// The item's label for the bar's layout.
    pub fn tv_label(&self) -> Option<String> {
        self.tv_shown().map(|s| s.label)
    }

    /// A request for fritzd's command thread; Err(the plain German reason) when there is none to take it.
    pub(crate) fn tv_send(&self, op: Op, line: String) -> Result<(), String> {
        if self.tv.cmd.as_ref().is_some_and(|c| c.send(Cmd { op, line }).is_ok()) {
            return Ok(());
        }
        eprintln!("bitscomp: fritz: {} not sent: no command thread", op.word());
        Err(crate::tv_link::NOT_THERE.into())
    }

    /// A command from the bar; why it was not sent is a notice, as fritzd's own refusal is.
    fn tv_bar_send(&mut self, op: Op, line: String) {
        if let Err(why) = self.tv_send(op, line) {
            self.tv_msg(Msg::Answer(op, Err(why)));
        }
    }

    /// A click on the item.
    pub fn tv_press(&mut self) {
        let Some(s) = self.tv.state.clone() else { return };
        match tv::click(&s) {
            Click::List => {
                self.tv.list_open = !self.tv.list_open;
                self.tv.look_next = None;
                self.tv_tick(crate::pacer::now());
            }
            Click::Block => {
                self.tv.list_open = false;
                eprintln!("bitscomp: fritz: block");
                self.tv_bar_send(Op::Block, tv::request("block"));
            }
            Click::Nothing => {}
        }
        self.chrome_dirty();
    }

    /// While the list is open: `looking` to fritzd when it is due; nothing once the list is closed.
    pub fn tv_tick(&mut self, mono: Duration) {
        if !self.tv.list_open {
            self.tv.look_next = None;
            return;
        }
        if self.tv.look_next.is_some_and(|t| mono < t) {
            return;
        }
        self.tv.look_next = Some(mono + LOOK_EVERY);
        // Not sent, fritzd keeps its slower poll; tv_send wrote why, and the bar shows nothing of it.
        if self.tv_send(Op::Looking, tv::request("looking")).is_err() {}
    }

    /// When the next `looking` is due; None while the list is closed.
    pub fn tv_due(&self) -> Option<Duration> {
        self.tv.look_next.filter(|_| self.tv.list_open)
    }

    /// A line of the list: free for its time.
    pub fn tv_pick(&mut self, i: usize) {
        self.tv.list_open = false;
        self.chrome_dirty();
        let Some(d) = tv::FREE.get(i).copied() else { return };
        let until = tv::free_until(d, crate::status::epoch_secs());
        eprintln!("bitscomp: fritz: free {}", tv::free_label(d));
        self.tv_bar_send(Op::Free, tv::free(until));
    }

    /// The open list's lines (logical); empty while it is closed or there is no item.
    pub fn tv_list_rects(&self) -> Vec<Rect> {
        match self.chrome().tv.filter(|_| self.tv.list_open) {
            Some(item) => list_rects(item, self.area_full().w, &self.theme),
            None => Vec::new(),
        }
    }

    /// The open list's line under (x, y).
    pub fn tv_list_spot(&self, x: f64, y: f64) -> Option<Spot> {
        self.tv_list_rects().iter().position(|r| r.contains(x, y)).map(|i| Spot::Chrome(C::TvPick(i)))
    }

    /// A press anywhere but on the item or its list closes the list.
    pub fn tv_list_press(&mut self) {
        if !self.tv.list_open {
            return;
        }
        if !matches!(self.spot_at(self.pointer.x, self.pointer.y), Some(Spot::Chrome(C::Tv | C::TvPick(_)))) {
            self.tv.list_open = false;
            self.needs_frame = true;
        }
    }

    /// `ctl hot`'s line of the item and its open list.
    pub fn tv_hot(&self, mid: &dyn Fn(Rect) -> String) -> String {
        let (Some(r), Some(s)) = (self.chrome().tv, self.tv_shown()) else { return String::new() };
        let mut out = format!("tv at={} label={:?} open={}\n", mid(r), s.label, self.tv.list_open);
        for (i, r) in self.tv_list_rects().iter().enumerate() {
            out.push_str(&format!("tvfree {i} at={} label={:?}\n", mid(*r), tv::free_label(tv::FREE[i])));
        }
        out
    }

    /// The open list, or the grey item's tooltip while the pointer is on it: topmost.
    pub fn tv_elements<R: crate::render::CompRenderer>(
        &mut self,
        renderer: &mut R,
    ) -> Vec<crate::render::CompElement<R>> {
        let (Some(item), Some(shown)) = (self.chrome().tv, self.tv_shown()) else {
            self.tv.list_open = false;
            self.tv.image = None;
            return Vec::new();
        };
        let t = self.theme.clone();
        let hover = match self.desk.hover {
            Some(Spot::Chrome(C::TvPick(i))) => Some(i),
            _ => None,
        };
        let look = if self.tv.list_open {
            crate::tv_draw::OverLook::List { rows: self.tv_list_rects(), hover, theme: self.theme_gen }
        } else if let (Some(tip), Some(Spot::Chrome(C::Tv))) = (shown.tip, self.desk.hover) {
            crate::tv_draw::OverLook::Tip {
                rect: crate::tv_draw::tip_rect(item, &tip, self.area_full().w, &t),
                text: tip,
                theme: self.theme_gen,
            }
        } else {
            self.tv.image = None;
            return Vec::new();
        };
        let area = look.area(&t);
        let slot = &mut self.tv.image;
        if slot.as_ref().is_none_or(|(l, _)| *l != look) {
            *slot = Some((look.clone(), crate::tv_draw::over(&look, &t).into_buffer()));
        }
        let px = crate::header::px_rect(area, t.scale);
        let buf = &slot.as_ref().expect("filled above").1;
        crate::deco::image(renderer, buf, area, (px.w, px.h), t.scale).into_iter().collect()
    }
}

#[cfg(test)]
#[path = "tv_app_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tv_joint_tests.rs"]
mod joint_tests;
