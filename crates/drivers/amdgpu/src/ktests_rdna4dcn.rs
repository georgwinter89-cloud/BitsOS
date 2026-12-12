//! Wave 45 (DR) in the kernel: the display look on the fake card (QEMU has no RX 9070 XT), with the kernel's heap,
//! locks and stack; and the look's answer for a card that is not there. The model is boxed and each part is a
//! function of its own that is never inlined: the gate's release run holds every test to 48 KiB of stack.

use crate::devs::{Device, Family, Key};
use crate::gpucore::disc::parse;
use crate::rdna4::dcnlit::Verdict;
use crate::rdna4::fakecard::FakeCard;
use crate::rdna4::fakefiles::{PICTURE, model};
use crate::rdna4::fakemodel::{Model, STAGE_STACK, stack_at};
use crate::rdna4::livedcn;
use crate::rdna4::livestage::Claim;
use alloc::boxed::Box;
use alloc::format;
use ktest::kassert;

#[inline(never)]
fn look_once(m: &mut Model) -> Result<(Option<Verdict>, usize, usize), alloc::string::String> {
    let disc = Box::new(parse(&FakeCard::measured().blob).map_err(|e| format!("the measured blob: {e:?}"))?);
    let vram = u64::from(m.card.memsize) << 20;
    m.deepest = usize::MAX;
    let top = stack_at();
    let (lit, lines) = livedcn::look_on(m, &disc, vram, Some((0, PICTURE)));
    let depth = if m.deepest == usize::MAX { 0 } else { top.saturating_sub(m.deepest) };
    Ok((lit.map(|l| l.verdict()), depth, lines.len()))
}

/// The look on the fake card: ready on OTG0 with HUBP0 at the GOP's picture, nothing written or refused, and no
/// deeper in the stack than a stage may be when it reaches the card.
fn look() -> ktest::TestResult {
    let mut m = Box::new(model());
    let (verdict, depth, lines) = look_once(&mut m)?;
    match verdict {
        Some(Verdict::Ready(t)) => kassert!(t.otg == 0 && t.hubps == [true, false, false, false] && t.in_gop && t.pitch == 2560, "the target: {t:?}"),
        other => return Err(format!("the look's verdict: {other:?}")),
    }
    kassert!(m.writes.is_empty() && m.refused.is_empty() && m.card.tried.is_empty(), "the look wrote: {:?} {:?}", m.writes, m.refused);
    kassert!(!m.dcn.reads.is_empty() && lines > 10, "the look read {} display registers, {lines} lines", m.dcn.reads.len());
    kassert!(depth <= STAGE_STACK, "the look reached the card {depth} bytes deep, more than a stage's {STAGE_STACK}");
    Ok(())
}
ktest::ktest!("gx.rdna4.dcn.look", Safe, look);

/// No RX 9070 XT here: the other card is never looked at, the look reads nothing while a stage call holds the
/// card's Claim (and gives the Claim back after it ran), a card without its attach reads nothing, and the `gpu`
/// tool names a device that is no card with a PCI function.
fn cardless() -> ktest::TestResult {
    let other = Device::detached(Key::new(0, 0x7e, 0, 0), 1, Family::Rdna4, false);
    let lines = livedcn::look(other);
    kassert!(lines.len() == 1 && lines[0].contains("second card stays untouched"), "{lines:?}");
    let lone = Device::detached(Key::new(0, 0x7f, 0, 0), 0, Family::Rdna4, true);
    let call = Claim::take(lone.key).ok_or("a stage call of the lone card already runs")?;
    let lines = livedcn::look(lone);
    kassert!(lines == ["display: a stage call of this card is running; nothing read"], "during a stage call: {lines:?}");
    drop(call);
    let lines = livedcn::look(lone);
    kassert!(lines == ["display: the card is not attached: nothing read"], "{lines:?}");
    kassert!(Claim::take(lone.key).is_some(), "the look kept the card's Claim");
    let answer = crate::rdna4::live::answer(lone);
    kassert!(answer.as_ref().is_err_and(|e| e.contains("is no RX 9070 XT with a PCI function")), "{answer:?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.dcn.cardless", Safe, cardless);
