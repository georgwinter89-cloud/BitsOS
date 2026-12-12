"""Wave 50 (PM): the section-7 rows of the RX 9070 XT's power management for gx-messung-eval.py. The measurement run
makes the stage late (Linux's late init: clock and power gating), so its rows on the gating are judged from the
protocol; GFXOFF, the idle power and the display's part (wave 58: the step dal and its rows dal-*) belong to the
start at boot (the step dal and the thread livepm come after the flip), which the round reads from the journal
(gx_runde_pm.py)."""

from gx_messung_help import lines, nm, row
from gx_messung_proto import access

BOOT = "a row of the start at boot (the power management's thread starts after the flip), which the measurement run does not make: the round after wave 50 checks it"


def late_trail(p):
    return [(n, a) for n, a in ((n, access(t)) for n, t in p.stages["late"].spur) if a]


def r_late_order(p):
    r = row(p, "ringtest", "late")
    if r:
        return r
    order = list(p.order)
    if order.index("late") != order.index("ringtest") + 1:
        return "refuted", f"late does not follow ringtest: {order[-4:]}"
    return "confirmed", "late ran right after ringtest and passed; Linux's IB tests come 2 s after its late init, BitsOS's rungs before it"


def r_late_gating(p):
    r = row(p, "late")
    if r:
        return r
    v = p.stages["late"].vergleich or {}
    if v.get("said") != "equal" or v.get("answers", "0") != "0":
        return "refuted", f"late's comparison says {v.get('said')} with {v.get('answers')} answers not Linux's (the card answered the gating's reads otherwise, so its conditional writes differ)"
    ovr = [a for _, a in late_trail(p) if a["k"] == "W" and a["name"] == "RLC_CGTT_MGCG_OVERRIDE"]
    return "confirmed", f"every read of the gating was the trace's and every write Linux's; RLC_CGTT_MGCG_OVERRIDE ends at {ovr[-1]['value']:#x}" if ovr else "late equal to Linux's unit"


def r_late_od_table(p):
    r = row(p, "late")
    if r:
        return r
    trail = late_trail(p)
    od = [n for i, (n, a) in enumerate(trail) if a["k"] == "W" and a["name"] == "MP1_SMN_C2PMSG_82" and a["value"] == 8]
    if od or any(a["name"].startswith("MP1_SMN_C2PMSG") for _, a in trail):
        return "refuted", f"late reached the SMU's mailbox ({lines([(n, '') for n in od]) or 'see its trail'})"
    return "confirmed", "late sends nothing to the SMU: no OverDrive table read (Georg decides), no metrics read of smu_late_init"


CHECKS = {
    "late-order": r_late_order,
    "late-gating": r_late_gating,
    "late-od-table": r_late_od_table,
    "late-smu": r_late_od_table,
    "gfxoff-allow": nm(BOOT),
    "gfxoff-gc-access": nm(BOOT),
    "pm-idle-power": nm(BOOT),
    "pm-cause": nm(BOOT),
    "profile-3d": nm("Georg decides; not built: the trace (OverDrive on) and Linux's default (OverDrive off) disagree"),
    "dal-static": nm("the step dal belongs to the start at boot, after the flip; " + BOOT),
    "dal-mode": nm("the mode comparison runs in the step dal; " + BOOT),
    "dal-wm-addr": nm("the watermark table goes in the step dal; " + BOOT),
    "dal-replay": nm("the replay runs only on the trace's mode, in the step dal; " + BOOT),
    "dal-pipe-state": nm("the p-state allow comes only on the trace's mode, in the step dal; " + BOOT),
    "dal-fams2": nm("the commit's DMUB part is read from the trace in the step dal; " + BOOT),
    "dal-reg-update": nm("the hub's burst goes only on a replayable commit, in the step dal; " + BOOT),
    "dal-status": nm("the display's mailbox is driven only by the step dal; " + BOOT),
    "dal-hang": nm("a hang after the step dal; " + BOOT),
    "dal-reload": nm("a Reload after the step dal; " + BOOT),
    "dcn-idle": nm("a row of the start at boot (wave 58: the idle path starts after the flip), which the measurement run does not make: the round reads rdna4.dcn.idle_on and rdna4.pm.idle's dcn fields"),
    "idle-ways": nm("a row of the start at boot (wave 58): the round reads rdna4.dcn.idle_armed"),
    "idle-trigger": nm("a row of the start at boot (wave 58): the round reads rdna4.pm.idle's dcn counts"),
    "idle-cpu-writes": nm("a row of the start at boot (wave 58): the round reads rdna4.pm.idle's dcn_unguarded"),
    "idle-mall-config": nm("a row of the start at boot (wave 58): the round reads rdna4.dcn.idle_armed and Georg sees the picture"),
    "idle-pstate": nm("a row of the start at boot (wave 58): the round reads rdna4.dmub.idle_stopped's gate on the firmware's mode, or rdna4.dcn.idle_armed's uclk_pstate (allowed) beside rdna4.pm.idle's dcn_cab"),
    "dal-self-refresh": nm("the step dal reads the hub's self-refresh force at boot, after the flip; " + BOOT),
    "metrics-series": nm("Georg decides; " + BOOT),
}
