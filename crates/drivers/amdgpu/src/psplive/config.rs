//! The 780M's PCI configuration work around a run and a stop: bus master on before, off again after, the DMA status
//! lines. CONTRACTS R5 puts pci.enable > pci.cfg > pci.ecam outside every subsystem lock, so all of it runs with the
//! PSP's lock (`amdgpu.psp_live`) let go: the two ways in take the caller's guard by value and drop it first, and the
//! steps themselves are private here, so no caller can reach them with the lock held. Linux's amdgpu has the same
//! order: its config-space work (`pci_enable_device` in `amdgpu_pci_probe`, `pci_set_master` in `ih_v6_1_irq_init`
//! and on resume) runs with no driver lock held, and `psp->mutex` covers one command buffer only. Switching bus
//! master per run, and with it letting the lock go in the middle of a run, is this driver's own (Linux switches it
//! once at probe); runs, stops and resets stay one at a time without the lock because every caller holds the tool's
//! gate (`ToolGate`).

use super::*;

pub(super) type LiveGuard<'a> = ksync::MutexGuard<'a, Option<Live>>;

/// Bus master on for a run, with the PSP's lock let go, then the lock again with nothing kept. `Err`: the refusal,
/// no PSP register written; bus master is back as this driver found it, except under a run kept meanwhile (it needs
/// bus master).
pub(super) fn enable_outside<'a>(dv: &'a State, live: LiveGuard<'a>, f: &pci::PciFunction, lines: &mut Vec<String>) -> Result<LiveGuard<'a>, String> {
    drop(live);
    if bus_master_on(dv, f, lines).is_err() {
        return Err(String::from("bus master could not be switched on: no PSP register written"));
    }
    let Some(live) = dv.live.lock_timeout(WAIT_NS) else {
        bus_master_back(dv, f, lines);
        return Err(String::from("busy: another run holds the PSP (after bus master went on)"));
    };
    if live.is_some() {
        // Impossible while every caller holds the tool's gate.
        return Err(String::from("a run was kept while bus master went on (another caller): nothing started"));
    }
    // The Quiesce hook does not take the tool's gate: in the gap above it may have found the PSP idle and switched
    // bus master off; either way no PSP stage may start into a kernel that is going down.
    if dv.jobs_off.load(Ordering::Acquire) {
        drop(live);
        bus_master_back(dv, f, lines);
        return Err(String::from("the kernel is going down (its Quiesce ran while bus master went on): no PSP register written"));
    }
    Ok(live)
}

/// A run's end or a stop: the PSP's lock let go, then bus master as `back` decided under it (`None`: left as it is)
/// and, for a run, the DMA status after it. The lines, for the caller to put where they always stood.
pub(super) fn back_outside(dv: &State, live: LiveGuard<'_>, back: Option<BusBack>, f: &pci::PciFunction, dma_after: bool) -> Vec<String> {
    drop(live);
    let mut out = Vec::new();
    if let Some(b) = back {
        b.apply(dv, f, &mut out);
    }
    if dma_after {
        out.extend(dma_lines(f, "after the run"));
    }
    out
}

/// Bus master on the function and every bridge above it for a run, with the DMA status before and after. `Err`:
/// its line says why, and bus master is back as this driver found it.
fn bus_master_on(dv: &State, f: &pci::PciFunction, lines: &mut Vec<String>) -> Result<(), ()> {
    lines.extend(dma_lines(f, "before"));
    let had_master = f.command() & 0x4 != 0;
    if had_master && !dv.bus_master_ours.load(Ordering::Acquire) && inherited_note().is_some_and(|n| n.bus_master_left_on) && !dv.bus_master_inherited.swap(true, Ordering::AcqRel) {
        dv.bus_master_ours.store(true, Ordering::Release);
        lines.push(String::from("bus master: found on, left by the kernel before (its note): this driver switches it off again"));
    }
    // Recorded before the switch: a failure half-way (some bridges set) is still ours to set back.
    if !had_master {
        dv.bus_master_ours.store(true, Ordering::Release);
    }
    match f.enable_device(true) {
        Ok(e) => {
            lines.push(format!("bus master: on (command {:#06x}; bridges switched on: {})", e.command, e.bridges_bus_master.iter().map(|l| format!("{l}")).collect::<Vec<_>>().join(" ")));
        }
        Err(e) => {
            lines.push(format!("enable_device failed: {e}"));
            bus_master_back(dv, f, lines);
            return Err(());
        }
    }
    lines.extend(dma_lines(f, "after enable"));
    Ok(())
}

