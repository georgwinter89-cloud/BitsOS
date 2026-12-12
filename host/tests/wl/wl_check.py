#!/usr/bin/env python3
"""Step 57c on the Mini-PC: one Windows program of plan/spec/windows-programme.md installed and used by its scripted
check, as the normal user (uid 1000) through Wine. Nothing is drawn, typed or compared with a picture: the program
gets its work through its own command line, a window is found in bitscomp's list by its app id and closed the way
its close button asks, and what counts is how it ended, what it printed and the file it wrote. Never QEMU, never a
download: the installer is already on the machine (pushed there by the desk). Only the repository's own
plan/spec/windows-programme.md is read, so Georg's yes is the one written there.

At the end the check's folders on /data are cleared (the fixtures, the program's output, an unpacked zip). What an
exe or msi installed stays in Wine's C: (/data/windows/drive_c), as a user's own install would; a clean C: for a
round is the desk's to make (removing /data/windows; Wine makes it again on its next start).

Usage: wl_check.py <host[:port]> <id> --installer PATH [--tls DIR|auto] [--token-file F]
  PATH  the program's installer (exe, msi) or zip on the Mini-PC, readable by uid 1000
Each step prints ok/FAIL; the last line is "summary: N failed"; exit 0 = every step ok. A green or red run adds one
line to results.txt beside this file."""
import datetime
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "..", "minipc"))
sys.path.insert(0, os.path.join(HERE, "..", "ab"))
import bits_ctl  # noqa: E402
import mp  # noqa: E402  (host/tests/minipc/mp.py)
import wl_fixtures  # noqa: E402
import wl_list  # noqa: E402
from bits_ctl import WINE  # noqa: E402
from wn_common import Steps  # noqa: E402  (host/tests/wn/wn_common.py, on the path through bits_ctl)
from user_start import FAULTS, data_ready, user_ids  # noqa: E402  (host/tests/ab/user_start.py)

LIST, RESULTS = wl_list.LIST, os.path.join(HERE, "results.txt")
# The user's own folder on /data (Wine's HOME), so every file is uid 1000's (build rule 11); D: is /data.
BASE, WBASE = "/data/home/1000/wl", "D:\\home\\1000\\wl"
# Bounds for a stuck program, not for a slow one: Wine's check, an installer, Wine's first start (it makes
# /data/windows), the window's close. Nothing here is timed or judged for speed.
CHECK_S, INSTALL_S, PROGRAM_S, CLOSE_S = 120, 1800, 600, 120
# How often bitscomp's window list is read while a window comes or goes.
WINDOW_POLL_S = 2


def places(p):
    kind = p["steps"]["datei"]
    name = "" if kind == "keine" else f"probe.{kind}"
    return {"{ein}": f"{WBASE}\\ein\\{name}", "{einordner}": f"{WBASE}\\ein", "{aus}": f"{WBASE}\\aus",
            "{ordner}": f"{WBASE}\\prog\\{p['id']}"}


def fill(word, p):
    for k, v in places(p).items():
        word = word.replace(k, v)
    return word


def install(o, p, path, step):
    have, why = bits_ctl.size(o, path)
    if not step(have is not None, f"the installer {path} is on the machine", why):
        return False
    still, kind = p["steps"]["still"].split(), p["Installer"]
    if kind == "zip":
        folder = f"{BASE}/prog/{p['id']}"
        argv = ["-c", 'rm -rf "$1" && mkdir -p "$1" && unzip -q -o "$2" -d "$1"', "sh", folder, path]
    elif kind == "msi":
        argv = [WINE, "msiexec", "/i", path, *still]
    else:
        argv = [WINE, path, *still]
    try:
        end, out, err = bits_ctl.run(o, "/bin/sh", argv, INSTALL_S)
    except bits_ctl.Stuck as e:
        step(False, f"{kind} installed", e)
        return False
    return step(end == "exit 0", f"{kind} installed ({' '.join(still) or 'unpacked'}): {end}", f"{out[-600:]}\n{err[-600:]}")


