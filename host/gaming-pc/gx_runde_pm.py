"""Wave 50 (PM): the round checks of the power management's rows for gx-runde-eval.py, from the journal the round
copies off the Lexar: the thread's one event 30 s after the desktop came up (rdna4.pm.idle: the SMU's metrics, GFXOFF,
the gating), GFXOFF's failures (rdna4.gfxoff.failed) and Georg's own reading of his power meter ('=== georg {} ===',
line 'pm-idle-power: ...'). Wave 58 (DS): the step dal's lines (rdna4.dal.told, rdna4.dal.mode_unknown,
rdna4.dal.stopped, rdna4.dal.not_run; dal-fams2 by the fams2= of rdna4.dal.mode_unknown); dal-hang and dal-reload keep
the measurement's not-measurable words. Wave 58 (IN): the hub's self-refresh force as the step found it (rdna4.dal.told's
self_refresh, row dal-self-refresh); pm-idle-power and pm-cause name the idle path's CAB (rdna4.pm.idle's dcn_cab)
beside the p-state the step told; the idle path's own rows are gx_runde_idle.py's."""

import re

from gx_runde_rows import georg, part


def idle(rd):
    e = rd.event("rdna4.pm.idle")
    return e[0] if e else None


def quoted(rd, e, key):
    """A field with spaces as the journal writes it (key="..."), which the round file's field split cuts."""
    m = re.search(key + r'="([^"]*)"', rd.raw[e.n - 1])
    return m.group(1) if m else e.fields.get(key, e.message)


def num(e, key):
    try:
        return int(e.fields.get(key, ""))
    except ValueError:
        return None


def r_gfxoff_allow(rd):
    failed = rd.event("rdna4.gfxoff.failed")
    if failed:
        return "refuted", f"rdna4.gfxoff.failed (L{failed[0].n}): {quoted(rd, failed[0], 'what')[:120]}"
    e = idle(rd)
    if e is None:
        return "not reached", "the journal has no rdna4.pm.idle (the desktop did not stand 30 s, or the thread did not start)"
    if e.fields.get("gfxoff_allowed") != "true":
        return "refuted", f"rdna4.pm.idle (L{e.n}): GFXOFF not allowed 30 s after the desktop came up ({e.fields.get('gfxoff_allows')} allows)"
    return "confirmed", f"rdna4.pm.idle (L{e.n}): GFXOFF allowed ({e.fields.get('gfxoff_allows')} allows), no failed message"


def r_gfxoff_gc_access(rd):
    e = idle(rd)
    if e is None or e.fields.get("gfxoff_allowed") != "true":
        return "not reached", "GFXOFF was not allowed in this round (row gfxoff-allow)"
    # The copy-engine check loses the card on purpose (row round-copycheck): a loss after its start is its own.
    asked = rd.event("rdna4.copycheck_start")
    lost = [x for x in rd.event("rdna4.lost") if not any(c.n < x.n for c in asked)]
    if lost:
        return "refuted", f"the card was lost (L{lost[0].n}) in a boot with GFXOFF allowed: look whether a GC access came without a hold"
    what = "and the card not lost" if not rd.event("rdna4.lost") else "and the card lost only by the copy-engine check"
    return part(f"GFXOFF allowed (L{e.n}) {what}", "a GC access while asleep on purpose (none is made: every reader holds)")


def r_pm_idle_power(rd):
    e = idle(rd)
    if e is None:
        return "not reached", "the journal has no rdna4.pm.idle"
    said = georg(rd, "pm-idle-power")
    what = f"the card says {e.fields.get('power_w')} W (board {e.fields.get('board_w')} W) at idle, gfx {e.fields.get('gfxclk')} MHz at {e.fields.get('gfx_busy')} % busy (L{e.n}){display(rd, e)}; Linux idles at 26 W"
    if said:
        return "confirmed", f"{what}; Georg's meter (L{said[0]}): {said[1][:80]}"
    return part(what, "Georg's power meter after a minute on the desktop ('=== georg {} ===' line 'pm-idle-power: ...')")


