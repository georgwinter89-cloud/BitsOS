#!/usr/bin/env python3
"""Wave 58 (DS): the two fixtures of the display's power-controller mailbox (DC's clock manager, MP1_SMN_C2PMSG_74
message, 51 argument, 52 answer, dcn401_clk_mgr_smu_msg.c), cut from the whole register trace of Linux's start on
the RX 9070 XT (plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst, decoded by gx-trace-decode.py in `all` mode).

  gx-trace-dal.py <trace-load.txt[.zst]> <dir>     writes <dir>/dcn/dal-init.txt and <dir>/dcn/dal-mode.txt

One line per message of the mailbox, Linux's form of it (the answer register polled until it is not 0, 0 into
it, the argument, the message, the answer polled again, the argument read after an OK where the caller wants it):
  <where> M 0x<msg> 0x<argument> 0x<answer> 0x<value>|-
A hub register access:  <where> R|W NAME 0xdword 0xvalue
A register of the display's state:  <where> S NAME 0xdword 0xvalue <last read|last write>
where is load:<line of the all decode>.

dal-init.txt: DC's init, the binding task's messages: `init_clocks` (dcn401_init_clocks, dcn401_clk_mgr.c:217-313:
the versions and every clock table, from the first message to GetNumUmcChannels) and `wm_table`
(dcn401_notify_wm_ranges, :1366-1390: SetDalDramAddrHigh, Low, TransferTableDram2Smu 2). The "no display" minimums
between them (dcn401_initialize_min_clocks) are left out and named in the header.

dal-mode.txt: the plane's commit in kwin's final mode, up to and through the first SetUclkPstateAllow 1:
`state` the display registers the take-over reads, as they stood at that message (each register's last access at or
before it); `firmware` the hub registers of the burst as the firmware left them (their first access in the trace,
where it is a read); `prepare` the messages from the NumOfDisplays before it to the message before the last watermark burst
(dcn401_prepare_bandwidth); `hub` that burst of the allow's task, the hub's registers only (program_watermarks,
program_arbiter, program_compbuf_segments of dcn401_optimize_bandwidth; a register Linux read twice, as the decode's
`... x1 more` says, stands twice); `optimize` the allow and the messages of the same task after it up to the next
NumOfDisplays (update_clocks(safe_to_lower)); `dmub` the DMUB's commands from the commit's first message to the allow
(the inbox ring's write pointer: FAMS2's config, which the trace shows only by its pointers).
The state holds besides the take-over's registers the ones dml2 sets for each pipe (rdna4::dalmode::PIPE).
Anything that does not fit stops the run with one plain line and writes nothing."""
import hashlib, importlib.util, os, re, sys, tempfile

