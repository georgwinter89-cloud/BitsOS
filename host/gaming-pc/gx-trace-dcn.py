#!/usr/bin/env python3
"""Wave 45 (DR): two display fixtures of rdna4::linuxseq, cut from the whole register trace of Linux's start on the
RX 9070 XT (plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst, decoded by gx-trace-decode.py in both modes).

  gx-trace-dcn.py <trace-load.txt[.zst]> <dir>     writes <dir>/dcn/lit.txt, <dir>/dcn/flip.txt and <dir>/dcn/idle.txt

(a folder of their own: they are no sections of gx-trace-seq.py's cut, and its freshness test reads <dir>'s files only)

lit.txt: what the firmware lit, as the trace shows it. One line per register of LIT, the register's FIRST access
in the whole trace (every task), which must be a read:
  <where> R NAME 0xdword 0xvalue <rule> t=<seconds>
  where: init:<line of the init decode> for Linux's binding task, load:<line of the `all` decode> for any other
  rule before: no write to the register's block (its instance, OTG0, HUBP2, ...; or its first name part) came earlier
  rule kept:   the register itself was never written before, its block was (the reason is the row of KEPT that
               names it, printed in the header); a read of a power-gated block after its gate is never kept
A register of LIT whose first access is a write, or a read that fits neither rule, stops the run.

flip.txt: one steady-state flip of kwin's, the first flip commit at or after FLIP_AT seconds (kwin's desktop is
up by then): from the DMUB lock bracket's first write before the OTG lock to the last read of the surface's
in-use address after the manual trigger, the commit-tail worker's lines only:
  <where> W|R NAME 0xdword 0xvalue
  # dmub <where> W|R NAME 0xdword 0xvalue     (the DMUB's hardware lock, which BitsOS does not run: comment lines)
idle.txt (wave 58): DC's idle optimisation on kwin's desktop as the registers show it, by time:
  # mall ...   the first commit that puts a lit HUBP's MALL to static screen (USE_MALL_SEL 2), every HUBP's two
               read-modify-writes of DCHUBP_MALL_CONFIG in it (dcn32_update_mall_sel, hubp401_update_mall_sel)
  # mask ...   each stream mask word (GPINT IDLE_OPT_NOTIFY_STREAM_MASK, status 1) and its reads until it is taken
  # cab <ism>  each ISM transition into OPTIMIZED_IDLE or out of it to FULL_POWER_RUNNING, and the same task's next
               inbox1 command: its write pointer and the read pointer's reads until it reaches it
  <where> W|R NAME 0xdword 0xvalue [xN]      (xN: the same read N times in a row, the decoder's folded polls)
The commands' bytes are in memory, which the trace does not hold (CAB_FOR_SS from dcn401_hwseq.c:1260-1334).
Anything that does not fit stops the run with one plain line and writes nothing."""
import hashlib, importlib.util, os, re, sys, tempfile

V2 = os.path.realpath(os.path.join(os.path.dirname(os.path.realpath(__file__)), "..", ".."))
ME = "host/gaming-pc/gx-trace-dcn.py"
OUT_DIR = "crates/drivers/amdgpu/src/rdna4/linuxseq"
FLIP_AT = 100.0


def stop(why):
    raise SystemExit("gx-trace-dcn: " + why)


def four(fmt):
    return [fmt % k for k in range(4)]