/// What a stop (or a run's end) does with bus master, and the line it prints (GX-7f: every stop prints one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusChoice {
    /// A quarantined PSP may still use its buffers: left on.
    Quarantined,
    /// This driver switched it on (or took it over from the kernel before's note): off again.
    SwitchOff,
    /// On, but not by this driver: not ours to switch off.
    NotOurs,
    /// Off, as found.
    AsFound,
    /// A ring and TMR are kept: stays on.
    Kept,
}

pub fn bus_choice(quarantined: bool, ours: bool, on_now: bool) -> BusChoice {
    match (quarantined, ours, on_now) {
        (true, _, _) => BusChoice::Quarantined,
        (false, true, _) => BusChoice::SwitchOff,
        (false, false, true) => BusChoice::NotOurs,
        (false, false, false) => BusChoice::AsFound,
    }
}

/// `off`: what `disable_device` reported (bus master was on, refused, incomplete) for `SwitchOff`.
pub fn bus_line(c: BusChoice, off: Option<(bool, bool, bool)>) -> String {
    match c {
        BusChoice::Quarantined => String::from("bus master: left on (a quarantined PSP may still use its buffers; reboot)"),
        BusChoice::SwitchOff => {
            let (was_on, refused, incomplete) = off.unwrap_or((false, false, true));
            format!("bus master: off again on the function (was on: {was_on}, refused {refused}, incomplete {incomplete})")
        }
        BusChoice::NotOurs => String::from("bus master: left on, as found (it was on before this driver switched anything, and no note says the kernel before left it: not ours to switch off; the engines this driver started are stopped)"),
        BusChoice::AsFound => String::from("bus master: off (as found)"),
        BusChoice::Kept => String::from("bus master: stays on (TMR and ring are kept)"),
    }
}

/// What a run's end or a stop does with bus master: decided under the PSP's lock (the note says it), done after it.
pub(super) struct BusBack {
    quarantined: bool,
    ours: bool,
}

impl BusBack {
    pub(super) fn decide(dv: &State) -> BusBack {
        let quarantined = dv.quarantined.load(Ordering::Acquire) > 0;
        BusBack { quarantined, ours: !quarantined && dv.bus_master_ours.load(Ordering::Acquire) }
    }

    /// Whether bus master is still this driver's once `apply` ran (the note's `bus_master_left_on`).
    pub(super) fn left_ours(&self, dv: &State) -> bool {
        !self.ours && dv.bus_master_ours.load(Ordering::Acquire)
    }

    /// Bus master off on the function when this driver switched it on (bridges stay, as `disable_device` does) and no
    /// PSP is quarantined; the line says which.
    fn apply(self, dv: &State, f: &pci::PciFunction, out: &mut Vec<String>) {
        let off = self.ours.then(|| f.disable_device_logged()).map(|d| (d.bus_master_was_on, d.refused, d.incomplete));
        // Given up only once the function is off: a Quiesce in between still finds it ours and switches it off itself.
        if self.ours {
            dv.bus_master_ours.store(false, Ordering::Release);
        }
        out.push(bus_line(bus_choice(self.quarantined, self.ours, f.command() & 0x4 != 0), off));
    }
}

/// `BusBack` decided and done at once, with the PSP's lock not held.
fn bus_master_back(dv: &State, f: &pci::PciFunction, out: &mut Vec<String>) {
    BusBack::decide(dv).apply(dv, f, out);
}

fn dma_lines(f: &pci::PciFunction, when: &str) -> Vec<String> {
    f.dma_status()
        .iter()
        .map(|s| format!("dma {when}: {} command {:#06x} status {:#06x} bus master {} trouble {}", s.at, s.command, s.status, s.bus_master(), s.trouble()))
        .collect()
}
