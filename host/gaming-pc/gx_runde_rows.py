"""The section-7 rows the first desktop round settles from its own answers (gx-runde-eval.py): the start at boot, the
display's looks between the stages, the flip and the test picture, the copy-engine check, the node and the job half.
Each check says confirmed, confirmed in part (with the part not reached), refuted, or not reached (and what to run
to reach it); a row without a check here is judged by the measurement's own check on the start's protocol."""

import re

from gx_messung_rows import CHECKS as MESSUNG

STAGES = 23
BOUND_MS = 30000


def at(found):
    return ", ".join(f"L{n}" for n, _ in found[:6]) or "-"


def part(measured, missing):
    return "in part", f"{measured}; not reached in this round: {missing}"


def nr(why):
    return lambda rd: ("not reached", why)


def start_line(rd):
    v = rd.view("start")
    if v is None:
        return None, None
    m = [(n, t) for n, t in v.tagged("start") if re.match(r"(up(?: on renderD\d+)?|stopped at \S+), \d+ stages asked", t)]
    return v, (m[0] if m else None)


def r_boot_time(rd):
    v, s = start_line(rd)
    if s is None:
        return "not reached", "no answer of gpu_round view=start"
    ms = int(re.search(r", (\d+) ms of the", s[1]).group(1))
    late = [e for e in rd.event("rdna4.boot.failed") if e.fields.get("stage") == "late"]
    if late or ms > BOUND_MS:
        return "refuted", f"{s[1][:120]} (L{s[0]}); the bound ran out"
    up = rd.event("rdna4.boot.up")
    if not s[1].startswith("up"):
        return "not reached", f"the start stopped before its end: {s[1][:120]} (L{s[0]})"
    return "confirmed", f"{ms} ms of the {BOUND_MS} ms bound (L{s[0]}{', journal ' + at([(e.n, 0) for e in up]) if up else ''})"


def r_boot_stop(rd):
    v, s = start_line(rd)
    if s is None:
        return "not reached", "no answer of gpu_round view=start"
    if s[1].startswith("up"):
        return "not reached", f"the start did not stop (L{s[0]}); the row is asked only of a start that stops"
    kept = v.has(r"answer: boot: nothing more was written; the card stays as the last stage that passed left it")
    if not kept:
        return "refuted", f"{s[1][:100]} (L{s[0]}) without the line that nothing more was written"
    return part(f"{s[1][:100]}; nothing more was written ({at(kept)})", "the gx_bringup looks state and alive and the thermal look afterwards, and the next Reload's hooks")


def r_boot_hang(rd):
    lost = rd.event("rdna4.lost")
    if not lost:
        return "not reached", "the card did not hang in this round (no rdna4.lost in the journal)"
    v = rd.view("thermal")
    after = [x for x in rd.sections if x.n > lost[0].n and x.tool == "gpu_round"]
    line = [x for x in after if x.has(r"the card hung after its start: the picture is gone")]
    if not after:
        return part(f"rdna4.lost (L{lost[0].n}): {lost[0].message[:100]}", "an answer of gpu_round after the hang (the restart line, the thermal look still answering)")
    if not line:
        return "refuted", f"rdna4.lost (L{lost[0].n}), but no answer after it says the PC needs a restart"
    return part(f"rdna4.lost (L{lost[0].n}) and the restart line ({at(line[0].has('the card hung after its start'))})", "the picture gone (Georg's eyes)" + ("" if v else "; the thermal look after the hang"))


def r_boot_sdmatest(rd):
    v, s = start_line(rd)
    if s is None:
        return "not reached", "no answer of gpu_round view=start"
    passed = v.has(r"^answer: [a-z]+: PASS, equal to Linux")
    names = [t.split(":")[1].strip() for _, t in passed]
    if len(passed) == STAGES and names[-3:] == ["sdmatest", "ringtest", "late"]:
        return "confirmed", f"all {STAGES} stages PASS, equal to Linux, sdmatest, ringtest and late last ({at(passed[-3:])})"
    return "refuted", f"{len(passed)} of {STAGES} stages passed: {s[1][:100]} (L{s[0]})"


