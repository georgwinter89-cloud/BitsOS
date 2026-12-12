"""Wave 45 (RT): the section-7 rows of the card's kept owner and its start at boot for gx-messung-eval.py. The
measurement run drives the card through the same owner (crates/drivers/amdgpu/src/rdna4/owner.rs), so its LOG
lines name the owner's mappings once a run is made with wave 45; everything else of these rows belongs to the boot
start, which no measurement run makes: the round after wave 47 checks them at boot (plan/spec/gpu-rdna4.md
section 7)."""

from gx_messung_help import lines, nm, part

BOOT = "a row of the start at boot, which the measurement run does not make: the round after wave 47 checks it"


def r_bar0_wc(p):
    found = [(n, t) for n, t in p.logs if "rdna4.owner" in t]
    if not found:
        return "not measurable", "no line of the card's owner: this run was made before wave 45"
    return part(f"the owner mapped the card's BARs for the run ({lines(found)})", "the page sizes and the time of the mapping (mm's debug lines, not stored in the protocol)")


CHECKS = {
    "boot-warm": nm(BOOT),
    "bar0-wc": r_bar0_wc,
    "stage-mem-wc": nm("needs a run on the card made with wave 45; the runs of 19.11. and 20.11. wrote VRAM through uncached windows"),
    "bar2-pages": nm("needs a run on the card made with wave 45; every doorbell rung so far lies in BAR2's first page"),
    "hook-latency": nm(BOOT),
    "boot-stop": nm("Georg decides; " + BOOT),
    "boot-hang": nm(BOOT),
    "boot-time": nm(BOOT),
    "boot-sdmatest": nm(BOOT),
    "boot-node-time": nm(BOOT),
    "hang-picture": nm("Georg decides; " + BOOT),
    "boot-gaming-screen": nm("Georg decides; " + BOOT),
    "node-flip-order": nm(BOOT),
    "late-init": nm(BOOT),
    "reload-job-thread": nm(BOOT),
    "boot-live-steps": nm(BOOT),
}
