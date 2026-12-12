"""The section-7 checks of the DMUB's start (wave 46, DU: the stage dmub), for gx-messung-eval.py. Each check stands on
the stage dmub (`row`), so a protocol written before wave 46 (GPUM0001, GPUM0002: no such stage) answers "not
measurable" for every row here, as it did before the rows existed."""

import re

from gx_messung_help import lines, nm, part, row

# What Linux's own start read on this card (plan/hw/gaming-pc-gpu-2026-11-18/init.txt lines 1960-2051, and the
# stick's dcn_4_0_1_dmcub.bin of 20.11. read by its documented layout): the VBIOS's bytes (CW3's top 0x8300e600),
# the meta's sizes, window 0, the DMUB's memory (332 pages, the trace's buffer event at init.txt line 280).
VBIOS = 0xE600
META = {"fw_region": 0x1A240, "trace": 0x10010, "shared": 0x500}
WINDOW0 = 0x59BA0
MEMORY = 0x14C000
# The wait: at most 1001 reads 100 us apart (dmub_srv_wait_for_auto_load(100000)); Linux's run took 43 in 4282 us.
WAIT = re.compile(r"WAIT \S+ # DMCUB_SCRATCH0 until .*: (\d+) reads in (\d+) us, last (0x[0-9a-f]+)")
# A DMUB that never said ready: warned of and the start went on, as Linux (Georg 21.11., row dmub-stop).
NOT_READY = r"^dmub: SCRATCH0 0x[0-9a-f]+ after \d+ reads 100 us apart: the DMUB did not say ready; the start goes on without it"


def r_vbios(p):
    r = row(p, "dmub")
    if r:
        return r
    found = p.stages["dmub"].has(r"^vbios: \d+ bytes from ACPI VFCT")
    if not found:
        return "refuted", "the stage dmub passed without its vbios line"
    n, t = found[0]
    size = int(re.search(r"(\d+) bytes", t).group(1))
    if size != VBIOS:
        return "refuted", f"{t} (L{n}): Linux's VBIOS was {VBIOS} bytes (CW3's top 0x8300e600)"
    return "confirmed", f"{t} (L{n})"


def r_layout(p):
    r = row(p, "dmub")
    if r:
        return r
    measured = [t for _, t in p.files if t.startswith("amdgpu/dcn_4_0_1_dmcub.bin ") and "measured=true" in t]
    if not measured:
        return "not measurable", "the stick's dcn_4_0_1_dmcub.bin is not the file of 20.11. (its FIRMWARE line says measured=false): its sizes are not the real file's"
    fw = p.stages["dmub"].has(r"^dmub firmware: ")
    mem = p.stages["dmub"].has(r"^dmub memory: ")
    if not fw or not mem:
        return "refuted", "the stage dmub passed without its firmware or memory line"
    t = fw[0][1]
    got = {k: int(m.group(1), 16) for k in META for m in [re.search(k + r" (0x[0-9a-f]+)", t)] if m}
    w0 = re.search(r"window 0: (0x[0-9a-f]+)", t)
    size = re.search(r"^dmub memory: (0x[0-9a-f]+) bytes", mem[0][1])
    if got != META or not w0 or int(w0.group(1), 16) != WINDOW0 or not size or int(size.group(1), 16) != MEMORY:
        return "refuted", f"{t}; {mem[0][1][:80]} ({lines(fw + mem)}): Linux's meta {META}, window 0 {WINDOW0:#x}, memory {MEMORY:#x}"
    return "confirmed", f"the meta's sizes, window 0 and the memory's {MEMORY:#x} bytes are Linux's ({lines(fw + mem)})"


def waits(p):
    return [(n, WAIT.search(t)) for n, t in p.stages["dmub"].answer if WAIT.search(t)]


def r_ready(p):
    if not p.ran("dmub"):
        return "not measurable", "the stage dmub did not run in this run"
    w = waits(p)
    if not w:
        return "not measurable", "the stage dmub did not reach its wait"
    n, m = w[-1]
    reads, us, last = int(m.group(1)), int(m.group(2)), int(m.group(3), 16)
    if last & 3 != 3:
        return "refuted", f"SCRATCH0 {last:#010x} after {reads} reads in {us} us (L{n}): the DMUB did not say ready within Linux's 1001 reads"
    return "confirmed", f"SCRATCH0 {last:#010x} after {reads} reads in {us} us (L{n}; Linux's run: 0x83 after 43 reads in 4282 us)"


def r_memory(p):
    r = row(p, "dmub")
    if r:
        return r
    late = p.stages["dmub"].has(NOT_READY)
    if late:
        return "not measurable", f"the DMUB did not say ready (L{late[0][0]}), so whether it read its memory does not show; this row is the first suspect (then: an HDP flush before the release)"
    return part("the DMUB said ready, so it read its windows", "whether every byte of the VBIOS reached it (the DMUB's own use of it shows only in the display's later work)")


def r_stop(p):
    if not p.ran("dmub"):
        return "not measurable", "the stage dmub did not run in this run"
    w = waits(p)
    if not w or int(w[-1][1].group(3), 16) & 3 == 3:
        return "not measurable", "the DMUB said ready: the warning did not come into play"
    late = p.stages["dmub"].has(NOT_READY)
    if not p.passed("dmub") or not late:
        return "refuted", f"the DMUB did not say ready (L{w[-1][0]}) and the stage did not pass with the warning; Linux goes on"
    return "confirmed", f"the DMUB did not say ready (L{late[0][0]}): warned of, the stage passed and the start went on without it, as Linux"


def r_bounds(p):
    r = row(p, "dmub")
    if r:
        return r
    mem = p.stages["dmub"].has(r"^dmub memory: ")
    if not mem:
        return "refuted", "the stage dmub passed without its memory line"
    return "confirmed", f"the file's windows lay out within the bounds: {mem[0][1][:120]} (L{mem[0][0]})"


def r_fused(p):
    r = row(p, "dmub")
    if r:
        return r
    fused = p.stages["dmub"].has(r"the DMUB is fused off")
    if fused:
        return "refuted", f"{fused[0][1][:120]} (L{fused[0][0]}): Linux's card has its DMUB (it read DMCUB_CNTL after CC_DC_PIPE_DIS)"
    return "confirmed", "DC_DMCUB_ENABLE 1: the stage went on past CC_DC_PIPE_DIS into the DMUB's start"


def r_power(p):
    v = r_ready(p)
    if v[0] != "confirmed":
        return v
    return "confirmed", f"the power taken as on and the DMUB said ready: {v[1]}"


CHECKS = {
    "dmub-vbios": r_vbios,
    "dmub-layout": r_layout,
    "dmub-ready": r_ready,
    "dmub-memory": r_memory,
    "dmub-picture": nm("the display look does not come with the measurement run; the round after wave 47 asks it (the start's `display_after`, the `gpu` tool's look after the stage call dmub)"),
    "dmub-stop": r_stop,
    "dmub-reload": nm("needs a Reload after dmub; the run switches the PC off instead"),
    "dmub-again": nm("the run calls fw once; a second fw in one boot is asked by hand only"),
    "dmub-half": nm("the run calls dmub once; a second call after a half start is asked by hand only"),
    "dmub-bounds": r_bounds,
    "dmub-fused": r_fused,
    "dmub-power": r_power,
}
