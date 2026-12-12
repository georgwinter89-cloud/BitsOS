//! Wave 46 (DU, piece 16): the stage `dmub`, the display's microcontroller started as Linux's `dm_dmub_hw_init`
//! starts it (amdgpu_dm_dmub.c:138-325), between `pmfw` and `gcboot` as in Linux: `amdgpu_discovery.c:3683-3696`
//! adds the SMU, then the display, then GC, so `dm_hw_init` (amdgpu_dm.c:1361) runs right after `smu_hw_init`, and
//! the trace agrees (section smu ends at init.txt line 1883, the DMUB's start is lines 1960-2051, gc-boot begins at
//! 9151). Trace section `dmub`, cut out of `display` (which keeps its lines).
//!
//! | Linux | what |
//! |---|---|
//! | `dmub_srv_has_hw_support` -> `dmub_dcn401_is_supported` :330 | CC_DC_PIPE_DIS's DC_DMCUB_ENABLE |
//! | `dmub_srv_hw_reset` dmub_srv.c:971 -> `dmub_dcn401_reset` :69 | the windows' enables off, the mailboxes' pointers, SCRATCH0 and GPINT 0 |
//! | amdgpu_dm_dmub.c:207-232 | the BSS part, the VBIOS, zeros in the mailbox, the trace buffer, the firmware state and the shared state (memory) |
//! | `dmub_srv_hw_init` dmub_srv.c:802-969 | the reset again, CW3-CW6 and REGION5/6, outbox0, inbox1, outbox1, two interrupt enables, the boot options, the release |
//! | `dmub_srv_wait_for_auto_load(100000)` :1075-1097 | SCRATCH0 until dal_fw and mailbox_rdy, read every 100 us, at most 1001 times |
//!
//! No DMUB command: nothing goes into an inbox, GPINT is only cleared. The instruction part is the secure
//! processor's (`fwrest`), so window 0 and 1 are not written (Linux skips the backdoor load for a PSP load). A
//! SCRATCH0 that never says ready is warned of and the stage passes, as Linux (amdgpu_dm_dmub.c:252-254, Georg
//! 21.11., row `dmub-stop`): `State::not_ready` holds it, and nothing later sends to the DMUB. Not Linux's: a DMUB
//! found running is refused before any write (Linux would stop it with GPINT STOP_FW, a DMUB command, and a card
//! in that state is one that ran before: Georg's power-off rule); for the same reason a second `fw` in one boot is
//! refused once a DMUB register was written (`before_fw`), whether the DMUB said ready or not. No Reload hook:
//! Linux's fini and suspend do not hold the DMUB in reset again (amdgpu_dm.c:1640 sets a software power state
//! only), the DMUB's memory is VRAM, and a kernel after a Reload comes up only after a full power-off (row
//! `dmub-reload`).

use super::dmubfw::{self, Layout};
use super::dmubregs::{DmubRegs, TOP_ENABLE, TOPS};
use super::fwlist::{self, Id, Role};
use super::guard::Allow;
use super::linuxseq::rules::{Address, Rule};
use super::stage::{Ctx, Session, Stage, Stop, read_file, stop};
use super::vfct::{self, Ident};
use super::vram::{Bump, Layout as Vram};
use crate::gpucore::fwload::FwSource;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

/// The name the DMUB's memory is taken under from the card's VRAM manager (the rules read it back by it).
pub const BO: &str = "the DMUB's memory";
const PAGE: u64 = 4096;

/// What the stage made of the file, the VBIOS and the memory before the guard exists (`prepare`).
pub(super) struct Plan {
    pub(super) regs: DmubRegs,
    pub(super) layout: Layout,
    pub(super) vbios: Vec<u8>,
    pub(super) bss: Vec<u8>,
    pub(super) bo_mc: u64,
    pub(super) lines: Vec<String>,
}

/// The DMUB in this boot.
#[derive(Default)]
pub struct State {
    /// The DMUB's memory (VRAM offsets): taken once, never given back once the DMUB was told of it (`tried`).
    pub bo: Option<Range<u64>>,
    pub layout: Option<Layout>,
    pub(super) plan: Option<Result<Plan, Stop>>,
    /// A register of the DMUB was written in this boot, so it was told of its memory; nothing clears it.
    pub tried: bool,
    pub passed: bool,
    /// Linux's "DMUB unsupported on ASIC" (DC_DMCUB_ENABLE 0): passed with nothing written.
    pub unsupported: bool,
    /// SCRATCH0's last value and how many reads the wait took, when the DMUB said ready.
    pub ready: Option<(u32, u32)>,
    /// SCRATCH0's last value when the DMUB did not say ready within Linux's bound: the stage passed without it, as
    /// Linux, and the DMUB takes no command.
    pub not_ready: Option<u32>,
    /// The VBIOS image from VFCT and the table's bus when it was not the card's: read once per boot, so a stage
    /// call that stopped before any write and is asked again does not map the firmware's table again.
    pub vbios: Option<(Vec<u8>, Option<u8>)>,
}