def r_pm_cause(rd):
    e = idle(rd)
    if e is None:
        return "not reached", "the journal has no rdna4.pm.idle"
    power, busy, clk = num(e, "power_w"), num(e, "gfx_busy"), num(e, "gfxclk")
    if None in (power, busy, clk):
        return "refuted", f"rdna4.pm.idle (L{e.n}) without power_w, gfx_busy or gfxclk"
    if power <= 60:
        return "confirmed", f"{power} W at idle (L{e.n}): the missing gating and GFXOFF were the cause"
    if busy > 20:
        return part(f"{power} W with the engine {busy} % busy (L{e.n}): something keeps it working (a queue, the faults at 0)", "which client; the fault hunt's next step")
    if clk > 500:
        return part(f"{power} W, the engine {busy} % busy at {clk} MHz (L{e.n}){display(rd, e)}: the power controller keeps the clocks up (the display's minimums, rows dal-static, dal-mode)", "the display's mode-bound SMU messages")
    if e.fields.get("dcn_cab") == "on":
        return part(f"{power} W with the engine idle at {clk} MHz and the CAB on (L{e.n}){display(rd, e)}: the memory does not rest though the picture comes from the MALL", "the memory's p-state and self-refresh (rows idle-pstate, dal-self-refresh)")
    return part(f"{power} W with the engine idle at {clk} MHz (L{e.n}){display(rd, e)}: neither load nor clocks", "the board's other consumers (memory, the display's link)")


def display(rd, e):
    """The display's part as the idle event names it: the CAB and the memory's p-state as the step dal told it."""
    if "dcn_cab" not in e.fields and "dal_pstate" not in e.fields:
        return ""
    return f", display: CAB {e.fields.get('dcn_cab', '?')}, memclk {e.fields.get('memclk', '?')} MHz, p-state {quoted(rd, e, 'dal_pstate') if 'dal_pstate' in e.fields else '?'}"


def told(rd):
    e = rd.event("rdna4.dal.told")
    return e[0] if e else None


def dal_stop(rd):
    s = rd.event("rdna4.dal.stopped") or rd.event("rdna4.dal.not_run")
    return (s[0], quoted(rd, s[0], "why")) if s else (None, "")


def r_dal_static(rd):
    e = told(rd)
    stop, why = dal_stop(rd)
    if e is None:
        return ("refuted", f"the step dal did not run (L{stop.n}): {why[:120]}") if stop else ("not reached", "the journal has no rdna4.dal.told (the step dal did not run)")
    seq = quoted(rd, e, "seq")
    if stop:
        return "refuted", f"rdna4.dal.stopped (L{stop.n}): {why[:120]}"
    if not seq.startswith("linuxseq dal: equal"):
        return "refuted", f"rdna4.dal.told (L{e.n}): {seq[:140]}"
    what = f"rdna4.dal.told (L{e.n}): {e.fields.get('sent')} messages as the trace's, p-state {quoted(rd, e, 'pstate')}"
    i = idle(rd)
    if i is None:
        return part(what, "rdna4.pm.idle's memclk, fclk and dcfclk at idle")
    return "confirmed", f"{what}; at idle memclk {i.fields.get('memclk', '?')} MHz, fclk {i.fields.get('fclk', '?')} MHz, dcfclk {i.fields.get('dcfclk', '?')} MHz (L{i.n}; Linux idles at 456 MHz MCLK)"


def r_dal_mode(rd):
    u = rd.event("rdna4.dal.mode_unknown")
    if u:
        return "confirmed", f"rdna4.dal.mode_unknown (L{u[0].n}): {quoted(rd, u[0], 'fields')[:160]}"
    e = told(rd)
    if e is None:
        return "not reached", "the journal has no rdna4.dal.told (the step dal did not run)"
    if e.fields.get("mode_equal") == "true":
        return "refuted", f"rdna4.dal.told (L{e.n}): the firmware's mode is the trace's, the plane's commit was replayed (rows dal-replay, dal-pipe-state)"
    return "not reached", f"rdna4.dal.told (L{e.n}) without a mode comparison (the step stopped before it)"