def r_boot_warm(rd):
    v, _ = start_line(rd)
    if v is None:
        return "not reached", "no answer of gpu_round view=start"
    cold = v.has(r"answer: preflight cold: ok C2PMSG_81 0x00000000")
    warm = v.has(r"C2PMSG_81 is 0x|the card comes up again only after a full power-off")
    if warm:
        return "refuted", f"the start found a warm card after Georg's full power-off ({at(warm)}): {warm[0][1][:120]}"
    if not cold:
        return "not reached", "the start's preflight did not come to the cold check"
    return part(f"C2PMSG_81 read 0 after the full power-off ({at(cold)})", "a boot after a Reload of the started card (it must say the plain line and write nothing)")


# The stages after which the start looks at the display (bootrec::BETWEEN): the states Linux's trace reads it in.
BETWEEN = ["pmfw", "dmub"]


def looks(rd):
    """{when: [(line, text)]}: the display view's blocks."""
    v = rd.view("display")
    out = {}
    if v is None:
        return None
    for n, t in v.lines:
        m = re.match(r"^look (before|after(?: \S+)?|now): (.*)$", t)
        if m:
            out.setdefault(m.group(1), []).append((n, m.group(2)))
    return out


OTG_ON = r"^crtc0 \(OTG0\): \d+x\d+ of "
DIG_ON = r"^encoder0 \(DIG0\) .* back end on"


def lit(block):
    return any(re.search(OTG_ON, t) for _, t in block) and any(re.search(DIG_ON, t) for _, t in block)


def r_between(rd):
    lk = looks(rd)
    if lk is None:
        return "not reached", "no answer of gpu_round view=display"
    have = [b for b in BETWEEN if f"after {b}" in lk]
    if have != BETWEEN:
        _, s = start_line(rd)
        return "not reached", f"looks after {', '.join(have) or 'none'} of {', '.join(BETWEEN)} (the start {s[1][:60] if s else 'gave no answer'})"
    failed = [e for e in rd.event("rdna4.boot.failed")]
    if failed:
        return "refuted", f"the looks after {', '.join(BETWEEN)} are there, but the start failed: {failed[0].fields.get('stage')} (L{failed[0].n})"
    return "confirmed", f"the looks after {', '.join(BETWEEN)} read ({at([lk['after ' + b][0] for b in BETWEEN])})"


def r_survives(rd):
    lk = looks(rd)
    if lk is None:
        return "not reached", "no answer of gpu_round view=display"
    whens = [f"after {b}" for b in BETWEEN] + ["after"]
    got = [w for w in whens if w in lk]
    if not got:
        return "not reached", "no look after a stage (the start stopped before pmfw)"
    dark = [w for w in got if not lit(lk[w])]
    if dark:
        return "refuted", f"OTG0 or DIG0 not on {', '.join(dark)} ({at(lk[dark[0]])})"
    if got != whens:
        return part(f"OTG0 and DIG0 on {', '.join(got)}", f"the looks {', '.join(w for w in whens if w not in got)}")
    return "confirmed", f"OTG0 on and DIG0's back end on after {', '.join(BETWEEN)} and the chain's end ({at([lk[w][0] for w in whens])})"


def dmub_state(block):
    d = [(n, t) for n, t in block if t.startswith("dmub: DMCUB_CNTL")]
    if not d:
        return None, None
    return d[0], ("running" if "running" in d[0][1] and "not running" not in d[0][1] else "held" if "held" in d[0][1] else "other")


def r_display_dmub(rd):
    lk = looks(rd)
    if lk is None:
        return "not reached", "no answer of gpu_round view=display"
    # Held from the secure processor's load (fw) until the stage dmub starts it: the look after pmfw sees that.
    said = {w: dmub_state(lk[w]) for w in ("before", "after pmfw", "after") if w in lk}
    if len(said) < 3 or any(s[0] is None for s in said.values()):
        return "not reached", f"dmub lines in the looks {', '.join(w for w, s in said.items() if s[0]) or 'none'} of before, after pmfw, after"
    want = {"before": "running", "after pmfw": "held", "after": "running"}
    bad = [w for w in want if said[w][1] != want[w]]
    ev = at([said[w][0] for w in want])
    if bad:
        return "refuted", f"the DMUB {', '.join(f'{w}: {said[w][1]}' for w in bad)} where the row expects {', '.join(want[w] for w in bad)} ({ev})"
    return "confirmed", f"running before, held after pmfw, running after the chain ({ev})"