V2 = os.path.realpath(os.path.join(os.path.dirname(os.path.realpath(__file__)), "..", ".."))
ME = "host/gaming-pc/gx-trace-dal.py"
OUT_DIR = "crates/drivers/amdgpu/src/rdna4/linuxseq"
MSG, ARG, RESP = "MP1_SMN_C2PMSG_74", "MP1_SMN_C2PMSG_51", "MP1_SMN_C2PMSG_52"
# dalsmc.h (clk_mgr/dcn401): the numbers the parts are found by.
GET_SMU_VERSION, GET_NUM_UMC, ADDR_HIGH, ADDR_LOW, DRAM2SMU, NUM_DISPLAYS, PSTATE_ALLOW = 0x02, 0x1C, 0x05, 0x06, 0x08, 0x0E, 0x1A
# The display registers the take-over (rdna4::dcntake) reads, as the decoder names them.
STATE = re.compile(r"CC_DC_PIPE_DIS|DC_PINSTRAPS|OTG_PIXEL_RATE_DIV|DENTIST_DISPCLK_CNTL|DPPCLK_CTRL|HPO_TOP_HW_CONTROL"
                   r"|DMCUB_(CNTL|CNTL2|SCRATCH0)"
                   r"|OTG[0-3]_OTG_(CONTROL|H_TOTAL|V_TOTAL|H_BLANK_START_END|V_BLANK_START_END|H_SYNC_A|V_SYNC_A|H_TIMING_CNTL"
                   r"|MASTER_UPDATE_LOCK|DOUBLE_BUFFER_CONTROL)|OTG[0-3]_PIXEL_RATE_CNTL|DP_DTO[0-3]_(PHASE|MODULO)"
                   r"|ODM[0-3]_OPTC_(DATA_SOURCE_SELECT|WIDTH_CONTROL)|VTG[0-3]_CONTROL|MPCC[0-3]_MPCC_(OPP_ID|TOP_SEL)|MPC_OUT[0-3]_MUX"
                   r"|DOMAIN(0|1|2|3|16|17|18|19)_PG_STATUS|HUBP[0-3]_(DCHUBP_CNTL|HUBP_CLK_CNTL|DCSURF_SURFACE_CONFIG|DCSURF_TILING_CONFIG"
                   r"|DCSURF_PRI_VIEWPORT_DIMENSION|DCSURF_PRI_VIEWPORT_START)|DPP_TOP[0-3]_DPP_CONTROL|DCHUBBUB_DET[0-3]_CTRL"
                   r"|HUBPREQ[0-3]_(DCSURF_SURFACE_PITCH|DCSURF_PRIMARY_SURFACE_ADDRESS|DCSURF_PRIMARY_SURFACE_ADDRESS_HIGH"
                   r"|DCSURF_SURFACE_CONTROL|DCSURF_FLIP_CONTROL|DCSURF_FLIP_CONTROL2|VMID_SETTINGS_0|DCSURF_SURFACE_EARLIEST_INUSE"
                   r"|DCSURF_SURFACE_EARLIEST_INUSE_HIGH)"
                   r"|DIG[0-3]_DIG_(BE_CLK_CNTL|BE_EN_CNTL|BE_CNTL|FE_CNTL)|DP[0-3]_DP_(LINK_CNTL|VID_STREAM_CNTL)"
                   r"|DSC_TOP[0-3]_DSC_TOP_CONTROL|DSCC[0-3]_DSCC_CONFIG1|DSCRM[0-3]_DSCRM_DSC_FORWARD_CONFIG"
                   # What dml2 sets for each pipe (dalmode::PIPE, the same names).
                   r"|HUBPREQ[0-3]_(BLANK_OFFSET_[01]|DST_DIMENSIONS|DST_AFTER_SCALER|PREFETCH_SETTINGS(_C)?|VBLANK_PARAMETERS_[0-4]"
                   r"|FLIP_PARAMETERS_[0-2]|NOM_PARAMETERS_[0-7]|PER_LINE_DELIVERY(_PRE)?|REF_FREQ_TO_PIX_FREQ|DCN_TTU_QOS_WM"
                   r"|DCN_GLOBAL_TTU_CNTL|DCN_SURF[01]_TTU_CNTL[01]|DCN_CUR0_TTU_CNTL[01]|DCN_EXPANSION_MODE)"
                   r"|HUBP[0-3]_(DCHUBP_REQ_SIZE_CONFIG(_C)?|DCHUBP_MALL_CONFIG|DCHUBP_MCACHEID_CONFIG|DCSURF_VIEWPORT_MCACHE_SPLIT_COORDINATE)"
                   r"|HUBPRET[0-3]_HUBPRET_CONTROL")


def stop(why):
    raise SystemExit("gx-trace-dal: " + why)


