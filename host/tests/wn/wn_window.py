#!/usr/bin/env python3
"""WN-1 on real hardware (40-notepad-window.sh): Notepad through Wine's Wayland driver and foot side by side.

Usage: wn_window.py <host[:port]> [--tls DIR|auto] [--token-file F]   (host/tests/minipc/mp.py's options)
Each step prints ok/FAIL; exit 0 = every step ok."""
import base64
import json
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "wl"))
import wn_common as wn  # noqa: E402
from wn_common import WINE, ctl, mp, run, step  # noqa: E402
import bits_ctl  # noqa: E402  (host/tests/wl/bits_ctl.py)

TITLES = ("Untitled - Notepad", "Unbenannt - Editor")
# The first start makes /data/windows (Wine copies its programs to C:): a bound for a stuck start, not a slow one.
WINDOW_S = 600
O = wn.connect(sys.argv[1:])


def ppm(data):
    """(width, height, rgb bytes) of a binary P6 picture."""
    m = re.match(rb"P6\s+(\d+)\s+(\d+)\s+(\d+)\s", data)
    w, h = int(m.group(1)), int(m.group(2))
    return w, h, data[m.end():m.end() + w * h * 3]


def fetch(path):
    out, off = b"", 0
    while True:
        err, text, _ = mp.call(O, "read_file", {"path": path, "offset": off, "length": 2 << 20})
        if err:
            return None
        j = json.loads(text)
        piece = j["text"].encode() if "text" in j else base64.b64decode(j["data"])
        out += piece
        if j.get("eof", True):
            return out
        off = int(j.get("next_offset", off + len(piece)))


def main():
    _, text, out = run("/bin/sh", [WINE, "--check"], 120000)
    step(" ended: exit 0" in text and "wine: desktop: /" in out, "wine --check: exit 0 with a desktop", out)
    before = {w["id"] for w in bits_ctl.windows(O)}
    step(ctl("spawn", "foot").startswith("pid "), "bitscomp ctl spawn foot")
    step(ctl("spawn", "/bin/sh", WINE, "notepad").startswith("pid "), "bitscomp ctl spawn wine notepad")
    end, pad, ft = time.time() + WINDOW_S, None, None
    while time.time() < end and not (pad and ft):
        new = [w for w in bits_ctl.windows(O) if w["id"] not in before]
        pad = next((w for w in new if w.get("app_id") == "notepad.exe"), None)
        ft = next((w for w in new if w.get("app_id") == "foot"), None)
        time.sleep(2)
    if not step(pad is not None and ft is not None, "both windows in ctl list (foot and notepad.exe)", ctl("list")):
        return 1
    title = pad["title"].strip('"')
    step(title in TITLES, f"Notepad's title is Wine's ({title!r})")
    step(pad.get("visible") == "true", "Notepad's window is visible", pad)
    x, y, w, h = (int(v) for v in re.search(r"frame=(-?\d+),(-?\d+) (\d+)x(\d+)", pad["line"]).groups())
    shot = "/tmp/wn40.ppm"
    step(re.match(r"\d+x\d+", ctl("shot", shot)) is not None, "bitscomp ctl shot")
    data = fetch(shot)
    if step(data is not None and data.startswith(b"P6"), "the picture is read back", shot):
        sw, sh, rgb = ppm(data)
        colours = {rgb[(r * sw + c) * 3:(r * sw + c) * 3 + 3] for r in range(max(y, 0), min(y + h, sh), 4) for c in range(max(x, 0), min(x + w, sw), 4)}
        step(len(colours) > 1, f"Notepad's frame holds more than one colour ({len(colours)}): it drew")
    _, _, pid = run("/bin/pidof", ["wineserver"])
    _, _, fds = run("/bin/sh", ["-c", f"ls -l /proc/{pid.split()[0] if pid.split() else 0}/fd"])
    step("ntsync" in fds, "the wineserver holds /dev/ntsync", fds[-600:])
    for win in (pad, ft):
        ctl("close", win["id"])
    end = time.time() + 30
    while time.time() < end and {pad["id"], ft["id"]} & {w["id"] for w in bits_ctl.windows(O)}:
        time.sleep(1)
    step(not {pad["id"], ft["id"]} & {w["id"] for w in bits_ctl.windows(O)}, "both windows closed again")
    print(f"summary: {step.failed} failed")
    return 1 if step.failed else 0


sys.exit(main())