impl State {
    pub const fn new() -> State {
        State { bo: None, layout: None, plan: None, tried: false, passed: false, unsupported: false, ready: None, not_ready: None, vbios: None }
    }

    /// The secure processor loaded the DMUB's program anew (`fwrest` on a later ring, which `before_fw` lets come
    /// only while no DMUB register was written in this boot: a DMUB found fused off, or a start refused before any
    /// write): its start is due again, in the same memory.
    pub fn reloaded(&mut self) {
        (self.passed, self.unsupported, self.ready, self.not_ready, self.plan) = (false, false, None, None, None);
    }

    pub fn describe(&self) -> String {
        match (self.passed, self.tried, self.ready, self.not_ready) {
            (true, _, _, _) if self.unsupported => String::from("dmub fused off (nothing written)"),
            (true, _, Some((v, n)), _) => format!("dmub running (SCRATCH0 {v:#x} after {n} reads)"),
            (true, _, None, Some(last)) => format!("dmub released but never said ready (SCRATCH0 {last:#x} after {} reads; the start went on without it, as Linux; no command goes to it, not again in this boot)", super::dmubrun::READS),
            (_, true, _, _) => String::from("dmub stopped half-way (its registers were written; not again in this boot)"),
            _ => String::from("dmub not started"),
        }
    }
}

/// Before a second `fw` in one boot (`stage_fw::fw`), before any access: its `fwrest` would load the DMUB's
/// program (LOAD_IP_FW 51) over a DMUB this boot wrote. Linux stops a running DMUB first (GPINT STOP_FW, a DMUB
/// command BitsOS does not send), and the trace shows the secure processor's load holding the DMUB in reset only
/// for the first load of a boot, over the VBIOS's DMUB. After the card ran it comes up only after a full
/// power-off (Georg 20.11.).
pub fn before_fw(s: &State) -> Result<(), Stop> {
    if s.tried {
        return Err(stop(
            "das Steuerprogramm der Anzeige wurde in diesem Start schon gestartet: erst den Rechner ganz ausschalten",
            "dmub wrote the DMUB's registers in this boot: a second fw would have fwrest load the DMUB's program over it (Linux stops it first with GPINT STOP_FW, a DMUB command; that the load holds a started DMUB in reset is not shown); power off first",
        ));
    }
    Ok(())
}

pub fn is_mine(stage: Stage) -> bool {
    stage == Stage::Dmub
}

/// The card as Linux matches the VFCT's images.
pub fn ident(c: &Ctx) -> Ident {
    Ident { bus: c.facts.key.bus, slot: c.facts.key.dev, func: c.facts.key.func, vendor: c.facts.vendor, device: c.facts.device }
}

/// Everything the stage checks and takes before any access, kept for `run`.
pub fn prepare(s: &mut Session, c: &Ctx, files: &mut dyn FwSource) {
    let p = plan(s, c, files);
    s.dmub.plan = Some(p);
}