def r_dmub_picture(rd):
    lk = looks(rd)
    if lk is None or "after dmub" not in lk or "after" not in lk:
        return "not reached", "no look after dmub and after the chain's end"
    dark = [w for w in ("after dmub", "after") if not lit(lk[w])]
    if dark:
        return "refuted", f"OTG0 or DIG0 not on {', '.join(dark)} ({at(lk[dark[0]])})"
    return "confirmed", f"OTG0 and DIG0 on after the DMUB's start and after the chain ({at([lk['after dmub'][0], lk['after'][0]])})"


def before(rd):
    lk = looks(rd)
    return None if lk is None else lk.get("before")


def first(block, pat):
    return [(n, t) for n, t in block if re.search(pat, t)][:1]


def r_display_evidence(rd):
    b = before(rd)
    if b is None:
        return "not reached", "no look before the first stage (gpu_round view=display)"
    ready = first(b, r"^display take-over: ready, ")
    ones = first(b, r" 0 of the reads answered all ones$")
    if not ready or not ones:
        return "refuted", f"the take-over before the first stage: {b[0][1][:120]} (L{b[0][0]})"
    return part(f"the take-over ready, no read all ones ({at(ready + ones)})", "each of lit.txt's 62 values one by one (the look's lines carry the decoded fields, not every raw read)")


def r_display_surface(rd):
    b = before(rd)
    if b is None:
        return "not reached", "no look before the first stage (gpu_round view=display)"
    mem = first(b, r"^memory: VRAM \d+ MiB at MC (0x[0-9a-f]+), the firmware's picture at VRAM offset (0x[0-9a-f]+)")
    plane = first(b, r"^plane0 \(HUBP0\): on crtc0: not blank, (\d+x\d+) at 0x0+, pitch (\d+) pixels, ARGB8888, tiling SW_MODE 0, surface at GPU (0x[0-9a-f]+), held: nothing")
    if not mem or not plane:
        return "refuted", f"no plain plane0 on crtc0 or no memory line before the first stage ({at(first(b, '^plane0') + first(b, '^memory:'))})"
    m = re.search(r"at MC (0x[0-9a-f]+), the firmware's picture at VRAM offset (0x[0-9a-f]+)", mem[0][1])
    want = int(m.group(1), 16) + int(m.group(2), 16)
    got = int(re.search(r"surface at GPU (0x[0-9a-f]+)", plane[0][1]).group(1), 16)
    if got != want:
        return "refuted", f"plane0 scans {got:#x}, the GOP's picture lies at {want:#x} ({at(plane + mem)})"
    return "confirmed", f"plane0 scans the GOP's picture at {got:#x}, linear ARGB8888, nothing held ({at(plane + mem)})"


def r_display_rate(rd):
    lk = looks(rd)
    if lk is None or "before" not in lk:
        return "not reached", "no look before the first stage (gpu_round view=display)"
    rows = [(w, first(lk[w], r"^crtc0 \(OTG0\): ")) for w in ("before", "after") if w in lk]
    rows = [(w, x[0]) for w, x in rows if x]
    if not rows:
        return "refuted", "no crtc0 line in the looks"
    said = [re.search(r"of (\d+x\d+),.*pixel clock (\d+) Hz, ([\d.]+) Hz$", t) for _, (_, t) in rows]
    if any(x is None for x in said):
        return "refuted", f"crtc0's totals or pixel clock did not read ({at([r for _, r in rows])})"
    vals = {(x.group(1), x.group(2), x.group(3)) for x in said}
    if len(vals) != 1:
        return "refuted", f"crtc0's timing changed between the looks: {sorted(vals)} ({at([r for _, r in rows])})"
    tot, clk, hz = vals.pop()
    word = "confirmed" if (tot, clk) == ("2720x1481", "241500000") else "refuted"
    return word, f"totals {tot}, pixel clock {clk} Hz, {hz} Hz before and after the chain ({at([r for _, r in rows])}); the fake assumes 2720x1481 at 241500000 Hz"