def fixture(o, p, step):
    kind = p["steps"]["datei"]
    head = 'rm -rf "$1/ein" "$1/aus" && mkdir -p "$1/ein" "$1/aus"'
    if kind == "keine":
        end, _, err = bits_ctl.run(o, "/bin/sh", ["-c", head, "sh", BASE])
        return step(end == "exit 0", f"the folders {BASE}/ein and aus as uid 1000", err)
    how, what = wl_fixtures.source(kind)
    target = f"{BASE}/ein/probe.{kind}"
    if how == "copy":
        want, why = bits_ctl.size(o, what)
        if not step(want is not None, f"{what} is on the stick", why):
            return False
        end, _, err = bits_ctl.run(o, "/bin/sh", ["-c", head + ' && cp "$2" "$3"', "sh", BASE, what, target])
    else:
        want = len(what)
        end, _, err = bits_ctl.run(o, "/bin/sh", ["-c", head + ' && cat > "$2"', "sh", BASE, target], stdin=what)
    got, why = bits_ctl.size(o, target)
    return step(end == "exit 0" and got == want, f"the {kind} file {target} written as uid 1000 ({got} of {want} bytes)", f"{end} {err.strip()} {why}")


def faults(text, step):
    """user_start's crash and refusal words, in stdout too: output handed out while the program ran mixes both."""
    seen = [f for f in FAULTS if f in text]
    return step(not seen, "its output shows no crash and no refused right", f"{', '.join(seen)}: {text[-800:]}")


def ends_itself(o, p, prog, args, step):
    s = p["steps"]
    argv = [WINE, "--console", prog, *args] if s["art"] == "konsole" else [WINE, prog, *args]
    try:
        end, out, err = bits_ctl.run(o, "/bin/sh", argv, PROGRAM_S)
    except bits_ctl.Stuck as e:
        return step(False, f"{p['name']} ends by itself", e)
    step(end == f"exit {s['exit']}", f"{p['name']} ended: {end}, want exit {s['exit']}", f"{out[-800:]}\n{err[-800:]}")
    if s["ausgabe"] != "-":
        step(s["ausgabe"] in out + err, f"its output holds {s['ausgabe']!r}", f"{out[-800:]}\n{err[-800:]}")
    faults(out + err, step)


def with_window(o, p, prog, args, step):
    """Started through the run tool (so its end comes back), found in bitscomp's list, closed, ended."""
    s, before = p["steps"], {w["id"] for w in bits_ctl.windows(o)}
    state, value = bits_ctl.start(o, "/bin/sh", [WINE, prog, *args], first_ms=5000)
    if state == "ended":
        end, out, err = value
        return step(False, f"{p['name']} keeps running with a window", f"ended at once: {end}\n{out[-600:]}\n{err[-600:]}")
    call, progress = value
    try:
        return watched(o, p, (before, call, progress), step)
    except SystemExit:
        # A RED of bits_ctl midway (a refused call, a window line of another shape): the program does not stay.
        print(f"     {bits_ctl.stop(o, call)}", flush=True)
        raise


def watched(o, p, started, step):
    """with_window's part while the program runs: its window found, checked, closed, and its end."""
    s, (before, call, progress) = p["steps"], started
    win = wait_for(lambda: next((w for w in bits_ctl.windows(o) if w["id"] not in before and w.get("app_id", "").lower() == s["fenster"].lower()), None), PROGRAM_S)
    if not step(win is not None, f"a window with app id {s['fenster']} in bitscomp's list", bits_ctl.ctl(o, "list")[-800:]):
        print(f"     {bits_ctl.stop(o, call)}", flush=True)
        return False
    step(win.get("visible") == "true", "the window is visible", win["line"])
    end, status, _ = bits_ctl.run(o, "/bin/cat", [f"/proc/{win.get('pid', '0')}/status"])
    uid = next((l.split()[1] for l in status.splitlines() if l.startswith("Uid:")), None)
    step(end == "exit 0" and uid == "1000", f"the window's process runs as uid 1000 (Uid {uid})", status[-300:])
    bits_ctl.ctl(o, "close", win["id"])
    gone = wait_for(lambda: win["id"] not in {w["id"] for w in bits_ctl.windows(o)}, CLOSE_S)
    step(bool(gone), "the window is gone after its close request", bits_ctl.ctl(o, "list")[-800:])
    try:
        end, out, err = bits_ctl.finish(o, call, CLOSE_S, p["name"], progress)
    except bits_ctl.Stuck as e:
        return step(False, f"{p['name']} ends after the close", e)
    step(end == f"exit {s['exit']}", f"{p['name']} ended: {end}, want exit {s['exit']}", f"{out[-800:]}\n{err[-800:]}")
    faults(out + err, step)


