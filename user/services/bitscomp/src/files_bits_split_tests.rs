//! Wave 61: the split view's rules (Geteilt.dc.html): two panes, each its own place, history, listing, selection
//! and view; the view works on the active one, the other is parked; a swap makes the other active without losing
//! either's state; a press on the other pane is that pane; a drag onto it copies into its folder, with Umschalt
//! it moves (Strg copies); closing the split keeps the active pane.

use std::path::PathBuf;

use bitsfiles::Op;

use crate::files_bits_look::BitsHit;
use crate::files_bits_test_fix::{self as fix, HOME};
use crate::files_input::{BTN_LEFT, Mods};
use crate::files_look::{Hit, Mode};
use crate::files_model::{Cmd, Place};

fn downloads() -> Place {
    Place::Folder(PathBuf::from(HOME).join("Downloads"))
}

fn stick() -> Place {
    Place::Folder(PathBuf::from("/media/stick/Sicherung"))
}

/// The active pane is the view's; a swap parks it whole and brings the other in, and back again.
#[test]
fn a_swap_keeps_both_panes_whole() {
    let mut v = fix::split_view();
    assert_eq!((v.place.clone(), v.mode, v.sel.len(), v.b().side), (downloads(), Mode::Details, 3, 0));
    let look = v.bits_look().unwrap();
    assert_eq!(look.active, 0);
    assert_eq!(
        look.panes[1].crumbs.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
        ["USB-Stick", "Sicherung"],
        "the parked pane drawn too"
    );
    assert_eq!(look.panes[1].items.total, 3);
    super::swap_panes(&mut v);
    assert_eq!((v.place.clone(), v.mode, v.sel.len(), v.b().side), (stick(), Mode::Icons, 0, 1));
    assert_eq!(v.bits_look().unwrap().active, 1);
    super::swap_panes(&mut v);
    assert_eq!((v.place.clone(), v.sel.len()), (downloads(), 3));
    assert_eq!(v.b().parked.as_ref().unwrap().place, stick());
}

/// A press on the pane that is not active hits it as one part (the process swaps it in before the press).
#[test]
fn the_other_pane_is_one_part() {
    let v = fix::split_view();
    let (look, lay) = v.bits_laid_out().unwrap();
    let r = lay.panes[1].r;
    assert_eq!(lay.hit(&look, r.x + r.w / 2.0, r.y + r.h / 2.0), Some(Hit::Bits(BitsHit::Other)));
    let a = lay.panes[0].grid.cell(1, 0.0);
    assert_eq!(
        lay.hit(&look, a.x + 30.0, a.y + a.h / 2.0),
        Some(Hit::Item(1)),
        "the active pane's items are hit as items"
    );
}

fn drag_to_other(m: Mods) -> Vec<Cmd> {
    let mut v = fix::split_view();
    let (x, y) = fix::spot(&v, Hit::Item(1));
    v.motion(x, y, Mods::default());
    v.press(x, y, BTN_LEFT, Mods::default(), std::time::Duration::from_secs(1));
    let (_, lay) = v.bits_laid_out().unwrap();
    let o = lay.panes[1].r;
    let (ox, oy) = (o.x + o.w / 2.0, o.y + o.h / 2.0);
    v.motion(x + 20.0, y, m);
    v.motion(ox, oy, m);
    assert_eq!(v.hover, Some(Hit::Bits(BitsHit::Other)));
    v.release(ox, oy, BTN_LEFT, m)
}

/// A drag onto the other pane copies the selection into its folder; with Umschalt it moves; Strg copies.
#[test]
fn a_drag_between_the_panes_copies_and_with_shift_moves() {
    let to = PathBuf::from("/media/stick/Sicherung");
    let sources = |op: &Op| match op {
        Op::Copy { sources, .. } | Op::Move { sources, .. } => sources.len(),
        _ => 0,
    };
    match drag_to_other(Mods::default()).as_slice() {
        [Cmd::Job(_, op @ Op::Copy { to: t, .. })] => assert!(*t == to && sources(op) == 3, "{op:?}"),
        other => panic!("not a copy: {other:?}"),
    }
    let shift = Mods { shift: true, ..Mods::default() };
    assert!(matches!(drag_to_other(shift).as_slice(), [Cmd::Job(_, Op::Move { to: t, .. })] if *t == to));
    let ctrl = Mods { ctrl: true, ..Mods::default() };
    assert!(matches!(drag_to_other(ctrl).as_slice(), [Cmd::Job(_, Op::Copy { to: t, .. })] if *t == to));
}

/// A drop on a place row goes into that place; on the Papierkorb it deletes.
#[test]
fn a_drop_on_a_place() {
    let v = fix::split_view();
    assert_eq!(v.bits_drop_target(BitsHit::Place(3)), Some(Place::Folder(PathBuf::from(HOME).join("Bilder"))));
    assert_eq!(v.bits_drop_target(BitsHit::Place(6)), Some(Place::Trash));
    assert_eq!(v.bits_drop_target(BitsHit::Other), Some(stick()));
}

/// Closing the split keeps the pane that was active, at its side's place, alone.
#[test]
fn closing_the_split_keeps_the_active_pane() {
    let mut v = fix::split_view();
    super::swap_panes(&mut v);
    v.toggle_split();
    assert!(!v.b().split());
    assert_eq!((v.place.clone(), v.b().side), (stick(), 0));
    assert_eq!(v.bits_look().unwrap().panes.len(), 1);
}