fn plan(s: &mut Session, c: &Ctx, files: &mut dyn FwSource) -> Result<Plan, Stop> {
    if s.dmub.passed && s.dmub.not_ready.is_some() {
        return Err(stop("das Steuerprogramm der Anzeige wurde in diesem Start schon gestartet und meldete sich nicht: erst den Rechner ganz ausschalten", "dmub released the DMUB in this boot and it never said ready: a second run is refused (a DMUB released once is stopped only by a DMUB command)"));
    }
    if s.dmub.passed {
        return Err(stop("das Steuerprogramm der Anzeige läuft schon", "dmub ran in this boot: a second run is refused"));
    }
    if s.dmub.tried {
        return Err(stop("das Steuerprogramm der Anzeige wurde in diesem Start schon angefasst und blieb stehen: erst ausschalten", "dmub stopped half-way in this boot after it wrote registers: a DMUB released once is stopped only by a DMUB command"));
    }
    let regs = DmubRegs::from(&c.att.discovery).ok_or_else(|| stop("Bauteilliste nennt die Anzeige nicht", "no DMU base for the DMUB's registers inside BAR5"))?;
    let l = s.layout.clone().ok_or_else(|| stop("zuerst den Speicher der Karte einrichten", "no VRAM layout in this boot: the stage gmc plans it"))?;
    let plain = fwlist::file_of(Role::Dmcub).ok_or_else(|| stop("unerwarteter Fehler", "fwlist::FILES names no file of the DMUB"))?;
    let name = fwlist::name_for(plain, c.facts.device, c.facts.revision);
    let file = read_file(files, name)?;
    let fw = dmubfw::parse(&file).map_err(|e| stop("die Datei des Steuerprogramms der Anzeige passt nicht", format!("{name}: {e:?}")))?;
    let loaded = s.loaded.iter().find(|x| x.0 == Id::Dmcub).ok_or_else(|| stop("zuerst das Video- und Bildprogramm laden", "the secure processor's load of the DMUB's program (LOAD_IP_FW 51) is not on record in this boot"))?;
    if loaded.2 != fw.inst_const_bytes {
        return Err(stop("die Datei des Steuerprogramms der Anzeige ist nicht die geladene", format!("{name}: inst_const_bytes {:#x}, the secure processor got {:#x}", fw.inst_const_bytes, loaded.2)));
    }
    if s.dmub.vbios.is_none() {
        s.dmub.vbios = Some(vbios(files, ident(c))?);
    }
    let vbios = s.dmub.vbios.clone().ok_or_else(|| stop("unerwarteter Fehler", "the VBIOS was not kept"))?;
    let sizes = dmubfw::sizes(&fw, vbios.0.len() as u32);
    let layout = dmubfw::layout(sizes).map_err(|e| stop("die Datei des Steuerprogramms der Anzeige passt nicht", format!("{name}: the DMUB's windows: {e:?}")))?;
    let bss = file[fw.bss.clone()].to_vec();
    drop(file);
    let bump = s.bump.as_mut().ok_or_else(|| stop("zuerst den Speicher der Karte einrichten", "no VRAM manager in this boot"))?;
    let bo = take(&mut s.dmub, bump, u64::from(layout.fb_size))?;
    s.dmub.layout = Some(layout);
    let bo_mc = l.mc(bo.start);
    let mut lines = Vec::new();
    lines.push(match fw.meta {
        Some(m) => format!(
            "dmub firmware: version {:#010x}, inst const {:#x} bytes (window 0: {:#x}), bss {:#x}; meta at {:#x}: fw_region {:#x}, trace {:#x}, shared {:#x}, version {:#010x}",
            fw.version, fw.inst_const_bytes, fw.inst_size, fw.bss.len(), m.at, m.fw_region_size, m.trace_buffer_size, m.shared_state_size, m.fw_version
        ),
        None => format!("dmub firmware: version {:#010x}, inst const {:#x} bytes, bss {:#x}; no meta: Linux's defaults (64 KiB firmware state and trace buffer)", fw.version, fw.inst_const_bytes, fw.bss.len()),
    });
    lines.push(format!("vbios: {} bytes from ACPI VFCT (ATOM){}", vbios.0.len(), vbios.1.map_or(String::new(), |b| format!(", the table's bus {b:#x} differs: matched by identity as Linux does"))));
    lines.push(format!("dmub memory: {:#x} bytes at vram {:#x} (mc {bo_mc:#x}), windows {:x?}..{:x?}", layout.fb_size, bo.start, layout.base, layout.top));
    Ok(Plan { regs, layout, vbios: vbios.0, bss, bo_mc, lines })
}

/// The VBIOS image Linux copies, and the table's bus when it was not the card's.
fn vbios(files: &mut dyn FwSource, me: Ident) -> Result<(Vec<u8>, Option<u8>), Stop> {
    let table = match files.read(vfct::PATH) {
        Ok(Some(t)) => t,
        Ok(None) => return Err(stop("die Firmware des Rechners nennt das Startprogramm der Karte nicht", "no ACPI VFCT table (Linux fetched the VBIOS from VFCT on this board)")),
        Err(e) => return Err(stop("die Firmware des Rechners nennt das Startprogramm der Karte nicht", format!("ACPI VFCT: {e:?}"))),
    };
    let f = vfct::find(&table, me).map_err(|e| stop("das Startprogramm der Karte in der Firmware des Rechners passt nicht", format!("ACPI VFCT: {e:?}")))?;
    Ok((table[f.image].to_vec(), f.other_bus))
}

/// The DMUB's memory: taken at the first call that gets this far. A taken range goes back when another size is
/// needed: the card was never told of it, since `plan` refuses before this once a DMUB register was written.
fn take(st: &mut State, bump: &mut Bump, bytes: u64) -> Result<Range<u64>, Stop> {
    if let Some(bo) = st.bo.clone() {
        if bo.end - bo.start == bytes.next_multiple_of(PAGE) {
            return Ok(bo);
        }
        bump.give_back(&bo);
        st.bo = None;
    }
    let bo = bump.take(BO, bytes, PAGE).map_err(|e| stop("kein Platz im Speicher der Karte", format!("{e:?}")))?;
    st.bo = Some(bo.clone());
    Ok(bo)
}

