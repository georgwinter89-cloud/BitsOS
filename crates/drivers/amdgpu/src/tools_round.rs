//! Wave 47 (RD): the MCP tools of the RX 9070 XT's first desktop round (plan/guides/gaming-pc-runde3.md), each
//! answering one plain line on a machine without the card (QEMU, the Mini-PC):
//! - `gpu_round` (safety Read): the views of what the card's start at boot left (`rdna4::roundview`).
//! - `gpu_picture` (safety Change: it flips): the CPU's test picture in scanout B, flipped in and back
//!   (`rdna4::cardpicture`); also the console command `gpu-bild`, for a network that is down.
//! - `gpu_copycheck` (safety Change): Georg's copy-engine question (`rdna4::copycheck`), only with `confirm` naming
//!   the register; it may leave the card hung (the PC then needs a restart), so the round runs it last.
//!
//! None of them reads or writes a card its owner called hung (`roundlive::HUNG`): the register IO itself does not
//! refuse after a hang.

use crate::rdna4::livestage::Claim;
use crate::rdna4::{cardflip, cardnode, cardpicture, copycheck, copychecklive, flipoff, roundlive, roundview};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use mcp::{Json, ToolContext, ToolError, ToolOutput, ToolResult};

fn str_arg<'a>(args: &'a Json, key: &str) -> Result<Option<&'a str>, ToolError> {
    match args.get(key).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => v.as_str().map(Some).ok_or_else(|| ToolError::BadArgument(format!("{key} must be a string"))),
    }
}

fn gpu_round(_ctx: &ToolContext, args: &Json) -> ToolResult {
    let view = str_arg(args, "view")?.unwrap_or("start");
    let dev = roundlive::card(str_arg(args, "device")?).map_err(ToolError::Failed)?;
    let f = roundlive::facts(dev);
    roundview::answer(&f, view, str_arg(args, "stage")?).map(|s| vec![ToolOutput::Text(s)]).map_err(ToolError::BadArgument)
}

mcp::mcp_tool!(
    name: "gpu_round",
    owner: "GX",
    safety: Read,
    description: "RX 9070 XT, the first desktop round (wave 47): what the card's start at boot left, as evidence for the rows of plan/spec/gpu-rdna4.md section 7 (each answer names them in its rows: line). view=start (default: outcome, time, stack, each stage, thermal lines, IH hooks, hang line), protocol (the start in the measurement protocol's form; stage= for one stage), display (the looks before, after fw, fwrest, pmfw, dmub, after the chain, now), dmub, thermal (one read now unless the card hung), jobs, node, flip (state and gopfb's flip slot), rows (the views and their rows). Reads only; a machine without the card answers one line.",
    schema: r#"{"type":"object","properties":{"view":{"type":"string","enum":["start","protocol","display","dmub","thermal","jobs","node","flip","rows"]},"stage":{"type":"string"},"device":{"type":"string"}}}"#,
    handler: gpu_round,
);

/// The longest hold: as long as the 780M's longest flip test holds the screen.
pub const HOLD_MAX_S: u64 = crate::tools::PACE_SPAN_NS / 1_000_000_000;

/// The hold without a number given.
pub const HOLD_DEFAULT_S: u64 = 8;

/// The one bound on the hold (the tool's and the console command's).
pub fn hold_ok(hold: u64) -> Result<u64, String> {
    if hold > HOLD_MAX_S { Err(format!("the hold of {hold} s: a whole number of seconds up to {HOLD_MAX_S}")) } else { Ok(hold) }
}

/// `gpu_picture`'s arguments: (show, hold in seconds).
pub fn picture_args(args: &Json) -> Result<(bool, u64), ToolError> {
    let show = match str_arg(args, "test")?.unwrap_or("state") {
        "state" => false,
        "show" => true,
        t => return Err(ToolError::BadArgument(format!("test {t:?}: one of state, show"))),
    };
    let hold = match args.get("hold_s").filter(|v| !v.is_null()) {
        None => HOLD_DEFAULT_S,
        Some(v) => v.as_u64().ok_or_else(|| ToolError::BadArgument(String::from("hold_s must be a whole number")))?,
    };
    Ok((show, hold_ok(hold).map_err(ToolError::BadArgument)?))
}

/// `gpu-bild`'s argument: the hold in seconds.
pub fn bild_args(args: &[&str]) -> Result<u64, String> {
    match args {
        [] => Ok(HOLD_DEFAULT_S),
        [a] => hold_ok(a.parse::<u64>().map_err(|_| format!("{a:?}: the seconds are a whole number up to {HOLD_MAX_S}"))?),
        _ => Err(String::from("one argument at most: the seconds")),
    }
}

