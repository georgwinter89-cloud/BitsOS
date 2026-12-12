//! Wave 58 (DS): the step `dal` and what comes after it: a hang's display writes (the flip's restore through
//! `dcnflipbus::Listed`) reach no hub and no MP1 register, so the watermarks and the PMFW's state stay as the step
//! left them (Linux has no caller of dc_hardware_release either); a ring's destroy keeps what the step told; the
//! 780M's start has no such step.

use super::rdna4dal::{card, kwins_mode, step_quiet};
use super::rdna4fix::*;
use crate::rdna4::dcnflipmap::FlipMap;
use crate::rdna4::fakeflip::flip_writes;
use crate::rdna4::stage::{Session, Stage};
use std::collections::BTreeSet;

#[test]
fn a_hangs_display_writes_reach_no_hub_and_no_mailbox_register() {
    let m = card();
    let map = super::rdna4dal::map(&m);
    let burst: BTreeSet<u32> = crate::rdna4::dalwm::burst().unwrap().iter().map(|l| l.byte).collect();
    let dal: BTreeSet<u32> = [m.regs.dal_message, m.regs.dal_argument, m.regs.dal_answer, m.regs.smu_message, m.regs.smu_argument, m.regs.smu_answer].into();
    let fm = FlipMap::new(&map).unwrap();
    for hubps in [[true, false, false, false], [true, true, false, false], [true; 4]] {
        let l = fm.lists(0, hubps);
        assert!(l.writes.iter().all(|b| !burst.contains(b) && !dal.contains(b)), "{hubps:?}");
        assert!(flip_writes(hubps).iter().all(|b| !burst.contains(b) && !dal.contains(b)));
    }
}

/// What the step told survives a ring's destroy (`Session::after_destroy` rebuilds the session field by field).
#[test]
fn a_rings_destroy_keeps_what_the_step_told() {
    let rig = Rig::new();
    let mut s = Session::default();
    let upto: std::vec::Vec<Stage> = Stage::CHAIN.iter().copied().take_while(|st| *st != Stage::Toc).collect();
    let (_, m) = rig.pass(&mut s, model(), &mut Stick::full(), &upto);
    let mut told = card();
    kwins_mode(&mut told);
    s.dal = step_quiet(&mut told);
    let kept = s.dal.clone();
    assert!(kept.ran && kept.pstate == crate::rdna4::dalstate::Pstate::Allowed);
    let (_, _) = rig.pass(&mut s, m, &mut Stick::full(), &[Stage::Destroy]);
    assert_eq!(s.dal, kept);
    assert!(s.summary().contains("display's word to the power controller: mode the trace's"), "{}", s.summary());
}

/// The 780M's start never reaches the step: no file of its path names it.
#[test]
fn the_780ms_path_has_no_such_step() {
    for (name, src) in [("hw/boot.rs", include_str!("../hw/boot.rs")), ("gpucore/psp.rs", include_str!("../gpucore/psp.rs")), ("dpm.rs", include_str!("../dpm.rs"))] {
        assert!(!src.contains("dalrun") && !src.contains("dallive") && !src.contains("DAL_MESSAGE"), "{name}");
    }
}

/// A Reload hands nothing on: the step registers no Quiesce hook (a Quiesce could not wait DC's 2 s for an
/// answer), and the next kernel's session has told nothing.
#[test]
fn a_reload_sends_nothing() {
    for (name, src) in [("dalrun.rs", include_str!("../rdna4/dalrun.rs")), ("dallive.rs", include_str!("../rdna4/dallive.rs")), ("dalsend.rs", include_str!("../rdna4/dalsend.rs"))] {
        assert!(!src.contains("register_quiesce"), "{name}");
    }
    let s = Session::default();
    assert!(!s.dal.ran && s.dal.pstate == crate::rdna4::dalstate::Pstate::NotTold && s.dal.wm == crate::rdna4::dalstate::WmSet::Firmware);
}
