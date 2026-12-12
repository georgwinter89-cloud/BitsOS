"""The Mini-PC's programs and windows over MCP for checks of Windows programs: a program run to its end (polling
`output` while it runs), a program left running and finished later, the compositor's `bitscomp ctl` and its window
list, a file's size. Built for wl_check.py; host/tests/wn/wn_window.py takes its window list from here, and both take
the launcher's paths from host/tests/wn/wn_common.py. host/tests/minipc/blk0.py still keeps its own run (a change
request asks the desk to name this one module for all of them). The address and the key store are
host/tests/minipc/mp.py's; the run tool's answer is read by host/tests/ab/user_start.py's parse_run."""
import base64
import json
import os
import re
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "minipc"))
sys.path.insert(0, os.path.join(HERE, "..", "ab"))
sys.path.insert(0, os.path.join(HERE, "..", "wn"))
import mp  # noqa: E402
from user_start import parse_run  # noqa: E402
from wn_common import BITSCOMP, ENV, WINE  # noqa: E402,F401  (the launcher's paths: one place, host/tests/wn/wn_common.py)
# How often a running program is asked again: the answer only says "still running", so this is no limit.
POLL_S = 5


# A `ctl list` line (ctl.rs list()): the compositor's own fields, then app_id unquoted as the program set it, the
# title as a Rust string literal (an inner quote is \"), then the compositor's pid, hung, ws. The program's two
# values are cut out first, so neither can stand in for id or pid.
LIST_LINE = re.compile(r'(?P<head>.*?) app_id=(?P<app_id>.*) title=(?P<title>"(?:[^"\\]|\\.)*") (?P<tail>pid=.*)')


class Stuck(Exception):
    """A program that did not end within its bound (a stuck one, not a slow one: the bound is the caller's). It has
    been stopped: the stop tool's answer is in the text."""


def start(o, path, args, first_ms=30000, stdin=None):
    """Starts a program as the run tool's user -> ('ended', (end, out, err)) or ('running', (call, progress))."""
    a = {"path": path, "args": list(args), "env": ENV, "timeout_ms": first_ms}
    if stdin is not None:
        a["stdin_b64"] = base64.b64encode(stdin).decode()
    err, text, _ = mp.call(o, "run", a, timeout=first_ms / 1000 + 120)
    return answer(path, err, text)


def answer(what, err, text):
    """The run tool's and output's answers (crates/mcp/src/calls.rs, conn.rs, proc/src/mcp_run.rs) -> ('ended',
    (end, out, err)) or ('running', (call, progress)). Past its timeout_ms run answers as an error "Still running:
    run (call n) ..." with the output so far after "--- progress so far ---"; output answers "call n run: running
    after ..." and the new output while it runs, and "call n run: finished after ...", the new output, then run's own
    answer from its `pid p ended:` line once it ended. Output handed out as progress is not in run's own answer."""
    m = re.search(r"\(call (\d+)\)", text)
    if err and text.startswith("Still running") and m:
        return "running", (int(m.group(1)), text.split("--- progress so far ---\n", 1)[1] if "--- progress so far ---\n" in text else "")
    if err:
        raise SystemExit(f"RED: MCP {what}: {text.strip()[:400]}")
    head, _, rest = text.partition("\n")
    if " ended: " in head:
        return "ended", parse_run(text)
    call = re.match(r"call (\d+) run: (running|finished)", head)
    if call and call.group(2) == "running":
        return "running", (int(call.group(1)), rest)
    at = re.search(r"^pid \d+ ended: ", rest, re.M)
    if call and at:
        end, out, errout = parse_run(rest[at.start():])
        return "ended", (end, rest[:at.start()] + out, errout)
    raise SystemExit(f"RED: MCP {what}: neither an end nor a running call: {text[:300]}")


def finish(o, call, bound_s, what="", progress=""):
    """Waits for a running call's end -> (end, out, err); out begins with the progress handed out before (stdout
    and stderr as the tool mixed them). Stuck after bound_s."""
    t0 = time.time()
    while True:
        err, text, _ = mp.call(o, "output", {"call": call}, timeout=120)
        state, value = answer(f"output {call} ({what})", err, text)
        if state == "ended":
            return value[0], progress + value[1], value[2]
        progress += value[1]
        if time.time() - t0 > bound_s:
            raise Stuck(f"{what} still ran after {bound_s} s (call {call}); {stop(o, call)}")
        time.sleep(POLL_S)


def run(o, path, args, bound_s=60, stdin=None):
    """A program run to its end -> (end, out, err)."""
    state, value = start(o, path, args, min(bound_s, 600) * 1000, stdin)
    return value if state == "ended" else finish(o, value[0], bound_s, " ".join([path, *args]), value[1])


def stop(o, call):
    """Ends a call's program at once (SIGKILL, the stop tool by call); its answer is said, never dropped."""
    err, text, _ = mp.call(o, "stop", {"call": call})
    return f"stop call {call}: {'refused: ' if err else ''}{text.strip()[:200]}"


def ctl(o, *words):
    """`bitscomp ctl` -> its stdout; any end but exit 0 ends the check RED (wn_common.ctl hands any end back)."""
    end, out, err = run(o, BITSCOMP, ["ctl", *words])
    if end != "exit 0":
        raise SystemExit(f"RED: bitscomp ctl {' '.join(words)}: {end} {err.strip()[:300]}")
    return out


def windows(o):
    """bitscomp's window list: one dict per window (id, app_id, title, pid, visible, ... and the whole line)."""
    return window_list(ctl(o, "list"))


def window_list(text):
    """The windows of a `ctl list` answer; title keeps its quotes and escapes."""
    out = []
    for line in text.splitlines():
        m = LIST_LINE.fullmatch(line)
        if " app_id=" in line and not m:
            raise SystemExit(f"RED: bitscomp ctl list: a window line of another shape: {line[:300]}")
        if m:
            w = dict(re.findall(r"(\w+)=(\S+)", m.group("head") + " " + m.group("tail")))
            out.append(w | {"app_id": m.group("app_id"), "title": m.group("title"), "line": line})
    return out


def size(o, path):
    """-> (bytes, "") for a file, (None, the stat tool's refusal) when it is not there or not readable."""
    err, text, _ = mp.call(o, "stat", {"path": path})
    if err:
        return None, text.strip()[:300]
    return int(json.loads(text)["size"]), ""