/// The test picture on the card (the tool's and the console command's one body): its lines. Under the card's hold
/// on its stage calls (`livestage::Claim`), so no copy check or stage look runs beside it; every read and flip of the
/// pair goes through the hang's door (`flipoff::ENGINE`), so a hang meanwhile stops the picture and the hang's thread
/// waits for the step inside before it gives the firmware's picture back.
pub fn picture(show: bool, hold_s: u64) -> Result<String, String> {
    let dev = roundlive::card(None)?;
    // The pair's state reads the frame counter too: a hung card is not read at all.
    if roundlive::hung(dev) {
        return Err(format!("{}: nothing was read or flipped", roundlive::HUNG));
    }
    let _claim = Claim::take(dev.key).ok_or_else(|| format!("{}: {BUSY}", dev.card_name()))?;
    let s = cardflip::get().ok_or_else(cardflip::why_off)?;
    let gate = || flipoff::ENGINE.enter();
    let mut out = format!("slot: {}\n", cardflip::holder());
    if !show {
        let _in = gate().ok_or_else(|| format!("{}: nothing was read", roundlive::HUNG))?;
        for l in cardpicture::state_lines(s) {
            out.push_str(&format!("flip: {l}\n"));
        }
        return Ok(out);
    }
    let (w, h, base) = display::snapshot().ok_or("no console picture to start from")?;
    if (w, h) != s.size() || base.len() != w as usize * h as usize {
        return Err(format!("the console's frame is {w}x{h}, scanout {:?}: nothing flipped", s.size()));
    }
    let pat = cardpicture::pattern(w, h)?;
    let guard = display::take_scanout("gx.round").map_err(|e| format!("the screen is not free: {e:?}"))?;
    let hold = || sched::sleep_ns(hold_s.saturating_mul(1_000_000_000));
    let r = cardpicture::show(s, &base, &pat, &hold, &gate);
    drop(guard);
    klog::event!(Info, "dcn", "flip.card_picture", landed = r.landed, back = r.back, failed = r.failed, hold_s = hold_s);
    out.push_str(&r.text(hold_s));
    Ok(out)
}

/// What the picture and the copy check say while another call holds the card's stage calls.
const BUSY: &str = "a stage call, the test picture or the copy check of this card is running; ask again when it has answered";

fn gpu_picture(_ctx: &ToolContext, args: &Json) -> ToolResult {
    let (show, hold) = picture_args(args)?;
    picture(show, hold).map(|s| vec![ToolOutput::Text(s)]).map_err(ToolError::Failed)
}

mcp::mcp_tool!(
    name: "gpu_picture",
    owner: "GX",
    safety: Change,
    description: "RX 9070 XT, the round's test picture (wave 47): test=state (default) shows the flip pair and who holds gopfb's flip slot. test=show takes the screen, draws a pattern with the CPU into scanout B (colour bars, red/green/blue/yellow corner squares top left/top right/bottom left/bottom right, a white frame and a diagonal), flips to it, reads five points of scanout B back, holds it hold_s seconds (default 8, at most 60), flips back to the console's picture on A0 and returns the screen. Writes the flip's display registers (the surface address pair under the OTG lock) only; no CRC.",
    schema: r#"{"type":"object","properties":{"test":{"type":"string","enum":["state","show"]},"hold_s":{"type":"integer","minimum":0}}}"#,
    handler: gpu_picture,
);

fn bild_cmd(ctx: &mut console::monitor::Ctx) -> Result<(), String> {
    let hold = bild_args(&ctx.args)?;
    let text = picture(true, hold)?;
    ctx.print(&text);
    Ok(())
}

console::command!(name: "gpu-bild", args: "[seconds]", help: "RX 9070 XT: the round's test picture for some seconds (default 8), then the console again", physical_only: false, run: bild_cmd);

/// Waits for the check's job until past the job half's timeout, which ends it or calls the card hung.
fn wait_for(f: &Arc<drm::fence::Fence>) -> bool {
    let end = drm::fence::now().map(|n| n + crate::rdna4::jobring::TIMEOUT_US * 1000 + copychecklive::WAIT_PAST_TIMEOUT_NS);
    matches!(drm::entity::wait(f, end, None, &|| None), Ok(true))
}

/// The check on the card (`confirm` must name the register).
pub fn copy_check(confirm: Option<&str>) -> Result<String, String> {
    let dev = roundlive::card(None)?;
    let gpu = cardnode::get(dev.key).and_then(|n| n.gpu());
    let name = copycheck::ready(confirm, roundlive::hung(dev), gpu.is_some())?;
    let gpu = gpu.ok_or(roundlive::NO_NODE)?;
    // One check at a time, and no picture or stage look beside it: two would read and put back the one register.
    let _claim = Claim::take(dev.key).ok_or_else(|| format!("{}: {BUSY}", dev.card_name()))?;
    let t = copycheck::aim(name, &cardnode::attached(dev)?.att.discovery)?;
    klog::event!(Warn, "gx", "rdna4.copycheck_start", register = copycheck::TARGET.name; "the copy engine is asked to write a register a program may not write");
    let (o, lines) = copycheck::check(&mut copychecklive::LiveProbe { gpu: &gpu, wait: &wait_for }, t);
    klog::event!(Warn, "gx", "rdna4.copycheck", outcome = alloc::format!("{o:?}").as_str());
    Ok(copycheck::text(o, &lines))
}

fn gpu_copycheck(_ctx: &ToolContext, args: &Json) -> ToolResult {
    copy_check(str_arg(args, "confirm")?).map(|s| vec![ToolOutput::Text(s)]).map_err(ToolError::Failed)
}

mcp::mcp_tool!(
    name: "gpu_copycheck",
    owner: "GX",
    safety: Change,
    description: "RX 9070 XT, Georg's copy-engine question (row job-sdma-priv-hang): the copy engine runs one job of the kernel's own, as a program's, that writes GRBM_SCRATCH_REG7 (a register no driver uses and a program may not write). confirm=\"GRBM_SCRATCH_REG7\" is required; any other register is refused before anything is read or written. Outcomes: (a) refused and the engine goes on; (b) refused and the engine stopped: the card counts as hung after 2 s, the picture goes, the PC needs a restart; (c) the write landed: the old value is put back. Programs still get no copy jobs either way. Run it last in the round.",
    schema: r#"{"type":"object","properties":{"confirm":{"type":"string"}}}"#,
    handler: gpu_copycheck,
);
