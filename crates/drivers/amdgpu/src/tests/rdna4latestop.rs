//! Wave 50 (PM): the stage `late`'s stops on the fake card: each refusal and each stop leaves what the head of
//! `latestage` says, and the RLC never stays in its safe mode; MMHUB's DAGB pair in Linux's order.

use super::rdna4fix::*;
use super::rdna4jobs::ready;
use super::rdna4late::byte;
use crate::gpucore::trail::Access;
use crate::rdna4::stage::Stage;
use rdna4_core::cg12;

/// The model's late writes of `r`, in order.
fn writes_of(m: &crate::rdna4::fakemodel::Model, b: u32) -> std::vec::Vec<u32> {
    m.writes.iter().filter(|(x, _)| *x == b).map(|w| w.1).collect()
}

#[test]
fn an_rlc_that_does_not_run_stops_the_stage_before_its_safe_mode_and_a_second_run_is_refused() {
    let (rig, mut s, mut m) = ready();
    let rlc = byte(&rig, cg12::RLC_CNTL);
    m.late_poke(rlc, 0);
    let (d, m) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(!d.pass && d.line.contains("der Grafikteil läuft nicht"), "{}", d.line);
    // Nothing after RLC_CNTL's read: no safe mode, no gating, no LSDMA.
    let at = d.trail.iter().rposition(|a| matches!(a, Access::Read { byte, .. } if *byte == rlc)).expect("RLC_CNTL was read");
    assert_eq!(at, d.trail.len() - 1, "an access after the RLC's read: {:?}", &d.trail[at..]);
    assert!(writes_of(&m, byte(&rig, cg12::RLC_SAFE_MODE)).is_empty() && writes_of(&m, byte(&rig, cg12::LSDMA_MEM_POWER_CTRL)).is_empty());
    assert!(s.late.tried && !s.late.passed && s.late.gfxoff_if_made().is_none(), "{}", s.late.describe());
    assert!(s.late.describe().contains("stopped half-way"), "{}", s.late.describe());
    // It wrote before the stop (the traps, the aperture, the hubs): a second run is refused and touches nothing.
    let (again, _) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(!again.pass && again.line.contains("schon angefasst") && again.trail.is_empty(), "{}", again.line);
}

#[test]
fn a_card_with_no_doorbell_bar_is_refused_before_any_access() {
    let (mut rig, mut s, m) = ready();
    rig.facts.bar2 = None;
    let (d, m) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(!d.pass && d.line.contains("Türklingelbereich") && d.trail.is_empty(), "{}: {:?}", d.line, d.trail);
    assert!(!s.late.tried && m.refused.is_empty());
}

#[test]
fn an_rlc_that_keeps_its_safe_mode_busy_is_waited_for_as_linux_waits_and_said() {
    let (rig, mut s, mut m) = ready();
    m.late.safe_stuck = true;
    let (d, m) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(d.pass && m.refused.is_empty(), "{}: {:?} {:?}", d.line, d.lines, m.refused);
    assert!(s.late.safe_mode_late && s.late.describe().contains("the RLC's safe mode answered late"), "{}", s.late.describe());
    let reads = d.trail.iter().find_map(|a| match a {
        Access::Wait { byte: b, reads, .. } if *b == byte(&rig, cg12::RLC_SAFE_MODE) => Some(*reads),
        _ => None,
    });
    assert_eq!(reads, Some(crate::gpucore::psp::LINUX_POLLS), "Linux's reads, then on");
}

#[test]
fn a_stop_inside_the_safe_mode_writes_its_exit_first() {
    let (rig, mut s, mut m) = ready();
    let safe = byte(&rig, cg12::RLC_SAFE_MODE);
    m.late.refuse_byte = Some(byte(&rig, cg12::RLC_CGCG_CGLS_CTRL));
    let (d, m) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(!d.pass && s.late.tried && !s.late.passed, "{}", d.line);
    assert_eq!(writes_of(&m, safe), [cg12::SAFE_MODE_ENTER, cg12::SAFE_MODE_CMD], "entered, then left");
    // The one refusal is the test's own; the model took the exit as Linux's.
    assert_eq!(m.refused.len(), 1, "{:?}", m.refused);
    assert!(writes_of(&m, byte(&rig, cg12::LSDMA_MEM_POWER_CTRL)).is_empty(), "nothing after the stop but the exit");
}

#[test]
fn mmhubs_dagb_pair_is_read_both_then_written_as_linux_does() {
    let (rig, mut s, mut m) = ready();
    let (d0, d1) = (byte(&rig, cg12::DAGB0_CNTL_MISC2), byte(&rig, cg12::DAGB1_CNTL_MISC2));
    m.late_poke(d0, 0x1C0);
    m.late_poke(d1, 0x1C0);
    let (d, m) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(d.pass && m.refused.is_empty(), "{:?} {:?}", d.lines, m.refused);
    let order: std::vec::Vec<(char, u32)> = d
        .trail
        .iter()
        .filter_map(|a| match *a {
            Access::Read { byte, .. } if byte == d0 || byte == d1 => Some(('R', byte)),
            Access::Write { byte, .. } if byte == d0 || byte == d1 => Some(('W', byte)),
            _ => None,
        })
        .collect();
    assert_eq!(order, [('R', d0), ('R', d1), ('W', d0), ('W', d1)], "mmhub_v4_1_0.c:542-576");
    assert_eq!((m.late_peek(d0), m.late_peek(d1)), (Some(0x40), Some(0x40)));
}
