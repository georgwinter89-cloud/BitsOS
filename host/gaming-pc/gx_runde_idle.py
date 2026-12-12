"""Wave 58 (DI): the round checks of DC's idle optimisation for gx-runde-eval.py, from the journal the round copies
off the Lexar: the step's arm (rdna4.dcn.idle_armed: the lit pipes, the CAB's ways and the MALL's size), the first
allow after the desktop (rdna4.dcn.idle_on), a stop with its reason (rdna4.dmub.idle_stopped), the dcn fields of
the power management's event 30 s after the desktop (rdna4.pm.idle), and Georg's word on the picture after the desktop
stood still ('=== georg {} ===', line 'dcn-idle: ...'). Wave 58 (IN): the CAB only on the step dal's replayed commit
(the trace's watermarks, the memory's p-state allowed): on the firmware's mode the stop names it, an arm says
uclk_pstate="allowed" (row idle-pstate)."""

from gx_runde_pm import quoted
from gx_runde_rows import georg, part

# The firmware's picture (2560 x 1440 ARGB8888) in a 64 MiB MALL: Linux's arithmetic gives 4 ways.
WAYS, MAX_CAB = 4, 64 << 20
# Stops that are no answer of the DMUB: the path did not start (an input missing), so its rows are not reached.
# The seam's gate (rdna4::idleseam::Unarmed): the step dal did not replay Linux's commit, so no CAB (row idle-pstate).
GATE = ("step dal could replay Linux's commit", "watermarks, not the trace's: no CAB", "not allowed: no CAB")
NOT_STARTED = ("power messages were not sent", "was not started", "fused off", "never said ready", "revision", "does not flip", "no lit pipe", "frame length") + GATE


def first(rd, name):
    e = rd.event(name)
    return e[0] if e else None


def stopped(rd):
    """(verdict, why) when the path stopped, else None."""
    e = first(rd, "rdna4.dmub.idle_stopped")
    if e is None:
        return None
    why = quoted(rd, e, "why")
    if any(w in why for w in NOT_STARTED):
        return "not reached", f"rdna4.dmub.idle_stopped (L{e.n}): the idle path did not start: {why[:120]}"
    return "refuted", f"rdna4.dmub.idle_stopped (L{e.n}): the DMUB's answer was not Linux's: {why[:120]}"


def pm_idle(rd):
    return first(rd, "rdna4.pm.idle")


def r_dcn_idle(rd):
    s = stopped(rd)
    if s:
        return s
    on = first(rd, "rdna4.dcn.idle_on")
    if on is None:
        return "not reached", "no rdna4.dcn.idle_on: the desktop never stood still long enough, or the step did not arm"
    said = georg(rd, "dcn-idle")
    what = f"rdna4.dcn.idle_on (L{on.n}): CAB with {on.fields.get('ways')} ways after Linux's hysteresis"
    if said:
        return "confirmed", f"{what}; Georg (L{said[0]}): {said[1][:80]}"
    return part(what, "Georg's word on the picture after the desktop stood still and moved again ('dcn-idle: ...')")


def r_idle_ways(rd):
    s = stopped(rd)
    if s and s[0] == "not reached":
        return s
    a = first(rd, "rdna4.dcn.idle_armed")
    if a is None:
        return "not reached", "no rdna4.dcn.idle_armed"
    ways, cab = a.fields.get("ways"), a.fields.get("max_cab")
    if ways != str(WAYS) or cab != str(MAX_CAB):
        return "refuted", f"rdna4.dcn.idle_armed (L{a.n}): {ways} ways in {cab} bytes, Linux's arithmetic for this card gives {WAYS} in {MAX_CAB}"
    return "confirmed", f"rdna4.dcn.idle_armed (L{a.n}): {ways} ways in a {MAX_CAB >> 20} MiB MALL"


def r_idle_trigger(rd):
    s = stopped(rd)
    if s:
        return s
    e = pm_idle(rd)
    if e is None or "dcn_allows" not in e.fields:
        return "not reached", "rdna4.pm.idle without the dcn fields"
    allows, off = e.fields.get("dcn_allows"), e.fields.get("dcn_disallows")
    if allows in (None, "0"):
        return "refuted", f"rdna4.pm.idle (L{e.n}): no CAB allow in 30 s of a desktop (state {e.fields.get('dcn_state')})"
    return part(f"rdna4.pm.idle (L{e.n}): {allows} allows, {off} disallows, state {e.fields.get('dcn_state')}", "a desktop with a still and a moving phase read twice")


def r_idle_cpu_writes(rd):
    s = stopped(rd)
    if s:
        return s
    e = pm_idle(rd)
    if e is None or "dcn_allows" not in e.fields:
        return "not reached", "rdna4.pm.idle without the dcn fields"
    if e.fields.get("dcn_unguarded") != "0":
        return "refuted", f"rdna4.pm.idle (L{e.n}): a present went into the shown buffer without leaving idle"
    return part(f"rdna4.pm.idle (L{e.n}): no unguarded present", "the console's text after a still desktop (Georg)")


def r_idle_mall_config(rd):
    s = stopped(rd)
    if s and s[0] == "not reached":
        return s
    a = first(rd, "rdna4.dcn.idle_armed")
    if a is None:
        return "not reached", "no rdna4.dcn.idle_armed"
    return part(f"rdna4.dcn.idle_armed (L{a.n}): the MALL configuration and the stream mask went out", "Georg's picture right after the boot's step")


def r_idle_pstate(rd):
    e = first(rd, "rdna4.dmub.idle_stopped")
    why = quoted(rd, e, "why") if e else ""
    if e and any(g in why for g in GATE):
        return "confirmed", f"rdna4.dmub.idle_stopped (L{e.n}): no CAB without Linux's replayed commit: {why[:100]}"
    a = first(rd, "rdna4.dcn.idle_armed")
    if a is None:
        return stopped(rd) or ("not reached", "no rdna4.dcn.idle_armed")
    told = quoted(rd, a, "uclk_pstate") if "uclk_pstate" in a.fields else "?"
    if told != "allowed":
        return "refuted", f"rdna4.dcn.idle_armed (L{a.n}): armed with the memory's p-state {told}, not after the step's allow"
    p = pm_idle(rd)
    at = f"; at idle CAB {p.fields.get('dcn_cab', '?')}, watermarks {quoted(rd, p, 'dal_wm') if 'dal_wm' in p.fields else '?'} (L{p.n})" if p else ""
    return part(f"rdna4.dcn.idle_armed (L{a.n}): the CAB armed after the step's allow{at}", "Georg's picture after a still desktop")


CHECKS = {
    "dcn-idle": r_dcn_idle,
    "idle-ways": r_idle_ways,
    "idle-trigger": r_idle_trigger,
    "idle-cpu-writes": r_idle_cpu_writes,
    "idle-mall-config": r_idle_mall_config,
    "idle-pstate": r_idle_pstate,
}
