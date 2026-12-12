//! Wave 61: the file view's process in the BitsOS look (a part of files_proc's `Proc`): the listings with what
//! this look shows of each folder beside them (the rights, each subfolder's count, the free space, its file
//! system), the split view's second pane (its watch and its listing; Tab or a press on it swaps it in, the view
//! and the process's part of it together), the places and devices, the tree's and the completion's folders, a
//! PNG's size, and the keys and the pointer before the view's own. Every disk access runs on a thread of its own,
//! as the Windows look's (files_engine).

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bitsfiles::Watch;
use smithay::input::keyboard::Keysym as K;

use super::Proc;
use crate::files_bits::{BitsCmd, BitsDone, Facts};
use crate::files_bits_disk as disk;
use crate::files_bits_look::BitsHit;
use crate::files_engine::Done;
use crate::files_input::Mods;
use crate::files_look::Hit;
use crate::files_model::{Cmd, Focus, Press, View};
use crate::room::RoomKind;
use crate::files_wire::ToDesk;
use crate::files_wl::In;

impl Proc {
    /// The room whose look this process shows.
    pub(super) fn look(&self) -> RoomKind {
        if self.view.bits.is_some() { RoomKind::BitsOs } else { RoomKind::Windows }
    }

    /// The look's start: the devices and the place it was given (or the person's folder).
    pub(super) fn bits_begin(&mut self) {
        let start = self.start.take().unwrap_or_default();
        let cmds = self.view.bits_start(&start);
        self.run(cmds);
    }

    /// What this look takes of an input event before the view; None: the view's own handling.
    pub(super) fn bits_input(&mut self, ev: &In) -> Option<Vec<Cmd>> {
        let m = self.wl.mods;
        match ev {
            In::Button { button, pressed: true, time } => {
                let (x, y) = self.view.pointer;
                let hit = self.view.bits_hit(x, y);
                match hit {
                    Some(Hit::Bits(BitsHit::Other)) => self.bits_swap(),
                    // A press inside the path being typed keeps it (the view would begin it anew).
                    Some(Hit::Address) if self.view.address.is_some() => return Some(Vec::new()),
                    // The completion goes with the field the view closes on a press elsewhere: it acts at once.
                    Some(Hit::Bits(BitsHit::Complete(i))) if *button == crate::files_input::BTN_LEFT => {
                        return Some(self.view.complete_take(i));
                    }
                    Some(Hit::Bits(BitsHit::Slider(s))) if *button == crate::files_input::BTN_LEFT => {
                        self.view.set_slider(s);
                        self.view.press = Some(Press::Part(Hit::Bits(BitsHit::Slider(s))));
                        return Some(Vec::new());
                    }
                    _ => {}
                }
                Some(self.view.press(x, y, *button, m, *time))
            }
            In::Motion(x, y) => {
                let (x, _) = self.design(*x, *y)?;
                if let Some(Press::Part(Hit::Bits(BitsHit::Slider(_)))) = self.view.press
                    && let Some(track) =
                        self.view.bits_laid_out().and_then(|(_, lay)| lay.bar.and_then(|b| b.slider).map(|(_, t)| t))
                {
                    self.view.set_slider(crate::files_bits_layout::step_at(track, x));
                }
                None
            }
            In::Wheel(n) => {
                let (x, y) = self.view.pointer;
                let (look, lay) = self.view.bits_laid_out()?;
                let t = lay.tree.as_ref().filter(|t| t.view.contains(x, y))?;
                let rows = match &look.left {
                    crate::files_bits_look::Left::Tree(tl) => tl.rows.len(),
                    _ => 0,
                };
                self.view.tree_wheel(*n as f32 * 3.0, crate::files_bits_layout::tree_max_scroll(rows, t));
                Some(Vec::new())
            }
            _ => None,
        }
    }

    /// The other pane becomes the active one: the view's pane and the process's part of it (its watch, its
    /// listing in flight) change places with the parked ones.
    pub(super) fn bits_swap(&mut self) {
        crate::files_bits::swap_panes(&mut self.view);
        if let Some(p) = self.view.bits.as_mut().and_then(|b| b.parked.as_mut()) {
            std::mem::swap(&mut self.watch, &mut p.watch);
            std::mem::swap(&mut self.listing, &mut p.listing);
            std::mem::swap(&mut self.again, &mut p.again);
        }
    }

    /// `f` with the parked pane swapped in; the commands it gives run while it is (they are its own).
    fn on_parked(&mut self, f: impl FnOnce(&mut Proc) -> Vec<Cmd>) {
        if self.view.bits.as_ref().is_none_or(|b| b.parked.is_none()) {
            return;
        }
        self.bits_swap();
        let cmds = f(self);
        self.run(cmds);
        self.bits_swap();
    }

    pub(super) fn parked_watch(&self) -> Option<&Watch> {
        self.view.bits.as_ref()?.parked.as_ref()?.watch.as_ref()
    }

    /// The parked pane's folder changed: it is read again (after the listing in flight, as the active one's).
    pub(super) fn parked_watched(&mut self) {
        self.on_parked(|p| p.watched());
    }

    pub(super) fn bits_send_look(&mut self) {
        let dims = self.dims_wanted();
        if let Some(c) = dims {
            self.run(vec![c]);
        }
        let Some(look) = self.view.bits_look() else { return };
        self.thumbs_sync(crate::files_thumbs::ids_of_bits(&look));
        if self.view.b().sent.as_ref() != Some(&look) {
            self.send(&ToDesk::Bits(Box::new(look.clone())));
            self.view.b_mut().sent = Some(look);
        }
        self.thumbs_plan();
    }