def dcn():
    spec = importlib.util.spec_from_file_location("gx_trace_dcn", os.path.join(V2, "host/gaming-pc/gx-trace-dcn.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def messages(acc):
    """(index of the W 74 in acc, line, task, msg, arg, answer, value|None) of every message, Linux's form."""
    out, arg, i = [], None, 0
    while i < len(acc):
        no, t, task, kind, _, name, dw, val = acc[i]
        if name == ARG and kind == "W":
            arg = val
        if name == MSG and kind == "W":
            if arg is None:
                stop("the message at load line %d has no argument before it" % no)
            ans, value, j = None, None, i + 1
            while j < len(acc) and ans is None:
                if acc[j][5] == RESP and acc[j][3] == "R" and acc[j][7] != 0:
                    ans = acc[j][7]
                elif acc[j][5] in (MSG, ARG) and acc[j][3] == "W":
                    break
                j += 1
            if ans is None:
                stop("the message at load line %d has no answer in the trace" % no)
            if ans == 1 and j < len(acc) and acc[j][5] == ARG and acc[j][3] == "R":
                value = acc[j][7]
            out.append((i, no, task, val, arg, ans, value))
            arg = None
        i += 1
    return out


def mline(m):
    _, no, _, msg, arg, ans, value = m
    return "load:%d M 0x%02x 0x%08x 0x%02x %s" % (no, msg, arg, ans, "-" if value is None else "0x%08x" % value)


def init_parts(msgs, binder):
    mine = [m for m in msgs if m[2] == binder]
    if not mine or mine[0][3] != GET_SMU_VERSION:
        stop("the binding task's first message to the display's mailbox is not GetSmuVersion (dcn401_init_clocks)")
    end = next((k for k, m in enumerate(mine) if m[3] == GET_NUM_UMC), None)
    if end is None:
        stop("no GetNumUmcChannels ends dcn401_init_clocks")
    wm = next((k for k in range(end + 1, len(mine) - 2) if [m[3] for m in mine[k:k + 3]] == [ADDR_HIGH, ADDR_LOW, DRAM2SMU]), None)
    if wm is None or mine[wm + 2][4] != 2:
        stop("no SetDalDramAddrHigh, Low, TransferTableDram2Smu 2 after the clocks (dcn401_notify_wm_ranges)")
    return mine[:end + 1], mine[end + 1:wm], mine[wm:wm + 3]


def mode_parts(acc, msgs):
    allow = next((k for k, m in enumerate(msgs) if m[3] == PSTATE_ALLOW and m[4] == 1), None)
    if allow is None:
        stop("no SetUclkPstateAllow 1 in the trace")
    a = msgs[allow]
    disp = max((k for k in range(allow) if msgs[k][3] == NUM_DISPLAYS), default=None)
    if disp is None:
        stop("no NumOfDisplays before the first SetUclkPstateAllow 1")
    task = a[2]
    # The hub burst: the allow's task's DCHUBBUB accesses right before its pre-wait, back to the burst's first write.
    k = a[0] - 1
    while k >= 0 and not (acc[k][2] == task and acc[k][5] not in (MSG, ARG, RESP)):
        k -= 1
    burst = []
    while k >= 0:
        if acc[k][2] != task:
            k -= 1
            continue
        if not acc[k][5].startswith("DCHUBBUB_"):
            break
        burst.append(acc[k])
        k -= 1
    burst.reverse()
    if not burst or burst[0][5] != "DCHUBBUB_ARB_DATA_URGENCY_WATERMARK_A" or burst[0][3] != "W":
        stop("the burst before the allow at load line %d does not begin with DCHUBBUB_ARB_DATA_URGENCY_WATERMARK_A" % a[1])
    if any(m[1] > burst[0][0] and m[1] < a[1] for m in msgs):
        stop("a message lies between the last watermark burst and the allow at load line %d" % a[1])
    prepare = msgs[disp:allow]
    nxt = next((j for j in range(allow + 1, len(msgs)) if msgs[j][3] == NUM_DISPLAYS), len(msgs))
    optimize = [m for m in msgs[allow:nxt] if m[2] == task]
    state, last = {}, {}
    for idx in range(a[0] + 1):
        no, t, _, kind, blk, name, dw, val = acc[idx]
        if blk == "DCN" and STATE.fullmatch(name):
            last[name] = (no, kind, dw, val)
    for name in sorted(last, key=lambda n: last[n][2]):
        no, kind, dw, val = last[name]
        state[name] = "load:%d S %s 0x%x 0x%08x %s" % (no, name, dw, val, "last write" if kind == "W" else "last read")
    # The hub's firmware state: each burst register's first access in the whole trace, where that is a read.
    first, firmware = {}, []
    for idx, x in enumerate(acc):
        if x[4] == "DCN" and x[5].startswith("DCHUBBUB_"):
            first.setdefault(x[5], idx)
    for name in sorted({b[5] for b in burst}, key=lambda n: first[n]):
        no, t, _, kind, _, _, dw, val = acc[first[name]]
        firmware.append("load:%d R %s 0x%x 0x%08x" % (no, name, dw, val) if kind == "R" else "# not read: %s (its first access is Linux's write at load line %d)" % (name, no))
    # The DMUB's commands between the commit's first message and the allow (its FAMS2 config, dcn401_hwseq.c:1408-1412
    # and :1476-1480): the inbox ring's write pointer, any task.
    dmub = [x for x in acc[msgs[disp][0]:a[0]] if x[3] == "W" and x[5] == "DMCUB_INBOX1_WPTR"]
    return prepare, burst, optimize, list(state.values()), a, firmware, dmub


def check_dmub(dmub):
    """A commit that told the DMUB nothing is Linux with FAMS off, whose CPU drives the OTG's DRR range itself: the
    comparison (rdna4::dalmode) does not hold those registers yet, so such a mode could read as equal to one whose
    DRR range differs. Until it does, such a trace is refused (row dal-mode)."""
    if not dmub:
        stop("the commit told the DMUB nothing (no FAMS2 config): rdna4::dalmode does not compare the OTG's DRR registers yet "
             "(OTG_V_TOTAL_MIN/MAX/CONTROL, OTG_STATIC_SCREEN_CONTROL), which such a mode sets; extend the comparison first (row dal-mode)")


def repeats(path):
    """{line of an access: N} for each access the decode folded with `... xN more` (a poll, a register read twice)."""
    out, last = {}, None
    for no, l in enumerate(open(path), 1):
        m = re.match(r"\s+\.\.\. x(\d+) more$", l.rstrip("\n"))
        if m and last is not None:
            out[last] = int(m.group(1))
        else:
            last = no
    return out


def main(src, dst):
    d = dcn()
    dec = d.decoder()
    with tempfile.TemporaryDirectory() as tmp:
        allp, initp = os.path.join(tmp, "all.txt"), os.path.join(tmp, "init.txt")
        dec.decode(src, allp, False)
        dec.decode(src, initp, True)
        acc, initacc, again = d.accesses(allp), d.accesses(initp), repeats(allp)
    if not initacc:
        stop(src + ": the init decode holds no access")
    binder = initacc[0][2]
    msgs = messages(acc)
    clocks, skipped, wm = init_parts(msgs, binder)
    prepare, burst, optimize, state, allow, firmware, dmub = mode_parts(acc, msgs)
    check_dmub(dmub)
    full = os.path.realpath(src)
    label = os.path.relpath(full, V2) if full.startswith(V2 + os.sep) else os.path.basename(src)
    sha = hashlib.sha256(open(src, "rb").read()).hexdigest()
    regen = "regenerate: python3 %s %s %s" % (ME, label, OUT_DIR)
    ihead = ["# linuxseq dal-init: %s sha256 %s, by %s; %s" % (label, sha, ME, regen),
             "# DC's init on the binding task %s: line = <where> M 0x<msg> 0x<argument> 0x<answer> 0x<value>|- (DALSMC numbering, clk_mgr/dcn401/dalsmc.h)" % binder,
             "# left out: %d messages of dcn401_initialize_min_clocks (load %d-%d, \"no display\": dcn10_init_pipes blanked every pipe before them)" % (
                 len(skipped), skipped[0][1] if skipped else 0, skipped[-1][1] if skipped else 0)]
    ibody = ["# part init_clocks"] + [mline(m) for m in clocks] + ["# part wm_table"] + [mline(m) for m in wm]
    mhead = ["# linuxseq dal-mode: %s sha256 %s, by %s; %s" % (label, sha, ME, regen),
             "# kwin's final mode: the plane's commit up to its first SetUclkPstateAllow 1 at load line %d, task %s, %s s" % (allow[1], allow[2], acc[allow[0]][1])]
    mbody = (["# part state"] + state + ["# part firmware"] + firmware + ["# part prepare"] + [mline(m) for m in prepare] + ["# part hub"]
             + ["load:%d %s %s 0x%x 0x%08x" % (b[0], b[3], b[5], b[6], b[7]) for b in burst for _ in range(1 + again.get(b[0], 0))]
             + ["# part optimize"] + [mline(m) for m in optimize]
             + ["# part dmub"] + ["load:%d W %s 0x%x 0x%08x" % (x[0], x[5], x[6], x[7]) for x in dmub])
    print("dal-init: %d clock messages, %d of the watermark table, %d left out; dal-mode: %d state registers, %d prepare, %d hub accesses, %d optimize, %d DMUB commands from load line %d" % (
        len(clocks), len(wm), len(skipped), len(state), len(prepare), sum(1 + again.get(b[0], 0) for b in burst), len(optimize), len(dmub), allow[1]))
    out = os.path.join(dst, "dcn")
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "dal-init.txt"), "w") as f:
        f.write("\n".join(ihead + ibody) + "\n")
    with open(os.path.join(out, "dal-mode.txt"), "w") as f:
        f.write("\n".join(mhead + mbody) + "\n")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    main(sys.argv[1], sys.argv[2])