def r_display_path(rd):
    b = before(rd)
    if b is None:
        return "not reached", "no look before the first stage (gpu_round view=display)"
    need = [r"^encoder0 \(DIG0\) DP SST from crtc0, back end on; connector0 DP link trained true, stream true$", r"^encoder[123] \(DIG[123]\): off$", r"^dsc: DSC0 off, DSC1 off, DSC2 off, DSC3 off$", r"^hpo: HPO_TOP_HW_CONTROL 0x00000000 ", r"output DIO,"]
    miss = [p for p in need if not first(b, p)]
    if miss:
        return "refuted", f"the path before the first stage is not the assumed one: no line /{miss[0][:60]}/ (look before, L{b[0][0]})"
    return "confirmed", f"DIG0 DP SST from OTG0 over DIO, link trained, DSC off, HPO not used ({at(first(b, '^encoder0') + first(b, '^dsc:'))})"


def r_display_reads(rd):
    lk = looks(rd)
    if lk is None:
        return "not reached", "no answer of gpu_round view=display"
    blocks = [w for w in ["before"] + [f"after {x}" for x in BETWEEN] + ["after"] if w in lk]
    bad = [w for w in blocks if not first(lk[w], r" 0 of the reads answered all ones$")]
    if bad:
        return "refuted", f"a read answered all ones in the look {bad[0]} ({at(first(lk[bad[0]], 'answered all ones'))})"
    if len(blocks) < len(BETWEEN) + 2:
        return part(f"no read answered all ones in the looks {', '.join(blocks)}", "the looks the start did not reach")
    return "confirmed", f"every look returned, no read answered all ones, before, after {', '.join(BETWEEN)} and after the chain ({at([lk[w][0] for w in blocks])})"


def georg(rd, key):
    return rd.georg.get(key)


def r_picture(rd):
    lk = looks(rd)
    said = georg(rd, "picture")
    if lk is None:
        return "not reached", "no answer of gpu_round view=display"
    if said:
        word = "confirmed" if re.match(r"(?i)(ja|yes|bild blieb|stays)", said[1]) else "refuted"
        return word, f"Georg (L{said[0]}): {said[1][:100]}"
    survives = r_survives(rd)
    return part(f"the registers: {survives[0]} ({survives[1][:80]})", "the screen during fw and fwrest (Georg's eyes: '=== georg {} ===' line 'picture: ...')")


def picture_answer(rd):
    return rd.answer("gpu_picture")


def r_round_picture(rd):
    a = picture_answer(rd)
    if a is None:
        return "not reached", "no answer of gpu_picture test=show"
    row = a.has(r"^row round-picture: ")
    if not row:
        return "refuted", f"the answer (L{a.n}) has no row line: the picture did not run to its end"
    if "was shown from scanout B" not in row[0][1] or "back from A0" not in row[0][1]:
        return "refuted", f"{row[0][1][:160]} ({at(row)})"
    said = georg(rd, "round-picture")
    if said is None:
        return part(f"{row[0][1][len('row round-picture: '):110]} ({at(row)})", "what Georg saw ('=== georg {} ===' line 'round-picture: ...')")
    if re.match(r"(?i)(ja|yes)", said[1]):
        return "confirmed", f"{row[0][1][len('row round-picture: '):90]} ({at(row)}); Georg (L{said[0]}): {said[1][:80]}"
    return "refuted", f"the answer says shown, Georg (L{said[0]}): {said[1][:100]}"


def flip_lines(rd):
    v = rd.view("flip")
    return v, (v.tagged("flip") if v else [])


def r_flip_surface(rd):
    v, fl = flip_lines(rd)
    off = rd.event("flip.card_off")
    if off:
        return "refuted", f"the take-over refused the flip (L{off[0].n}): {off[0].fields.get('why', off[0].message)[:140]}"
    if v is None:
        return "not reached", "no answer of gpu_round view=flip"
    if any("does not flip" in t or t.startswith("none") for _, t in fl):
        return "refuted", f"{fl[0][1][:140]} (L{fl[0][0]})"
    a = picture_answer(rd)
    landed = a.has(r"flip to scanout B \(order \d+\) landed") if a else []
    if not landed:
        return part(f"the pair stands: {fl[0][1][:80]} ({at(fl)})", "the test picture's flip (gpu_picture test=show)")
    return "confirmed", f"the pair stands ({at(fl[:1])}) and the flip to scanout B landed ({at(landed)})"


