//! LO (wave 53): the 780M's config-space work of a run and a stop under the lock-order checker. Every Mini-PC boot
//! logged `lock.violation held=amdgpu.psp_live taking=pci.ecam/pci.cfg`: `fresh` held the PSP's lock across it. The
//! test runs `config`'s two ways in, the only ones `fresh` and `stop_chain` have; that those two call nothing else in
//! config space under the lock only the Mini-PC's boot shows (QEMU has no 780M). They run on the stick's xHCI
//! function, which its driver already switched on with DMA (`enable_device(true)` again changes nothing, and bus
//! master is not this test state's to switch off).

use super::*;
use ksync::{ViolationKind, lockdep};
use ktest::kassert;

type R = ktest::TestResult;

ktest::ktest!("gx.psp.config_outside_live", QemuOnly, config_outside_live);

const XHCI: u32 = 0x0c_03_30;

/// Violations with the PSP's lock held that no test injected.
fn psp_unexpected() -> u64 {
    lockdep::list().iter().filter(|v| v.held == "amdgpu.psp_live").map(|v| v.count - v.injected).sum()
}

fn config_outside_live() -> R {
    if !lockdep::enabled() {
        return ktest::fail("release build: the lock-order checker is off");
    }
    let f = pci::devices()
        .into_iter()
        .find(|f| f.class == XHCI && f.command() & 0x4 != 0)
        .ok_or("no xHCI function with bus master on (the ktest machine's stick controller)")?;
    let command = f.command();
    let dv = alloc::boxed::Box::new(State::new());
    let before = psp_unexpected();

    // The two ways in that `fresh` and `stop_chain` take, from a held lock as they do.
    let mut lines = Vec::new();
    let live = match enable_outside(&dv, dv.live.lock(), &f, &mut lines) {
        Ok(g) => g,
        Err(why) => return ktest::fail(&format!("bus master on the xHCI: {why} {lines:?}")),
    };
    kassert!(live.is_none(), "a run kept in a fresh state");
    lines.extend(back_outside(&dv, live, Some(BusBack::decide(&dv)), &f, true));
    let after = psp_unexpected();
    kassert!(after == before, "{} violations with amdgpu.psp_live held: {lines:?}", after - before);
    kassert!(lines.iter().any(|l| l.starts_with("bus master: on (command")), "no bus master line: {lines:?}");
    kassert!(lines.iter().any(|l| l.starts_with("bus master: left on, as found")), "bus master was switched off: {lines:?}");
    for when in ["before", "after enable", "after the run"] {
        kassert!(lines.iter().any(|l| l.starts_with(&format!("dma {when}: "))), "no dma {when} line: {lines:?}");
    }
    kassert!(f.command() == command && !dv.bus_master_ours.load(Ordering::Acquire), "the xHCI's command {:#06x} -> {:#06x}", command, f.command());
    kassert!(dv.live.owner().is_none(), "the PSP's lock is still held after the run's end");

    // A Quiesce in the gap (it does not take the tool's gate): the run is refused, nothing more switched.
    dv.jobs_off.store(true, Ordering::Release);
    let mut lines = Vec::new();
    let r = enable_outside(&dv, dv.live.lock(), &f, &mut lines).map(drop);
    kassert!(r.as_ref().is_err_and(|w| w.starts_with("the kernel is going down")), "a run after the Quiesce: {r:?} {lines:?}");
    kassert!(f.command() == command && dv.live.owner().is_none() && psp_unexpected() == before, "after the refusal: command {:#06x}, {lines:?}", f.command());

    // The old order, the same reads with the lock held: the checker reports exactly the boot's line.
    let (_, n) = lockdep::expect_violations(|| {
        let _held = dv.live.lock();
        f.dma_status()
    });
    let seen = lockdep::list().iter().any(|v| v.kind == ViolationKind::Order && v.held == "amdgpu.psp_live" && v.taking == "pci.cfg" && v.injected > 0);
    kassert!(n > 0 && seen, "config reads under amdgpu.psp_live: {n} violations, psp_live > pci.cfg seen {seen}");
    kassert!(psp_unexpected() == before, "the injected ones counted as unexpected");
    Ok(())
}
