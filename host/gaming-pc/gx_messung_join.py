"""The section-7 checks of wave 46's joins (IN), for gx-messung-eval.py. The measurement run neither flips nor runs a
program's job; the first of both come with wave 47's boot, so the round after wave 47 asks those rows. The DMUB's
start without DC's writes before it stands on the stage dmub's wait."""

from gx_messung_dmub import r_ready
from gx_messung_help import nm, part

ASK = "not the measurement run; the round after wave 47 asks it"


def r_predisplay(p):
    v = r_ready(p)
    if v[0] != "confirmed":
        return v
    return part(f"the DMUB said ready without DC's 19 writes before it: {v[1]}", "the HPD state after the stage (the protocol reads no HPD register; the `gpu` tool's look after the stage call dmub)")


CHECKS = {
    "vblank-polled": nm("the pace line of the first flips at boot (frame period, landing, vblank sequence), " + ASK),
    "dmub-predisplay": r_predisplay,
    "reserved-vmid-grab": nm("a program that reserves a VMID, its jobs in the job half's lines, " + ASK),
}
