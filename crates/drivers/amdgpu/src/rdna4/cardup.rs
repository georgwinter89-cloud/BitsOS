//! Wave 47 (BW): the start's last step, after the chain and its rungs stood and before the card's stage calls are
//! given back (so no `gx_bringup` stage slips in between): in Linux's order of `amdgpu_device_init` and
//! `amdgpu_pci_probe` (amdgpu_device.c:4116 ip_init = the chain, :4123 the fence driver, amdgpu_drv.c:2457
//! `drm_dev_register` = the node, :2489 `drm_client_setup` = the console's picture, here the flip):
//!
//! 1. the runtime out of the chain's session, kept by the card's owner for the boot (`Owner::runtime` over
//!    `cardrt::make`), and its IH hooks into the card's table (`cardrt::register`);
//! 2. the hang's thread (`cardhang::watch`), so a hang of any later step reaches the console;
//! 3. the node (`cardnode`): INFO's facts, the job half with its rungs and thread, the backend, its proof, the
//!    render node at `renderD<128 + place>`;
//! 4. the flip between the firmware's picture and scanout B (`cardflip::attach`), and gopfb's one flip engine for
//!    the card whose firmware picture is the console (`consoleslot`);
//! 5. wave 58: the display's word to the power controller (`dalrun`: DC's messages through the display's mailbox,
//!    the watermark table, with the trace's mode its watermarks and p-state switching). Like the next steps it never
//!    stops the boot: the desktop stands; a step that does not run is a Warn line and the report's line. It runs
//!    before the idle step because that one stands on it (`idleseam::of`: GetSmuVersion's and GetNumUmcChannels'
//!    answers, the trace's watermarks and the p-state switching allowed);
//! 6. wave 58: DC's idle optimisation over the flip (`cardidle`: the MALL configuration and the stream mask, the
//!    thread that allows the DMUB's CAB at a static desktop as Linux does). Not starting it is one Warn line
//!    (`rdna4.dmub.idle_stopped`) and the report's line, not a stop: the desktop runs as without it;
//! 7. wave 50: the power management's thread (`livepm`: GFXOFF allowed as Linux allows it, the SMU's metrics into
//!    the journal). The desktop stands already: a thread that does not start is an Error line and the report's
//!    line, not a stop (GFXOFF then stays off, as before wave 50).
//!
//! Each stop is one of `cardboot::Fail` with its plain words; nothing done before it is taken back (the card is left
//! as that step left it, the IH thread and the thermal taker on: Georg's rule for a start that stops, row
//! `boot-stop`). Linux's late init (`amdgpu_device_ip_late_init`, amdgpu_device.c:4155) is the chain's stage `late`
//! since wave 50 (`latestage`).

use super::cardboot::Fail;
use super::cardrt::CardRt;
use super::ihhooks::Table;
use crate::devs::Key;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// The runtime as the node takes it: shared with the backend, and borrowed for the boot by the job half.
pub struct Rt {
    pub arc: Arc<CardRt>,
    pub kept: &'static CardRt,
}

/// What the step reaches: the card (`livecardboot`) or the fake card's rig (the ktests).
pub trait Steps {
    /// The runtime, made once for the boot.
    fn runtime(&mut self) -> Result<Rt, String>;
    /// The card's key and its IH hook table.
    fn hooks(&self) -> (Key, &'static Table);
    /// The hang's thread.
    fn watch(&mut self) -> Result<(), String>;
    /// The node over `rt`: its render minor, and the lines of the job rungs and the proof.
    fn node(&mut self, rt: &Rt) -> Result<(u32, Vec<String>), String>;
    /// The flip over `rt`'s scanout B, and gopfb's flip engine: one line saying what it took over.
    fn flip(&mut self, rt: &Rt) -> Result<String, String>;
    /// Wave 58: the display's word to the power controller (`dallive::up` over `rt`'s heap): one line saying what
    /// it told.
    fn dal(&mut self, rt: &Rt) -> Result<String, String>;
    /// Wave 58: DC's idle optimisation over the flip (`cardidle::up`): one line saying what runs.
    fn idle(&mut self) -> Result<String, String>;
    /// Wave 50: the power management's thread (`livepm::start`): one line saying what runs.
    fn power(&mut self) -> Result<String, String>;
}

/// The step in its order. `Ok(minor)`; each line goes into the start's report. `in_time`: the start's bound has not
/// passed; asked before the node and before the flip (the chain's end asked it before the runtime), so neither
/// starts past it, as the 780M makes no node past it.
pub fn run(s: &mut dyn Steps, in_time: &mut dyn FnMut() -> bool, lines: &mut Vec<String>) -> Result<u32, (Fail, String)> {
    let rt = s.runtime().map_err(|e| (Fail::Runtime, format!("the card's runtime: {e}")))?;
    let (key, table) = s.hooks();
    super::cardrt::register(rt.kept, key, table);
    lines.push(String::from("up: the runtime stands (the chain's VRAM heap, the client VMs, the fence and fault hooks)"));
    s.watch().map_err(|e| (Fail::Watch, e))?;
    if !in_time() {
        return Err((Fail::Late, String::from("past the bound before the node: no node, no flip")));
    }
    let (minor, node) = s.node(&rt).map_err(|e| (Fail::Node, format!("the node: {e}")))?;
    lines.extend(node);
    lines.push(format!("up: the node answers on renderD{minor}"));
    if !in_time() {
        return Err((Fail::Late, format!("past the bound before the flip: renderD{minor} stays, no flip, no desktop")));
    }
    let flip = s.flip(&rt).map_err(|e| (Fail::Flip, format!("the flip: {e}")))?;
    lines.push(format!("up: {flip}"));
    match s.dal(&rt) {
        Ok(line) => lines.push(format!("up: {line}")),
        Err(e) => {
            klog::event!(Warn, "gx", "rdna4.dal.not_run", why = e.as_str(); "the desktop runs; the PMFW was told nothing of the display");
            lines.push(format!("up: the display's word to the power controller did not run: {e}"));
        }
    }
    match s.idle() {
        Ok(line) => lines.push(format!("up: {line}")),
        Err(e) => {
            super::dcnidle::say_stopped(&e);
            lines.push(format!("up: no display idle optimisation: {e}"));
        }
    }
    match s.power() {
        Ok(line) => lines.push(format!("up: {line}")),
        Err(e) => {
            klog::event!(Error, "gx", "rdna4.pm.no_thread", why = e.as_str(); "the desktop runs, GFXOFF stays off and no metrics reach the journal");
            lines.push(format!("up: no power management: {e}"));
        }
    }
    Ok(minor)
}