def r_flip_lock(rd):
    a = picture_answer(rd)
    if a is None:
        return "not reached", "no answer of gpu_picture test=show"
    landed = a.has(r"flip to scanout B \(order \d+\) landed|flip back to A0 \(order \d+\) landed")
    late = a.has(r"^picture: after: shown A\d, ordered \d+, landed \d+, late [1-9]")
    if late or len(landed) < 2:
        return "refuted", f"a flip of the picture did not land or was late ({at(late or a.has('did not land|could not'))})"
    return part(f"both flips landed, none late ({at(landed)})", "the picture changing without tearing (Georg's eyes), and a pace run once the DMUB runs")


def r_flip_hdp(rd):
    a = picture_answer(rd)
    if a is None:
        return "not reached", "no answer of gpu_picture test=show"
    back = a.has(r"scanout B read back at 5 of 5 points equal to the pattern")
    if not back:
        return "refuted", f"scanout B did not read back as the pattern ({at(a.has('scanout B holds|did not read'))})"
    said = georg(rd, "round-picture")
    if said and re.match(r"(?i)(ja|yes)", said[1]):
        return "confirmed", f"the CPU's pattern read back ({at(back)}) and Georg saw it whole (L{said[0]})"
    return part(f"the CPU's pattern read back in scanout B ({at(back)})", "the screen showing it whole from the first frame (Georg's eyes)")


def vblanks(a, when):
    return [(n, int(m.group(1))) for n, t in a.lines for m in [re.match(rf"^picture: {when}: vblank: frame (\d+) polled", t)] if m]


def r_vblank(rd):
    a = picture_answer(rd)
    if a is None:
        return "not reached", "no answer of gpu_picture test=show"
    i, o = vblanks(a, "in"), vblanks(a, "after")
    if not i or not o:
        return "refuted", f"the vblank was not read during the picture (L{a.n})"
    if o[0][1] <= i[0][1]:
        return "refuted", f"the frame counter did not move: {i[0][1]} then {o[0][1]} (L{i[0][0]}, L{o[0][0]})"
    return part(f"the frame counter polled and moving: {i[0][1]} then {o[0][1]} (L{i[0][0]}, L{o[0][0]})", "a pace run's one landing a frame")


def r_flip_trigger(rd):
    a = picture_answer(rd)
    if a is None:
        return "not reached", "no answer of gpu_picture test=show"
    per = [(n, m.group(1)) for n, t in a.lines for m in [re.search(r" (\d+) ns a frame, \d+ mHz$", t)] if m and t.startswith("picture: ")]
    if len({p for _, p in per}) != 1:
        return "refuted", f"the frame period changed during the flips ({at(per)})"
    return part(f"the frame period stayed {per[0][1]} ns through both flips ({at(per)})", "the period read from the counter itself (a pace run)")


def r_scanout_b(rd):
    a = picture_answer(rd)
    if a is None:
        return "not reached", "no answer of gpu_picture test=show"
    ok = a.has(r"flip to scanout B \(order \d+\) landed") and a.has(r"read back at 5 of 5 points")
    return ("confirmed", f"the heap's scanout B shown by the flip and read back ({at(a.has('scanout B'))})") if ok else ("refuted", f"scanout B not shown or not read back (L{a.n})")


def copycheck(rd):
    a = rd.answer("gpu_copycheck")
    if a is None:
        return None, None
    r = a.has(r"^row round-copycheck: (\w+)$")
    return a, (r[0][0], r[0][1].split(": ")[1]) if r else None


def r_sdma_priv_hang(rd):
    a, o = copycheck(rd)
    if a is None:
        return "not reached", "the copy-engine check was not run (gpu_copycheck confirm=GRBM_SCRATCH_REG7, last in the round)"
    if o is None:
        return "not reached", f"the check's answer (L{a.n}) has no outcome: {a.lines[-1][1][:120] if a.lines else '-'}"
    line = a.has(r"^copycheck: \(")
    why = f"{line[0][1][11:150]} (L{line[0][0]})" if line else f"L{o[0]}"
    return {"Stopped": "confirmed", "Quiet": "refuted", "Landed": "refuted"}.get(o[1], "not reached"), why


def r_round_copycheck(rd):
    a, o = copycheck(rd)
    if a is None:
        return "not reached", "the copy-engine check was not run"
    if o is None or o[1] == "Unclear":
        return "not reached", f"the check said nothing clear (L{a.n})"
    return ("refuted" if o[1] == "Landed" else "confirmed"), f"outcome {o[1]} (L{o[0]})"


