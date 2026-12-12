//! Wave 47 (RD): the round's views on the kernel's card: `RoundFacts` read from the card's statics (the start's
//! report, the owner's hang flag, the thermal taker, the job half behind the node's backend, the flip pair, the
//! display's look). Reads only, each through the bounded look its owner offers (`livedcn::look`,
//! `liveih::thermal_look`, `JobHalf::describe`), never two locks of one class. A card its owner called hung is not
//! read at all (`unless_hung`): the register IO does not refuse after a hang, and a read of a hung card may stall
//! the PC.

use super::cardboot;
use super::cardgpu::CardGpu;
use super::roundview::{FlipLines, NodeLines, RoundFacts};
use crate::devs::{Device, Family};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use drm::gpu::GpuDevice;

/// The card the round is about: `want` (card<N> or a PCI address), else the first RX 9070 XT.
pub fn card(want: Option<&str>) -> Result<&'static Device, String> {
    let reg = crate::devs::registry();
    let d = match want {
        Some(a) => reg.pick(Some(a))?,
        None => reg.all().iter().copied().find(|d| d.family == Family::Rdna4).ok_or("no RX 9070 XT here (this machine has none)")?,
    };
    if d.family != Family::Rdna4 {
        return Err(format!("{} is no RX 9070 XT", d.card_name()));
    }
    Ok(d)
}

/// What the round's tools say instead of touching a hung card.
pub const HUNG: &str = "the card hung: none of its registers is read or written any more (the PC needs a restart)";
/// What they say when no node runs on the card.
pub const NO_NODE: &str = "no node up on this card in this boot";

/// Whether the card's owner called it hung.
pub fn hung(dev: &Device) -> bool {
    super::owner::get(dev.key).is_some_and(|o| o.hang.is_lost())
}

/// `read` unless the card hung (then `HUNG`, and nothing is read).
pub fn unless_hung<T>(hung: bool, read: impl FnOnce() -> T) -> Result<T, String> {
    if hung { Err(String::from(HUNG)) } else { Ok(read()) }
}

/// What the views read of a card now: each is a read of the card, so `assemble` asks none of them once it hung.
pub trait Reads {
    /// The thermal taker's look.
    fn thermal(&self) -> Result<Vec<String>, String>;
    /// The flip pair's state (it reads the frame counter).
    fn flip_state(&self) -> Result<Vec<String>, String>;
    /// The display's look.
    fn display_now(&self) -> Result<Vec<String>, String>;
}

/// The kernel's card: its taker, its flip pair, its display.
struct Live(&'static Device);

impl Reads for Live {
    fn thermal(&self) -> Result<Vec<String>, String> {
        Ok(super::liveih::thermal_look(self.0).lines)
    }
    fn flip_state(&self) -> Result<Vec<String>, String> {
        let s = super::cardflip::get().ok_or_else(super::cardflip::why_off)?;
        // Through the hang's door, as every call into the pair: a hang meanwhile waits for this read.
        let _in = super::flipoff::ENGINE.enter().ok_or(HUNG)?;
        Ok(super::cardpicture::state_lines(s))
    }
    fn display_now(&self) -> Result<Vec<String>, String> {
        Ok(super::livedcn::look(self.0))
    }
}

pub fn facts(dev: &'static Device) -> RoundFacts {
    let node = super::cardnode::get(dev.key).and_then(|n| n.gpu().zip(n.minor()));
    let kept = Kept { card: dev.card_name(), boot: cardboot::report(dev.key), answer: cardboot::answer(dev.key), hung: hung(dev), holder: super::cardflip::holder() };
    assemble(kept, node, &Live(dev))
}

/// What the views take from what the boot kept, without reading the card.
pub struct Kept {
    pub card: String,
    pub boot: Option<cardboot::Report>,
    pub answer: String,
    pub hung: bool,
    /// Who holds gopfb's flip slot (`cardflip::holder`).
    pub holder: &'static str,
}

/// The views' facts: what was kept, the node's lines, and `reads`, none of which is asked on a hung card (the
/// card's gatherer and the join test's one assembly).
pub fn assemble(k: Kept, node: Option<(Arc<CardGpu>, u32)>, reads: &dyn Reads) -> RoundFacts {
    let (jobs, node) = node_facts(node);
    let thermal = unless_hung(k.hung, || reads.thermal()).and_then(|r| r);
    let flip = FlipLines { holder: k.holder, state: unless_hung(k.hung, || reads.flip_state()).and_then(|r| r) };
    let display_now = unless_hung(k.hung, || reads.display_now()).and_then(|r| r);
    RoundFacts { card: k.card, boot: k.boot, answer: k.answer, hung: k.hung, thermal, jobs, node, flip, display_now }
}

/// The job half's and the node's lines of the backend behind a node (its render minor), or why there are none.
pub fn node_facts(gpu: Option<(Arc<CardGpu>, u32)>) -> (Result<Vec<String>, String>, Result<NodeLines, String>) {
    let Some((g, minor)) = gpu else { return (Err(String::from(NO_NODE)), Err(String::from(NO_NODE))) };
    let jobs = g.jobs().map(|j| j.describe()).ok_or_else(|| String::from("the backend has no job half (the node stopped it)"));
    let m = g.memory();
    let lines = alloc::vec![
        format!("backend: {}", g.facts().chip.describe()),
        format!("backend: {} open files, {} VMs alive", g.open_files(), g.vms_alive()),
        format!("memory: vram {} of {} used, {} pinned; visible {} of {}; gtt {} of {}", m.vram_usage, m.vram_total, m.vram_pinned, m.vis_vram_usage, m.vram_visible, m.gtt_usage, m.gtt_total),
    ];
    (jobs, Ok(NodeLines { minor, lines }))
}