def r_dal_wm_addr(rd):
    e = told(rd)
    stop, why = dal_stop(rd)
    if stop and "0x8 " in why:
        return "refuted", f"the PMFW did not take the watermark table (L{stop.n}): {why[:120]}"
    if e is None or not quoted(rd, e, "seq").startswith("linuxseq dal: equal"):
        return "not reached", "no rdna4.dal.told that is the trace's (the table's transfer is in it)"
    return "confirmed", f"rdna4.dal.told (L{e.n}): TransferTableDram2Smu 2 answered as the trace's, the table in VRAM"


def r_dal_on_mode(rd):
    e = told(rd)
    if e is None or e.fields.get("mode_equal") != "true":
        return "not reached", "the replay runs only on the trace's mode (row dal-mode)"
    if quoted(rd, e, "pstate") != "allowed":
        return "refuted", f"rdna4.dal.told (L{e.n}): p-state {quoted(rd, e, 'pstate')} after the replay"
    return part(f"rdna4.dal.told (L{e.n}): the replay ran, p-state allowed", "Georg's picture while the memory switches its clock")


def r_dal_fams2(rd):
    u = rd.event("rdna4.dal.mode_unknown")
    f = quoted(rd, u[0], "fields") if u else ""
    if "fams2=" in f:
        return "confirmed", f"rdna4.dal.mode_unknown (L{u[0].n}): {f[f.index('fams2='):][:120]}: Linux's commit told the DMUB FAMS2's config, so none of the mode's messages went"
    e = told(rd)
    if e is None:
        return "not reached", "the journal has no rdna4.dal.told (the step dal did not run)"
    return "not reached", f"rdna4.dal.told (L{e.n}) without fams2= in a mode_unknown line (the trace's commit told the DMUB nothing, or the step stopped before)"


def r_dal_status(rd):
    e = told(rd)
    stop, why = dal_stop(rd)
    if stop and ("no answer" in why or "hard minimum" in why):
        return "refuted", f"rdna4.dal.stopped (L{stop.n}): {why[:120]}"
    if e is None:
        return "not reached", "the journal has no rdna4.dal.told"
    return "confirmed", f"rdna4.dal.told (L{e.n}): every message answered within DC's wait"


def r_dal_self_refresh(rd):
    e = told(rd)
    if e is None:
        return "not reached", "the journal has no rdna4.dal.told (the step dal did not run)"
    sr = quoted(rd, e, "self_refresh") if "self_refresh" in e.fields else "not read"
    if sr.startswith("forced off"):
        return "confirmed", f"rdna4.dal.told (L{e.n}): the hub's self-refresh {sr}, as the VBIOS left it in the trace: the memory does not self-refresh"
    if sr.startswith("not read"):
        return "not reached", f"rdna4.dal.told (L{e.n}) without the hub's self-refresh force"
    return "refuted", f"rdna4.dal.told (L{e.n}): the hub's self-refresh {sr}, not the trace's forced off"


CHECKS = {
    "gfxoff-allow": r_gfxoff_allow,
    "gfxoff-gc-access": r_gfxoff_gc_access,
    "pm-idle-power": r_pm_idle_power,
    "pm-cause": r_pm_cause,
    "dal-static": r_dal_static,
    "dal-mode": r_dal_mode,
    "dal-wm-addr": r_dal_wm_addr,
    "dal-replay": r_dal_on_mode,
    "dal-pipe-state": r_dal_on_mode,
    "dal-fams2": r_dal_fams2,
    "dal-reg-update": r_dal_on_mode,
    "dal-status": r_dal_status,
    "dal-self-refresh": r_dal_self_refresh,
}
