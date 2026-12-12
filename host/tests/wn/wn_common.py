"""What the scripts for real hardware share (wn_window.py, wn_parts.py; host/tests/wl/wl_check.py takes Steps): the
launcher's paths, the step counter, one `run` call through host/tests/minipc/mp.py and `bitscomp ctl` on it. A script
calls connect() with its mp options first."""
import os
import re
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "minipc"))
import mp  # noqa: E402

BITSCOMP = "/boot/BITSOS2/bin/bitscomp"
WINE = "/boot/BITSOS2/bin/wine"
ENV = {"PATH": "/bin:/usr/bin:/boot/BITSOS2/bin", "XDG_RUNTIME_DIR": "/run/user/1000"}
O = None


class Steps:
    """A check's steps: each printed ok or FAIL (with the detail's last 1500 characters), the failed ones counted."""

    def __init__(self):
        self.failed = 0

    def __call__(self, ok, what, detail=""):
        print(f"{'ok  ' if ok else 'FAIL'} {what}" + ("" if ok else f"\n     {str(detail)[-1500:]}"), flush=True)
        self.failed += not ok
        return ok


# The wn scripts' one counter (step.failed).
step = Steps()


def connect(argv):
    global O
    O = mp.options(argv)
    return O


def run(path, args, ms=60000):
    """-> (isError, the tool's text, the program's stdout). The call waits for the run's own bound and a minute more,
    never less than mp's default."""
    err, text, _ = mp.call(O, "run", {"path": path, "args": args, "env": ENV, "timeout_ms": ms}, timeout=max(900, ms // 1000 + 60))
    m = re.search(r"--- stdout \(\d+ bytes\) ---\n(.*?)--- stderr", text, re.S)
    return err, text, (m.group(1) if m else "")


def ctl(*words):
    """`bitscomp ctl` -> its stdout, whatever its end: the caller judges the answer (host/tests/wl/bits_ctl.ctl is the
    strict one, which ends the check on any end but exit 0)."""
    return run(BITSCOMP, ["ctl", *words])[2]
