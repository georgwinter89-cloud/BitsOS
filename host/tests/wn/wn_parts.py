#!/usr/bin/env python3
"""W63 WB on real hardware (host/tests/minipc/wine-parts.sh): DXVK, vkd3d-proton, Gecko and wine-mono through the launcher.

Usage: wn_parts.py <probe folder> <host[:port]> [--tls DIR|auto] [--token-file F]   (host/tests/minipc/mp.py's options)
Each step prints ok/FAIL; exit 0 = every step ok."""
import base64
import json
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import wn_common as wn  # noqa: E402
from wn_common import WINE, ctl, mp, run, step  # noqa: E402

HERE = "/data/home/1000/wn50"
DOS = "D:\\home\\1000\\wn50\\"
LOG = "/run/user/1000/wine/wine.log"
# A first start may prepare /data/windows (wineboot, Mono's registration): a bound for a stuck start, not a slow one.
START_MS = 900000
PROBES = sys.argv[1]
O = wn.connect(sys.argv[2:])


def wine(*args):
    return run("/bin/sh", [WINE, "--console", *args], START_MS)


def put(path, data):
    step_ = 128 << 10
    for off in range(0, len(data), step_):
        err, t, _ = mp.call(O, "write_file", {"path": path, "data": base64.b64encode(data[off:off + step_]).decode(), "offset": off, "parents": True})
        if err:
            return t
    return None


def read(path):
    """-> (the file's text, None), or (None, why it could not be read)."""
    err, text, _ = mp.call(O, "read_file", {"path": path})
    if err:
        return None, text.strip()[:300]
    j = json.loads(text)
    return (j["text"] if "text" in j else base64.b64decode(j.get("data", "")).decode("utf-8", "replace")), None


def main():
    _, text, out = run("/bin/sh", [WINE, "--check"], 120000)
    step(" ended: exit 0" in text and "wine: desktop: /" in out, "wine --check: exit 0 with a desktop", out)
    parts = re.search(r"^wine: parts: (.*)$", out, re.M)
    if not step(parts is not None and all(p in parts.group(1) for p in ("wine-mono ", "wine-gecko ", "dxvk ", "vkd3d-proton ")), "the tree names its parts", out):
        return 1
    mono = re.search(r"wine-mono (\d[^-;]*)", parts.group(1)).group(1)
    for name in ("probe64.exe", "probe32.exe"):
        with open(os.path.join(PROBES, name), "rb") as f:
            why = put(f"{HERE}/{name}", f.read())
        step(why is None, f"{name} written to {HERE}", why)
    run("/bin/sh", ["-c", f"cp /boot/BITSOS2/wine/share/wine/mono/wine-mono-{mono}/lib/mono/4.5/monop.exe {HERE}/ && chmod -R a+rX {HERE}"])
    for prog, what, want in (("probe64.exe", "d3d11", "d3d11 device "), ("probe32.exe", "d3d11", "d3d11 device "), ("probe64.exe", "d3d12", "d3d12 device ")):
        _, text, out = wine(DOS + prog, what)
        step(want in out, f"{prog} {what}: a device on the GPU ({out.strip()[-120:]})", text)
    _, text, out = wine(DOS + "monop.exe", "System.Version")
    step("public sealed class Version" in out, "a .NET program on wine-mono (monop.exe System.Version)", text)
    # Gecko draws into a window: the probe in the desktop, its output in the launcher's log.
    before, why = read(LOG)
    if step(before is not None, f"the launcher's log {LOG} is read", why):
        step(ctl("spawn", "/bin/sh", WINE, DOS + "probe64.exe", "html").startswith("pid "), "bitscomp ctl spawn wine probe64.exe html")
        end, got = time.time() + START_MS / 1000, ""
        while time.time() < end:
            now, why = read(LOG)
            if now is None:
                got = f"the log could not be read again: {why}"
                break
            got = now[len(before):]
            if re.search(r"^html ", got, re.M) or "Wine ended" in got:
                break
            time.sleep(2)
        step(re.search(r"^html Gecko draws here", got, re.M) is not None, "Gecko made and read an HTML document in the desktop", got[-1500:])
    run("/bin/sh", ["-c", f"rm -rf {HERE}"])
    print(f"summary: {step.failed} failed")
    return 1 if step.failed else 0


sys.exit(main())
