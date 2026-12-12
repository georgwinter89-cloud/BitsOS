"""Wave 47 (IN): the round checks of the boot wiring's rows (BW: the start's last step, the hang's screen, what Georg
sees at boot) and of Mesa's first day on the card (MS), for gx-runde-eval.py. The start's last step is read from the
`up:` lines of gpu_round view=start (in the order cardup::run writes them) and from the journal; Mesa's from the
`run` tool's answers for eglinfo and peglgears (`=== run {"path": ...} ===`, as the round guide has the desk start
them) and from the journal. A row whose proof needs a drmtrace capture or a second boot says so: not reached."""

import re

from gx_runde_rows import at, georg, part

BOUND_MS = 30000
# Wave 50: the power management's line comes last (cardup::run: "power management runs: ..." or
# "no power management: ...").
UPS = ["the runtime stands", "the node answers on renderD", "the flip stands", "power management runs", "no power management"]


def ups(rd):
    v = rd.view("start")
    return [] if v is None else [(n, t[len("up: "):]) for n, t in v.tagged("answer") if t.startswith("up: ")]


def in_order(found):
    """The three steps' lines each once and in cardup::run's order, or the first that is wrong."""
    names = [next((i for i, w in enumerate(UPS) if t.startswith(w)), None) for _, t in found]
    if names[:3] != [0, 1, 2] or len(names) != 4 or names[3] not in (3, 4):
        return f"the last step's lines are not runtime, node, flip, power management once each: {[t[:40] for _, t in found]}"
    return None


def first(rd, name):
    e = rd.event(name)
    return e[0] if e else None


def stopped_late(rd):
    return [e for e in rd.event("rdna4.boot.failed") if e.fields.get("stage") in ("late", "node", "flip", "runtime", "watch")]


def r_boot_node_time(rd):
    up = first(rd, "rdna4.boot.up")
    late = stopped_late(rd)
    if late:
        e = late[0]
        return "refuted", f"rdna4.boot.failed stage={e.fields.get('stage')} (L{e.n}): {e.fields.get('why', e.message)[:120]}"
    if up is None:
        return "not reached", "the journal has no rdna4.boot.up: the start did not come up"
    ms = int(up.fields.get("after_ms", "0"))
    if ms > BOUND_MS:
        return "refuted", f"rdna4.boot.up after_ms={ms} (L{up.n}) past the {BOUND_MS} ms bound"
    rungs = [e for e in rd.event("rdna4.jobs_rung") if e.n < up.n]
    if not rungs:
        return part(f"up after {ms} ms of the {BOUND_MS} ms bound (L{up.n})", "the job rungs' lines in the journal, which time the last step")
    took = round((up.time - rungs[0].time) * 1000)
    return "confirmed", f"up after {ms} ms of the {BOUND_MS} ms bound (L{up.n}); from the first job rung (L{rungs[0].n}) to the node and the flip {took} ms"


def r_node_flip_order(rd):
    found = ups(rd)
    if not found:
        return "not reached", "gpu_round view=start has no up: lines (the start did not reach its last step)"
    wrong = in_order(found)
    if wrong:
        return "refuted", f"{wrong} ({at(found)})"
    ready = first(rd, "flip.card_ready")
    if ready is None:
        return "refuted", f"the start's flip line ({at(found[2:])}) without flip.card_ready in the journal"
    said = georg(rd, "node-flip-order")
    what = f"runtime, node, flip in this order ({at(found)}); flip.card_ready otg={ready.fields.get('otg')} pipes={ready.fields.get('pipes')} (L{ready.n})"
    if said:
        return "confirmed", f"{what}; Georg (L{said[0]}): {said[1][:80]}"
    return part(what, "the picture still on the monitor when the boot screen comes (Georg's eyes: '=== georg {} ===' line 'node-flip-order: ...')")


def r_boot_live_steps(rd):
    up = first(rd, "rdna4.boot.up")
    found = ups(rd)
    if up is None or not found:
        return "not reached", "the start did not come up on the card (no rdna4.boot.up, no up: lines)"
    wrong = in_order(found)
    if wrong:
        return "refuted", wrong
    minor = up.fields.get("minor")
    gpu = rd.answer("gpu")
    if gpu is None:
        return part(f"rdna4.boot.up minor={minor} (L{up.n}) and the up: lines in order ({at(found)})", "the gpu tool's answer for card0 ('boot: PASS: up on renderD...')")
    said = gpu.has(rf"boot: PASS: up on renderD{minor}\b")
    if not said:
        return "refuted", f"rdna4.boot.up minor={minor} (L{up.n}), but the gpu tool does not say 'boot: PASS: up on renderD{minor}'"
    return "confirmed", f"rdna4.boot.up minor={minor} (L{up.n}), the up: lines in order ({at(found)}), the gpu tool ({at(said)})"