# The registers the take-over (rdna4::dcntake) reads and the trace answers, in the decoder's order of pieces.
LIT = (["CC_DC_PIPE_DIS", "DC_PINSTRAPS"] + four("DSC_TOP%d_DSC_TOP_CONTROL")
       + four("DIG%d_DIG_BE_CLK_CNTL") + four("DIG%d_DIG_BE_EN_CNTL") + ["DIG0_DIG_BE_CNTL", "DIG0_DIG_FE_CNTL"]
       + ["DOMAIN%d_PG_STATUS" % d for d in (0, 1, 2, 3, 16, 17, 18, 19)]
       + ["OTG0_OTG_CONTROL", "OTG0_OTG_V_BLANK_START_END", "OTG0_OTG_H_BLANK_START_END", "OTG0_OTG_GLOBAL_CONTROL2",
          "OTG0_OTG_H_TIMING_CNTL", "OTG0_OTG_H_SYNC_A", "OTG0_OTG_H_SYNC_A_CNTL", "OTG0_OTG_V_SYNC_A",
          "OTG0_OTG_V_SYNC_A_CNTL", "OTG0_OTG_CLOCK_CONTROL", "OTG0_OTG_DOUBLE_BUFFER_CONTROL", "OTG0_PIXEL_RATE_CNTL"]
       + ["OTG%d_OTG_CONTROL" % k for k in (1, 2, 3)] + ["OTG%d_OTG_DOUBLE_BUFFER_CONTROL" % k for k in (1, 2, 3)]
       + four("ODM%d_OPTC_DATA_SOURCE_SELECT") + four("ODM%d_OPTC_INPUT_GLOBAL_CONTROL")
       + ["ODM0_OPTC_WIDTH_CONTROL", "ODM0_OPTC_INPUT_CLOCK_CONTROL", "ODM0_OPTC_MEMORY_CONFIG"] + four("VTG%d_CONTROL")
       + four("MPCC%d_MPCC_OPP_ID") + four("MPC_OUT%d_MUX")
       + four("HUBP%d_DCHUBP_CNTL") + four("HUBP%d_HUBP_CLK_CNTL") + four("HUBPREQ%d_DCSURF_FLIP_CONTROL2")
       + four("DPP_TOP%d_DPP_CONTROL") + four("DCHUBBUB_DET%d_CTRL")
       + four("DSCC%d_DSCC_CONFIG1") + four("DSCRM%d_DSCRM_DSC_FORWARD_CONFIG")
       + ["DP0_DP_VID_STREAM_CNTL", "HPO_TOP_HW_CONTROL", "OTG_PIXEL_RATE_DIV", "DENTIST_DISPCLK_CNTL", "DPPCLK_CTRL"])

# The registers whose first read came after a write to their block: (pattern, why it still is the firmware's value).
KEPT = [
    (r"OTG0_OTG_(H_TIMING_CNTL|H_SYNC_A|H_SYNC_A_CNTL|V_SYNC_A|V_SYNC_A_CNTL|CLOCK_CONTROL|DOUBLE_BUFFER_CONTROL)|OTG0_PIXEL_RATE_CNTL"
     r"|ODM0_OPTC_(WIDTH_CONTROL|INPUT_CLOCK_CONTROL|MEMORY_CONFIG)|ODM[123]_OPTC_DATA_SOURCE_SELECT",
     "timing, clock and ODM registers nobody wrote before: Linux's init writes this OTG's GLOBAL_CONTROL2, "
     "MASTER_UPDATE_LOCK and CONTROL (dcn10_init_pipes, dcn10_hwseq.c:1616) and the ODM's input control, which leave them; "
     "kwin's first modeset reads them before it writes them"),
    (r"DIG[0-3]_DIG_BE_(CLK_CNTL|EN_CNTL|CNTL)|DIG0_DIG_FE_CNTL",
     "the DIG's stream registers nobody wrote before: Linux's writes to the DIG before them are TMDS_CTL_BITS "
     "(the link encoder's hw_init, dcn401_dio_link_encoder.c), which holds no stream state"),
    (r"HUBP[0-3]_HUBP_CLK_CNTL",
     "read right after Linux's blank of the same HUBP (DCHUBP_CNTL, MALL_CONFIG, FLIP_CONTROL2) and before its own "
     "write; the blank does not touch the clock (hubp401_set_blank, dcn10_init_pipes)"),
    (r"DOMAIN(0|1|2|3|16|17|18|19)_PG_STATUS",
     "read 1 us after Linux's gate request of the domain (DOMAINn_PG_CONFIG, dcn32_hubp_pg_control, "
     "dcn32_hwseq.c:167): the next read of it shows the gate (0x80000000), this one the state before"),
]
# Blocks a domain powers (dcn32_hubp_pg_control, dcn32_dsc_pg_control): a read of them after the gate is never kept.
GATED = r"(HUBP|HUBPREQ|HUBPRET|DPP_TOP|CM|DSCL|CNVC_CFG|DSC_TOP|DSCC|DSCRM)(\d)_"