def node_or(rd, what, pat, missing):
    v = rd.view("node")
    if v is None:
        return "not reached", "no answer of gpu_round view=node"
    none = v.has(r"^node: none: ")
    if none:
        return "not reached", f"{none[0][1][12:]} (L{none[0][0]})"
    got = v.has(pat)
    if not got:
        return "refuted", f"no line /{pat}/ in the node view (L{v.n})"
    return part(f"{what}: {got[0][1][6:120]} ({at(got)})", missing)


def jobs_or(rd, missing):
    v = rd.view("jobs")
    if v is None:
        return "not reached", "no answer of gpu_round view=jobs"
    none = v.has(r"^jobs: none: ")
    if none:
        return "not reached", f"{none[0][1][12:]} (L{none[0][0]})"
    counts = v.has(r"^jobs: jobs: \d+ rounds")
    if not counts:
        return "refuted", f"the job half gave no counts (L{v.n})"
    return part(f"{counts[0][1][12:100]} ({at(counts)})", missing)


def r_state_look(key, after):
    """A measurement row that reads the look `state` after a stage: the start at boot makes no such look between
    its stages, so it is not reached unless the protocol has one."""
    def f(rd):
        p = rd.proto()
        if p is not None and p.look("state", after, "."):
            v, why = MESSUNG[key](p)
            return ("not reached" if v == "not measurable" else v), why
        return "not reached", f"the start at boot makes no look state after {after} (the measurement's look between two stages); gx_bringup's look state after the start reads what the chain left"
    return f


DESKTOP = "a desktop session with Mesa on the card (item MS's part of the round)"

CHECKS = {
    "gc-pulses": r_state_look("gc-pulses", "gcboot"),
    "cp-unhalt": r_state_look("cp-unhalt", "gccp"),
    "cp-idle": r_state_look("cp-idle", "gccp"),
    "boot-time": r_boot_time,
    "boot-stop": r_boot_stop,
    "boot-hang": r_boot_hang,
    "boot-sdmatest": r_boot_sdmatest,
    "boot-warm": r_boot_warm,
    "hook-latency": nr("the job half keeps no fence latency (jobhalf::Shared counts rounds, jobs, faults); a later wave counts it"),
    "round-between-looks": r_between,
    "display-evidence": r_display_evidence,
    "display-surface": r_display_surface,
    "display-rate": r_display_rate,
    "display-path": r_display_path,
    "display-reads": r_display_reads,
    "display-survives": r_survives,
    "display-dmub": r_display_dmub,
    "dmub-picture": r_dmub_picture,
    "picture": r_picture,
    "round-picture": r_round_picture,
    "flip-surface": r_flip_surface,
    "flip-lock": r_flip_lock,
    "flip-hdp": r_flip_hdp,
    "flip-trigger": r_flip_trigger,
    "vblank-polled": r_vblank,
    "scanout-b": r_scanout_b,
    "flip-crc": nr("no flip CRC (Georg 21.11.): the read-back of the shown address is the proof"),
    "job-sdma-priv-hang": r_sdma_priv_hang,
    "round-copycheck": r_round_copycheck,
    "info-pinned": lambda rd: node_or(rd, "the backend's memory", r"^node: memory: ", "INFO's VRAM_GTT answer to a program (" + DESKTOP + ")"),
    "fragmentation": lambda rd: node_or(rd, "the heap's numbers", r"^node: memory: ", "a desktop's allocations over time (" + DESKTOP + ")"),
    "bar0-full": lambda rd: node_or(rd, "visible VRAM", r"^node: memory: vram \d+ of \d+ used, \d+ pinned; visible \d+ of ", "a program's CPU map of VRAM (" + DESKTOP + ")"),
    "info-clocks": lambda rd: node_or(rd, "the backend", r"^node: backend: ", "DEV_INFO's clock ranges read by a program (" + DESKTOP + ")"),
    "job-ring-pick": lambda rd: jobs_or(rd, "the per-ring counts after " + DESKTOP),
    "job-timeout-rule": lambda rd: jobs_or(rd, "a job past 2 s (only the copy-engine check's outcome (b) makes one)"),
    "job-client-ib": lambda rd: jobs_or(rd, "no rdna4.job.queue_stopped through " + DESKTOP),
    "job-sdma-one": lambda rd: jobs_or(rd, "the programs' copy jobs, held until Georg answered job-sdma-priv-hang"),
}