# The declared rule of row late-init: BitsOS has no KFD, so the MEC pipes keep PRIV_REG_INT_ENABLE on.
MEC_EOP = re.compile(r"CP_ME1_PIPE([01])_INT_CNTL 0x[0-9a-f]+ to (0x[0-9a-f]+)")


def mec_enables(rd):
    """The rung eop-on's line in the start's protocol and what it left on ME1's two pipes, or (None, why)."""
    v = rd.view("protocol")
    line = v.has(r"rung eop-on: ") if v is not None else []
    if not line:
        return None, "the rung eop-on's line (gpu_round view=protocol)"
    return line[0], dict(MEC_EOP.findall(line[0][1]))


def r_late_init(rd):
    v = rd.view("thermal")
    up = first(rd, "rdna4.boot.up")
    eop, ends = mec_enables(rd)
    if eop is not None and ends != {"0": "0x85800000", "1": "0x85800000"}:
        return "refuted", f"the rung eop-on (L{eop[0]}) leaves ME1's pipes at {ends}, the declared rule 0x85800000 (PRIV_REG_INT_ENABLE on)"
    if up is None or v is None:
        return "not reached", "needs the card up and gpu_round view=thermal on the desktop at idle"
    temps = v.has(r"temperatures? |edge \d+ C")
    mec = f"ME1's pipes at 0x85800000 (L{eop[0]})" if eop is not None else None
    missing = "the idle temperature and power against Linux's of 20.11. (the desk compares the numbers; gating stays off, so it idles hotter)"
    if mec is None:
        missing += f"; {ends}"
    return part(f"the card up (L{up.n}), the thermal view at idle ({at(temps)})" + (f", {mec}" if mec else ""), missing)


def r_reload_job_thread(rd):
    warm = [e for e in rd.event("rdna4.boot.failed") if e.fields.get("stage") == "warm"]
    if not warm:
        return "not reached", "needs a Reload after the round's desktop and the next boot's journal (a second round file)"
    return part(f"the boot after the Reload said the warm line (L{warm[0].n})", "no hang of the Reload itself (Georg's eyes and the next boot's crash page)")


def r_boot_gaming_screen(rd):
    said = georg(rd, "boot-gaming-screen")
    mode = [e for e in rd.event("desktop.mode") if e.fields.get("why") == "gaming_pc"]
    if said is None:
        return "not reached", "Georg decides; the round's photos of the boot ('=== georg {} ===' line 'boot-gaming-screen: ...')" + (f"; desktop.mode on (L{mode[0].n})" if mode else "")
    return part(f"Georg (L{said[0]}): {said[1][:80]}", "Georg's answer to the question of the row (as built: the desktop takes the screen at once)")


def r_hang_picture(rd):
    lost = first(rd, "rdna4.lost")
    if lost is None:
        return "not reached", "the card did not hang in this round (no rdna4.lost in the journal); Georg decides the row's question"
    shown = [e for e in rd.event("rdna4.hang_shown") if e.n > lost.n]
    if not shown:
        return "refuted", f"rdna4.lost (L{lost.n}) without rdna4.hang_shown: the console's line did not come"
    if "picture" in shown[0].fields:
        return "refuted", f"rdna4.hang_shown (L{shown[0].n}): the picture could not be given back: {shown[0].fields['picture'][:100]}"
    said = georg(rd, "hang-picture")
    what = f"rdna4.lost (L{lost.n}), rdna4.hang_shown with the firmware's picture back (L{shown[0].n})"
    if said:
        return part(f"{what}; Georg (L{said[0]}): {said[1][:80]}", "Georg's answer to the question of the row")
    return part(what, "the line on the monitor (Georg's eyes) and his answer to the question of the row")


# ---- Mesa on the card (MS)

def runs(rd, prog):
    return [s for s in rd.sections if s.tool == "run" and str(s.args.get("path", "")).endswith("/" + prog)]


def ended(s):
    m = [t for _, t in s.has(r"ended: (exit|signal) \d+")]
    return re.search(r"ended: ((?:exit|signal) \d+)", m[-1]).group(1) if m else None


def events(rd, *names):
    return [e for e in rd.events if e.name in names]


def queue_stopped(rd, pat=None):
    return [e for e in rd.event("rdna4.job.queue_stopped") if pat is None or re.search(pat, e.message + " " + " ".join(e.fields.values()))]


def mesa_or(rd, prog, why):
    r = runs(rd, prog)
    if not r:
        return None, ("not reached", f"the round file has no answer of run for {prog}; {why}")
    return r[0], None