    /// A PNG selected alone whose size the information panel does not know yet.
    fn dims_wanted(&mut self) -> Option<Cmd> {
        let sel = self.view.selected();
        let [e] = sel.as_slice() else { return None };
        let png = e.name.shown.rsplit_once('.').is_some_and(|(_, x)| x.eq_ignore_ascii_case("png"));
        let path = e.path.clone();
        if !png || self.view.b().dims.as_ref().is_some_and(|(p, _)| *p == path) {
            return None;
        }
        self.view.b_mut().dims = Some((path.clone(), None));
        Some(Cmd::Bits(BitsCmd::Dims(path)))
    }

    /// The view's pane reads `dir`: the listing with this look's facts, the tree down to it, the devices again.
    pub(super) fn bits_list(&mut self, dir: PathBuf) -> Vec<Cmd> {
        self.listing = true;
        self.again = false;
        self.watch = None;
        let (seq, room, hidden, order) =
            (self.view.seq, self.view.room.clone(), self.view.show_hidden, self.view.order);
        let b = self.view.b_mut();
        let token = b.next_token;
        b.next_token += 1;
        b.pending.insert(token, (b.side, seq, dir.clone()));
        b.counting[b.side].store(token, Ordering::Relaxed);
        let old = b.facts.get(&dir).map(|f| f.inside.clone()).unwrap_or_default();
        self.spawn("list", move || {
            let listing = bitsfiles::list(&dir, &room, hidden, order);
            let watch = listing.is_ok().then(|| Watch::open(&dir));
            let (facts, todo) = match &listing {
                Ok(l) => disk::facts(&dir, &l.entries, &old),
                Err(_) => (Facts::default(), Vec::new()),
            };
            Done::Bits(Box::new(BitsDone::Listed { token, listing, watch, facts, todo }))
        });
        let mut out = self.view.tree_follow();
        out.push(Cmd::Bits(BitsCmd::Devices));
        out
    }

    /// The listing of `dir` for `side` (token `token`) is shown: its subfolders not counted yet are counted on a
    /// thread of their own, which stops when a newer listing of the side began.
    fn bits_count(&mut self, side: usize, token: u64, dir: PathBuf, todo: Vec<crate::files_bits::ToCount>) {
        if todo.is_empty() {
            return;
        }
        let latest = self.view.b().counting.clone();
        self.spawn("count", move || {
            let counts = disk::count(todo, || latest[side].load(Ordering::Relaxed) == token);
            Done::Bits(Box::new(BitsDone::Counted(dir, counts)))
        });
    }

    pub(super) fn bits_cmd(&mut self, c: BitsCmd) -> Vec<Cmd> {
        match c {
            BitsCmd::ListParked => self.on_parked(|p| p.view.refresh()),
            BitsCmd::Swap => {
                self.bits_swap();
                self.view.menu = None;
                self.view.focus = Focus::List;
            }
            BitsCmd::Devices => {
                let home = self.view.home.clone();
                self.spawn("devices", move || Done::Bits(Box::new(BitsDone::Devices(disk::devices(&home)))));
            }
            BitsCmd::Tree(dir) => self.spawn("tree", move || {
                let r = disk::subfolders(&dir);
                Done::Bits(Box::new(BitsDone::Tree(dir, r)))
            }),
            BitsCmd::Complete(dir) => self.spawn("complete", move || {
                let r = disk::folder_names(&dir);
                Done::Bits(Box::new(BitsDone::Complete(dir, r)))
            }),
            BitsCmd::Dims(path) => self.spawn("dims", move || {
                let d = disk::png_size(&path);
                Done::Bits(Box::new(BitsDone::Dims(path, d)))
            }),
            BitsCmd::Eject(point) => {
                self.spawn("eject", move || Done::Bits(Box::new(BitsDone::Ejected(bitseject::client::ask(&point)))))
            }
        }
        Vec::new()
    }

    pub(super) fn bits_done(&mut self, d: BitsDone) -> Vec<Cmd> {
        match d {
            BitsDone::Listed { token, listing, watch, facts, todo } => {
                let Some((side, seq, dir)) = self.view.b_mut().pending.remove(&token) else {
                    // Every listing asked is pending until its answer: another is a fault of this process.
                    eprintln!("bitscomp files: a listing's answer nobody asked for (token {token})");
                    return Vec::new();
                };
                if listing.is_ok() {
                    self.view.keep_facts(dir.clone(), facts);
                    self.bits_count(side, token, dir, todo);
                }
                if side == self.view.b().side {
                    return self.done(Done::Listed(seq, listing, watch));
                }
                self.on_parked(|p| p.done(Done::Listed(seq, listing, watch)));
                Vec::new()
            }
            BitsDone::Devices(d) => {
                if let Some(e) = &d.error {
                    self.view.note = Some(format!("Die Geräte ließen sich nicht lesen: {e}"));
                }
                self.view.b_mut().devices = d;
                Vec::new()
            }
            BitsDone::Tree(dir, r) => {
                self.view.tree_read(dir, r);
                Vec::new()
            }
            BitsDone::Complete(dir, r) => {
                self.view.complete_read(dir, r);
                Vec::new()
            }
            BitsDone::Dims(path, d) => {
                self.view.b_mut().dims = Some((path, d));
                Vec::new()
            }
            BitsDone::Counted(dir, counts) => {
                self.view.counted(&dir, counts);
                Vec::new()
            }
            BitsDone::Ejected(a) => self.view.bits_ejected(a),
        }
    }
}

/// A key to the view of either look: the first press (through `files_proc::pressed`) and the key repeat's.
pub(super) fn look_key(view: &mut View, (sym, text, m, time): (K, &str, Mods, Duration)) -> Vec<Cmd> {
    if view.bits.is_some() { view.bits_key(sym, text, m, time) } else { view.key(sym, text, m, time) }
}