def wait_for(probe, bound_s):
    t0 = time.time()
    while True:
        got = probe()
        if got or time.time() - t0 > bound_s:
            return got
        time.sleep(WINDOW_POLL_S)


def result(o, p, step):
    r = wl_list.result_name(p["steps"])
    if r is None:
        return
    name, least = r
    got, why = bits_ctl.size(o, f"{BASE}/aus/{name}")
    step(got is not None and got >= least, f"the program wrote {name} ({got} bytes, at least {least})", why)


def clear(o, p, step):
    end, _, err = bits_ctl.run(o, "/bin/sh", ["-c", 'rm -rf "$1/ein" "$1/aus" "$1/prog/$2"', "sh", BASE, p["id"]])
    step(end == "exit 0", f"the check's folders {BASE}/ein, aus and prog/{p['id']} cleared", f"{end} {err.strip()}")


def record(p, step, tree):
    """One line in the tracked results.txt: no address of the machine, which would be one network's own."""
    line = f"{datetime.date.today().isoformat()} {p['id']} {'green' if not step.failed else f'red {step.failed}'} {tree}"
    with open(RESULTS, "a", encoding="utf-8") as f:
        f.write(line + "\n")
    print(f"results.txt: {line}", flush=True)


def use(o, p, path, step):
    """Wine's check, the install, the fixture, the program and its file -> Wine's tree line."""
    end, out, err = bits_ctl.run(o, "/bin/sh", [WINE, "--check"], CHECK_S)
    step(end == "exit 0" and "wine: windows folder: /" in out, "wine --check: exit 0 with a windows folder", f"{out[-800:]}\n{err[-400:]}")
    tree = next((l for l in out.splitlines() if l.startswith("wine: tree ")), "wine: tree unknown")
    if install(o, p, path, step) and fixture(o, p, step):
        prog, args = fill(p["steps"]["prog"], p), [fill(w, p) for w in p["steps"]["argv"]]
        if p["steps"]["art"] == "fenster":
            with_window(o, p, prog, args, step)
        else:
            ends_itself(o, p, prog, args, step)
        result(o, p, step)
    return tree


def main(argv):
    o = mp.options(argv, positional=2, values=("--installer",))
    path = o.values["--installer"]
    if not path:
        raise SystemExit(__doc__)
    try:
        progs, _ = wl_list.read(LIST)
    except wl_list.ListError as e:
        raise SystemExit(f"RED: the list: {e}") from e
    p = next((x for x in progs if x["id"] == o.rest[1]), None)
    if p is None:
        raise SystemExit(f"RED: no program {o.rest[1]!r} in the list")
    if p["Download erlaubt"] != "ja":
        raise SystemExit(f"RED: {p['id']}: Download erlaubt is {p['Download erlaubt']!r}: Georg has not said yes to it")
    for need, note in p["held"]:
        print(f"note: {p['id']} needs {need}: {note}", flush=True)
    # Before anything is written on the machine: a RED here leaves nothing to clear and no run to record.
    user_ids(o)
    data_ready(o)
    step = Steps()
    # A call past its bound has been stopped (bits_ctl.finish), a RED of bits_ctl (SystemExit: a refused call, a
    # window line of another shape) has stopped the program it was watching; either way the run goes on to the
    # clearing and its line.
    try:
        tree = use(o, p, path, step)
    except bits_ctl.Stuck as e:
        tree = "wine: tree unknown"
        step(False, "every call on the machine ended within its bound", e)
    except SystemExit as e:
        tree = "wine: tree unknown"
        step(False, "the check ran to its end", e.code)
    try:
        clear(o, p, step)
    except (bits_ctl.Stuck, SystemExit) as e:
        step(False, "the check's folders cleared", getattr(e, "code", e))
    print(f"summary: {step.failed} failed", flush=True)
    record(p, step, tree)
    return 1 if step.failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