def decoder():
    spec = importlib.util.spec_from_file_location("gx_trace_decode", os.path.join(V2, "host/gaming-pc/gx-trace-decode.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


MORE = re.compile(r"^      \.\.\. x(\d+) more$")
ACCESS = re.compile(r"^(\d+\.\d{6}) (\S+) ([RW]) (?:(\w+):)?([\w?]+)(?:\|\+\d+)?\(0x([0-9a-f]+)\) 0x([0-9a-f]{8})$")
EVENT = re.compile(r"^(\d+\.\d{6}) (\S+) EV (\S+) ?(.*)$")


def accesses(path):
    """(line, seconds text, task, kind, block, name, dword, value) of every access line of a decode."""
    out = []
    for no, l in enumerate(open(path), 1):
        m = ACCESS.match(l.rstrip("\n"))
        if m:
            t, task, kind, block, name, dw, val = m.groups()
            out.append((no, t, task, kind, block or "", name, int(dw, 16), int(val, 16)))
    return out


def block(name):
    m = re.match(r"([A-Z_]*?\d+)_", name)
    return m.group(1) if m else name.split("_")[0]


def lit(allacc, initacc, binder):
    by_key = {}
    for no, t, task, kind, _, name, dw, val in initacc:
        by_key.setdefault((t, kind, name, val), no)
    first, wrote = {}, {}
    for i, a in enumerate(allacc):
        no, t, task, kind, blk, name, dw, val = a
        if blk != "DCN":
            continue
        first.setdefault(name, i)
        if kind == "W":
            wrote.setdefault(block(name), i)
    lines, why_used = [], []
    for name in LIT:
        if name not in first:
            stop("%s is not in the trace" % name)
        i = first[name]
        no, t, task, kind, _, _, dw, val = allacc[i]
        if kind != "R":
            stop("%s: its first access (load line %d) is a write: no firmware value" % (name, no))
        w = wrote.get(block(name))
        if w is None or w > i:
            rule = "before"
        else:
            row = next((r for r in KEPT if re.fullmatch(r[0], name)), None)
            if row is None:
                stop("%s: read at load line %d after Linux wrote its block (load line %d) and no KEPT row names it" % (name, no, allacc[w][0]))
            g = re.match(GATED, name)
            if g:
                # HUBP n and DPP n are domain n, DSC n domain 16 + n.
                dom = int(g.group(2)) + (16 if g.group(1).startswith("DSC") else 0)
                gate = next((j for j, b in enumerate(allacc) if b[3] == "W" and b[5] == "DOMAIN%d_PG_CONFIG" % dom and b[7] & 0x100), None)
                if gate is not None and gate < i:
                    stop("%s: read at load line %d after its power domain %d was gated (load line %d)" % (name, no, dom, allacc[gate][0]))
            rule = "kept"
            if row not in why_used:
                why_used.append(row)
        init = by_key.get((t, "R", name, val)) if task == binder else None
        where = "init:%d" % init if init else "load:%d" % no
        lines.append("%s R %s 0x%x 0x%08x %s t=%s" % (where, name, dw, val, rule, t))
    return lines, why_used


def flip(allacc, events):
    lock = next((i for i, a in enumerate(allacc) if float(a[1]) >= FLIP_AT and a[3] == "W" and a[5] == "OTG0_OTG_MASTER_UPDATE_LOCK" and a[7] == 1), None)
    if lock is None:
        stop("no OTG lock at or after %.1f s" % FLIP_AT)
    task = allacc[lock][2]
    mine = [i for i in range(len(allacc)) if allacc[i][2] == task]
    k = mine.index(lock)
    start = k
    # Back over the OTG's GLOBAL_CONTROL2 and the DMUB bracket (SCRATCH17, INBOX0) right before the lock.
    while start > 0 and allacc[mine[start - 1]][5] in ("OTG0_OTG_GLOBAL_CONTROL2", "DMCUB_SCRATCH17", "DMCUB_INBOX0_WPTR"):
        start -= 1
    end = next((j for j in range(k, len(mine)) if allacc[mine[j]][5] == "HUBPREQ0_DCSURF_SURFACE_EARLIEST_INUSE_HIGH"), None)
    if end is None or not any(allacc[mine[j]][5] == "OTG0_OTG_TRIGA_MANUAL_TRIG" for j in range(k, end)):
        stop("the flip at load line %d has no manual trigger and in-use read after it" % allacc[lock][0])
    if not any(allacc[mine[j]][5].endswith("PRIMARY_SURFACE_ADDRESS_HIGH") for j in range(k, end)):
        stop("the lock at load line %d is no flip (no surface address)" % allacc[lock][0])
    body = []
    for j in range(start, end + 1):
        no, t, _, kind, _, name, dw, val = allacc[mine[j]]
        line = "load:%d %s %s 0x%x 0x%08x" % (no, kind, name, dw, val)
        body.append("# dmub " + line if name.startswith("DMCUB_") else line)
    first, last = allacc[mine[start]], allacc[mine[end]]
    fb = next((e for e in reversed(events) if e[0] < first[0] and e[2] == "amdgpu_dm_plane_atomic_check" and "fb(id=" in e[3] and "fmt=NONE" not in e[3]), None)
    return body, first, last, task, fb


def folded(path):
    """(line, task, kind, name, dword, value, times) of every access line, each with the decoder's folded repeats."""
    out = []
    for no, l in enumerate(open(path), 1):
        l = l.rstrip("\n")
        m = MORE.match(l)
        if m and out and out[-1][0] == no - 1:
            out[-1][6] += int(m.group(1))
            continue
        m = ACCESS.match(l)
        if m:
            t, task, kind, block, name, dw, val = m.groups()
            out.append([no, task, kind, name, int(dw, 16), int(val, 16), 1])
    return out


def line(a, times=None):
    no, _, kind, name, dw, val, n = a
    n = n if times is None else times
    return "load:%d %s %s 0x%x 0x%08x%s" % (no, kind, name, dw, val, " x%d" % n if n > 1 else "")


def reads_until(acc, k, task, name, done):
    """The reads of `name` by `task` after acc[k] up to the first that `done` says ends it, same values merged."""
    out = []
    for a in acc[k + 1:]:
        if a[1] != task or a[3] != name:
            continue
        if a[2] != "R":
            stop("load line %d: %s written before the wait at load line %d ended" % (a[0], name, acc[k][0]))
        if out and out[-1][5] == a[5]:
            out[-1] = out[-1][:6] + [out[-1][6] + a[6]]
        else:
            out.append(list(a))
        if done(a[5]):
            return out
    stop("the wait after load line %d never ends" % acc[k][0])


def idle(acc, events):
    body = []
    first = next((i for i, a in enumerate(acc) if a[2] == "W" and re.fullmatch(r"HUBP\d_DCHUBP_MALL_CONFIG", a[3]) and a[5] & 3 == 2), None)
    if first is None:
        stop("no DCHUBP_MALL_CONFIG with USE_MALL_SEL 2 in the trace")
    task = acc[first][1]
    i = first
    while i > 0 and acc[i - 1][1] == task and acc[i - 1][3].endswith("_DCHUBP_MALL_CONFIG"):
        i -= 1
    body.append("# mall: the first commit with a plane in the MALL, task %s (dcn32_update_mall_sel, dcn32_hwseq.c:675)" % task)
    while i < len(acc) and acc[i][1] == task and acc[i][3].endswith("_DCHUBP_MALL_CONFIG"):
        body.append(line(acc[i]))
        i += 1
    masks = [k for k, a in enumerate(acc) if a[2] == "W" and a[3] == "DMCUB_GPINT_DATAIN1" and a[5] >> 16 == 0x1008]
    for k in masks:
        w = acc[k][5]
        body.append("# mask: the stream mask %#x (dc_dmub_srv_notify_stream_mask, dc_dmub_srv.c:342), task %s" % (w & 0xffff, acc[k][1]))
        body.append(line(acc[k]))
        body += [line(a) for a in reads_until(acc, k, acc[k][1], "DMCUB_GPINT_DATAIN1", lambda v: v == w & 0x0fffffff)]
    cabs = 0
    by_line = {a[0]: k for k, a in enumerate(acc)}
    for no, t, ev, rest in events:
        if ev != "amdgpu_dm_ism_event" or not re.search(r"-> OPTIMIZED_IDLE |OPTIMIZED_IDLE(_SSO)? -> FULL_POWER_RUNNING ", rest):
            continue
        task = next((a[1] for a in acc if a[0] > no), None)
        k = next((by_line[n] for n in sorted(by_line) if n > no and acc[by_line[n]][3] == "DMCUB_INBOX1_WPTR" and acc[by_line[n]][2] == "W"), None)
        if k is None:
            stop("the ISM transition at load line %d sends no inbox command" % no)
        task = acc[k][1]
        w = acc[k][5]
        body.append("# cab load:%d %s: %s" % (no, t, rest))
        body.append(line(acc[k]))
        body += [line(a) for a in reads_until(acc, k, task, "DMCUB_INBOX1_RPTR", lambda v: v == w)]
        cabs += 1
    return body, len(masks), cabs


def main(src, dst):
    dec = decoder()
    with tempfile.TemporaryDirectory() as tmp:
        allp, initp = os.path.join(tmp, "all.txt"), os.path.join(tmp, "init.txt")
        dec.decode(src, allp, False)
        dec.decode(src, initp, True)
        allacc, initacc = accesses(allp), accesses(initp)
        foldacc = folded(allp)
        events = []
        for no, l in enumerate(open(allp), 1):
            m = EVENT.match(l.rstrip("\n"))
            if m:
                events.append((no, m.group(1), m.group(3), m.group(4)))
    if not initacc:
        stop(src + ": the init decode holds no access")
    binder = initacc[0][2]
    full = os.path.realpath(src)
    label = os.path.relpath(full, V2) if full.startswith(V2 + os.sep) else os.path.basename(src)
    sha = hashlib.sha256(open(src, "rb").read()).hexdigest()
    regen = "regenerate: python3 %s %s %s" % (ME, label, OUT_DIR)
    lines, why = lit(allacc, initacc, binder)
    head = ["# linuxseq dcn-lit: %s sha256 %s, by %s; %s" % (label, sha, ME, regen),
            "# the firmware's display state: each register's first access in the whole trace, a read (init: Linux's binding task's line, load: the all decode's line)",
            "# before: no write to its block came earlier; kept: the register itself was never written before, for the reason below"]
    head += ["# kept %s: %s" % (rx, w) for rx, w in why]
    body, first, last, task, fb = flip(allacc, events)
    fhead = ["# linuxseq flip: %s sha256 %s, by %s; %s" % (label, sha, ME, regen),
             "# kwin's steady-state flip: the first OTG lock at or after %.1f s, task %s, %s s to %s s (load lines %d-%d)" % (FLIP_AT, task, first[1], last[1], first[0], last[0]),
             "# plane: %s" % (fb[3][:200] if fb else "no plane check event before it"),
             "# order: OTG lock (dcn20_pipe_control_lock, dcn20_hwseq.c:1392), per HUBP the flip registers and the address high before low (hubp401_program_surface_flip_and_addr, dcn401_hubp.c:482), unlock, manual trigger",
             "# dmub lines: the DMUB's hardware lock around it (dcn401_dmub_hw_control_lock, dcn401_hwseq.c:1575); the DMUB does not run in BitsOS"]
    ibody, masks, cabs = idle(foldacc, events)
    ihead = ["# linuxseq dcn-idle: %s sha256 %s, by %s; %s" % (label, sha, ME, regen),
             "# DC's idle optimisation on kwin's desktop: the MALL configuration, the stream masks, and the inbox1 command of each ISM transition into or out of OPTIMIZED_IDLE (amdgpu_dm_ism.c)",
             "# the commands' bytes are in memory: CAB_FOR_SS FIT_IN_CAB to allow, NO_IDLE_OPTIMIZATION to leave (dcn401_apply_idle_power_optimizations, dcn401_hwseq.c:1260); xN: the same read N times in a row"]
    print("dcn-lit: %d registers (%d before, %d kept); flip: %d lines from load line %d" % (
        len(lines), sum(" before " in l for l in lines), sum(" kept " in l for l in lines), len(body), first[0]))
    print("dcn-idle: %d lines, %d stream masks, %d cab commands" % (len(ibody), masks, cabs))
    out = os.path.join(dst, "dcn")
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "lit.txt"), "w") as f:
        f.write("\n".join(head + lines) + "\n")
    with open(os.path.join(out, "flip.txt"), "w") as f:
        f.write("\n".join(fhead + body) + "\n")
    with open(os.path.join(out, "idle.txt"), "w") as f:
        f.write("\n".join(ihead + ibody) + "\n")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    main(sys.argv[1], sys.argv[2])