def r_ms_vram_map(rd):
    s, nr = mesa_or(rd, "eglinfo", "the guide runs eglinfo -B on the desktop")
    if nr:
        return nr
    bad = events(rd, "gem.no_mapping", "device.bad_page") + [e for e in rd.events if "SIGBUS" in e.message]
    if bad:
        return "refuted", f"{bad[0].name} (L{bad[0].n}): {bad[0].message[:100]}"
    named = s.has(r"renderer: AMD Radeon RX 9070 XT \(radeonsi, gfx1201")
    if not named:
        return "refuted", f"eglinfo -B (L{s.n}) does not name radeonsi on the RX 9070 XT"
    return "confirmed", f"eglinfo -B names radeonsi on the card ({at(named)}); no gem.no_mapping, no device.bad_page, no SIGBUS"


def r_ms_ib_gtt(rd):
    s, nr = mesa_or(rd, "peglgears", "the guide runs peglgears on the desktop")
    if nr:
        return nr
    stop = queue_stopped(rd)
    if stop:
        return "refuted", f"rdna4.job.queue_stopped (L{stop[0].n}): {stop[0].message[:100]}"
    if ended(s) != "exit 0":
        return "refuted", f"peglgears (L{s.n}) ended {ended(s)}"
    return part(f"peglgears ran its jobs to the end (L{s.n}), no queue stopped", "bitscomp's jobs over a desktop session (the jobs view after it)")


def r_pm4_client_state(rd):
    stop = queue_stopped(rd, r"Illegal (opcode|register access) in command stream")
    if stop:
        return "refuted", f"rdna4.job.queue_stopped (L{stop[0].n}): {stop[0].message[:100]}"
    s = runs(rd, "peglgears") + runs(rd, "eglinfo")
    if not s:
        return "not reached", "no Mesa program ran in this round (run eglinfo, peglgears)"
    return "confirmed", f"radeonsi's jobs ended without an illegal opcode or register access ({at([(x.n, '') for x in s])})"


def r_ms_copy_data(rd):
    stop = queue_stopped(rd)
    if stop:
        return "refuted", f"rdna4.job.queue_stopped (L{stop[0].n}): {stop[0].message[:100]}"
    if not runs(rd, "peglgears"):
        return "not reached", "no program with queries ran (bitscomp's timing, a game's; peglgears at least)"
    return part("no queue stopped while Mesa ran", "a program with queries (bitscomp's timing, a game's); peglgears sends no COPY_DATA")


def r_ms_no_shader(rd):
    s, nr = mesa_or(rd, "peglgears", "the guide runs peglgears on the desktop")
    if nr:
        return nr
    frames = s.has(r"\d+ frames in [\d.]+ seconds")
    if not frames:
        return "refuted", f"peglgears (L{s.n}) reports no frames"
    said = georg(rd, "ms-no-shader")
    if said:
        return "confirmed", f"peglgears' frames ({at(frames)}); Georg (L{said[0]}): {said[1][:80]}"
    return part(f"peglgears' frames on the card ({at(frames)})", "bitscomp's picture on the card's screen (Georg's eyes: '=== georg {} ===' line 'ms-no-shader: ...')")


def r_ms_ioctl_73(rd):
    bad = events(rd, "ioctl.unsupported", "ioctl.invalid")
    if bad:
        return "refuted", f"drm {bad[0].name} (L{bad[0].n}): {bad[0].message[:100]}"
    if not (runs(rd, "eglinfo") or runs(rd, "peglgears")):
        return "not reached", "no Mesa program ran in this round"
    return part("no drm ioctl.unsupported or ioctl.invalid while Mesa ran", "the desktop's own session (bitscomp, Xwayland) in the journal")


CHECKS = {
    "boot-node-time": r_boot_node_time,
    "node-flip-order": r_node_flip_order,
    "boot-live-steps": r_boot_live_steps,
    "late-init": r_late_init,
    "reload-job-thread": r_reload_job_thread,
    "boot-gaming-screen": r_boot_gaming_screen,
    "hang-picture": r_hang_picture,
    "ms-vram-map": r_ms_vram_map,
    "ms-ib-gtt": r_ms_ib_gtt,
    "pm4-client-state": r_pm4_client_state,
    "ms-copy-data": r_ms_copy_data,
    "ms-no-shader": r_ms_no_shader,
    "ms-ioctl-73": r_ms_ioctl_73,
    "ip-count": lambda rd: ("not reached", "needs eglinfo under drmtrace on the card, decoded with gx-trace-drm.py (HW_IP_COUNT's answers and no CS with IP 2)"),
    "ms-gem-va-73": lambda rd: ("not reached", "needs a drmtrace of the desktop's programs (GEM_VA's fields after the first 40 bytes all zero)"),
    "ms-cs-shape": lambda rd: ("not reached", "needs the jobs view after a desktop session with compute jobs (kwin's shape); the round's programs send gfx jobs"),
}