/// What the stage may write: Linux's 44 registers of the section and the DMUB's memory; nothing when the plan
/// stopped (the stage then refuses before any access).
pub fn allow(s: &Session) -> Allow {
    match s.dmub.plan.as_ref() {
        Some(Ok(p)) => Allow { stage: Stage::Dmub.name(), regs: p.regs.bytes(), mem: alloc::vec![p.bo_mc..p.bo_mc + u64::from(p.layout.fb_size)] },
        _ => Allow { stage: Stage::Dmub.name(), regs: Vec::new(), mem: Vec::new() },
    }
}

/// The section's declared differences: the six windows' addresses lie in the DMUB's memory as the VRAM manager's
/// own record has it (by name), each with the bytes Linux's window had (its top less its base, as the section's
/// writes show: the tops themselves are compared as they are). Each rule's range is the whole memory, so a window
/// pointed at another window's place in it would pass this rule: the layout is not in what the rules get
/// (`chainseq::Chosen`), and which window lies where is held by `tests/rdna4dmub.rs` (the stage's writes at the
/// layout's offsets) and `tests/rdna4dmubfw.rs` (the layout at Linux's relative offsets).
pub fn linux_rules(l: &Vram, b: &Bump) -> Result<Vec<Rule>, &'static str> {
    let (_, r) = b.taken.iter().find(|(w, _)| *w == BO).ok_or("the VRAM manager's record holds no DMUB memory, so the section's addresses have no rule")?;
    let within = l.mc(r.start)..l.mc(r.end);
    let sec = super::linuxseq::section("dmub").map_err(|_| "no section dmub in the kernel")?;
    let bytes = window_bytes(&sec).ok_or("the section dmub holds no window tops")?;
    const WHY: &str = "the DMUB's windows lie in BitsOS's own VRAM, taken by the card's VRAM manager (the rule holds the whole memory; each window's place in it is the layout's test)";
    let pairs = [
        ("DMCUB_REGION3_CW3_OFFSET", "DMCUB_REGION3_CW3_OFFSET_HIGH", bytes[0]),
        ("DMCUB_REGION3_CW4_OFFSET", "DMCUB_REGION3_CW4_OFFSET_HIGH", bytes[1]),
        ("DMCUB_REGION3_CW5_OFFSET", "DMCUB_REGION3_CW5_OFFSET_HIGH", bytes[2]),
        ("DMCUB_REGION5_OFFSET", "DMCUB_REGION5_OFFSET_HIGH", bytes[2]),
        ("DMCUB_REGION3_CW6_OFFSET", "DMCUB_REGION3_CW6_OFFSET_HIGH", bytes[3]),
        ("DMCUB_REGION6_OFFSET", "DMCUB_REGION6_OFFSET_HIGH", bytes[4]),
    ];
    let mut rules: Vec<Rule> = pairs.iter().map(|&(lo, hi, bytes)| Rule::Address(Address { lo, hi: Some(hi), shift: 0, keep: 0, align: 256, within: within.clone(), bytes, why: WHY })).collect();
    rules.extend(TOPS.iter().map(|top| Rule::Update { reg: top.name, mask: TOP_ENABLE, set: 0, why: RESET_WHY }));
    Ok(rules)
}

/// Round 3 (25.11.2026): on the card's first boot by BitsOS, CW7 held another value than on Linux's boot
/// (0x87000c88 there), and the trail check stopped at the write derived from it.
const RESET_WHY: &str = "the reset clears each window's enable on what the card holds (dmub_dcn401_reset, REG_UPDATE of DMCUB_REGION3_CWn_ENABLE): what it held before is the firmware's and the boot's doing";

/// The bytes of CW3, CW4, CW5, CW6 and REGION6 in Linux's section: a CW's top less its DMUB base (both under the
/// field's 29 bits), REGION6's top plus one.
pub fn window_bytes(sec: &super::linuxseq::Section) -> Option<[u64; 5]> {
    use super::linuxseq::What;
    use super::dmubregs::TOP_MASK as MASK;
    let top = |name: &str| sec.lines.iter().rev().find_map(|l| match l.what {
        What::Write { name: n, value, .. } if n == name => Some(value & MASK),
        _ => None,
    });
    let base = |name: &str| sec.lines.iter().find_map(|l| match l.what {
        What::Write { name: n, value, .. } if n == name => Some(value & MASK),
        _ => None,
    });
    let cw = |i: u32| Some(u64::from(top(&format!("DMCUB_REGION3_CW{i}_TOP_ADDRESS"))?.checked_sub(base(&format!("DMCUB_REGION3_CW{i}_BASE_ADDRESS"))?)?));
    Some([cw(3)?, cw(4)?, cw(5)?, cw(6)?, u64::from(top("DMCUB_REGION6_TOP_ADDRESS")?) + 1])
}
