#!/usr/bin/env python3
"""WZ (wave 61, build rule 11): every program of a table started as the normal user (uid 1000) through the `run` MCP
tool, and how it ended, its stderr and the lines it must print checked. Nothing is drawn, typed or compared with a
picture. One checker for both runs: BitsOS's own programs in QEMU (host/tests/ab/40-user-start.sh with
user/tools/uid-cases.txt) and the big foreign programs on the Mini-PC without a screen
(host/tests/minipc/user-start.sh with host/tests/minipc/uid-foreign.txt; the desk runs it, never a gate).

Usage: user_start.py <host[:port]> <table> [--tls DIR|auto] [--token-file F] [--wait S]   (token also from BITSOS_TOKEN)
  --wait S  a machine that is still starting (QEMU): ask again until it answers, at most S seconds

A table line:  <name> <end> <stderr> <seconds> <program> [args...] [| <text> ...]
  end      an exit code, or `ready` for a program that runs on: it is ended after <seconds> and is green when every
           <text> came before (its ready line)
  stderr   `empty` (nothing on stderr), `some` (a usage error: there must be text) or `any`
  seconds  how long it may take
  program  an absolute path or a name in /bin; words as in a shell (quotes group)
  | text   a text its output (stdout or stderr) must hold; several are separated by ` | `
Before the cases /data must be mounted writable (the user's home is on it): the checker waits while V2 makes it.
Whatever the table says, stderr must not show a crash or a refusal the program did not expect (FAULTS).
Exit 0 = green; every case prints one line."""
import http.client
import os
import shlex
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "minipc"))
import mp  # noqa: E402

# A crash, or rights uid 1000 does not have (rule 11's two findings of release 187), unless a <text> names it.
FAULTS = ("panicked at", "Segmentation fault", "Permission denied", "EACCES", "Read-only file system", "core dumped")
STDERR = ("empty", "some", "any")


def parse_table(text):
    """-> [dict(name, end, stderr, seconds, argv, want)]; a bad line raises ValueError naming it."""
    cases, names = [], set()
    for n, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        head, *want = [p.strip() for p in line.split(" | ")]
        w = shlex.split(head)
        if len(w) < 5:
            raise ValueError(f"line {n}: want <name> <end> <stderr> <seconds> <program> [args...]: {raw}")
        name, end, err, secs, argv = w[0], w[1], w[2], w[3], w[4:]
        if name in names:
            raise ValueError(f"line {n}: {name} twice")
        if not (end == "ready" or end.isdigit()):
            raise ValueError(f"line {n}: end {end!r} is no exit code and not 'ready'")
        if err not in STDERR:
            raise ValueError(f"line {n}: stderr {err!r} is not one of {', '.join(STDERR)}")
        if not secs.isdigit() or int(secs) == 0:
            raise ValueError(f"line {n}: seconds {secs!r}")
        if end == "ready" and not want:
            raise ValueError(f"line {n}: a 'ready' case names its ready line after ' | '")
        if any(not x for x in want):
            raise ValueError(f"line {n}: an empty text after ' | '")
        names.add(name)
        cases.append({"name": name, "end": end, "stderr": err, "seconds": int(secs), "argv": argv, "want": want})
    if not cases:
        raise ValueError("the table has no case")
    return cases


def parse_run(text):
    """The run tool's answer -> (end, stdout, stderr); end is `exit N` or `signal N`. The byte counts say where each
    output ends (the tool adds a newline where there was none)."""
    head = text.split("\n", 1)[0]
    if " ended: " not in head:
        raise ValueError(f"no end in: {head}")
    end = head.split(" ended: ", 1)[1].split(",")[0].split(" (")[0].strip()

    def section(name, start):
        marker = f"--- {name} ("
        at = text.find(marker, start)
        if at < 0:
            raise ValueError(f"no {name} section")
        n = int(text[at + len(marker):].split(" ", 1)[0])
        body_at = text.index(") ---\n", at) + len(") ---\n")
        body = text[body_at:].encode()[:n].decode(errors="replace")
        return body, body_at + len(body)

    out, after = section("stdout", 0)
    err, _ = section("stderr", after)
    return end, out, err


def judge(case, end, out, err):
    """-> the list of what is wrong (empty: green)."""
    bad = []
    if case["end"] == "ready":
        if end.startswith("exit"):
            bad.append(f"ended by itself ({end}) instead of running on")
    elif end != f"exit {case['end']}":
        bad.append(f"{end}, want exit {case['end']}")
    if case["stderr"] == "empty" and err.strip():
        bad.append("stderr is not empty")
    if case["stderr"] == "some" and not err.strip():
        bad.append("no text on stderr")
    both = out + err
    for w in case["want"]:
        if w not in both:
            bad.append(f"no {w!r} in its output")
    for f in FAULTS:
        if f in err and not any(f in w for w in case["want"]):
            bad.append(f"stderr says {f!r}")
    return bad


def run_args(case):
    prog, *args = case["argv"]
    a = {"path": prog, "args": args, "timeout_ms": case["seconds"] * 1000 + 10000}
    if case["end"] == "ready":
        a["kill_after_ms"] = case["seconds"] * 1000
    return a


def wait_ready(o, secs):
    """Until the MCP server answers `version` (QEMU still booting), at most `secs` seconds."""
    end = time.time() + secs
    while True:
        try:
            mp.mcp_tls.call_full(o.hostport, o.token, "version", {}, 30, o.tls, o.token_file)
            return
        except (OSError, ValueError, http.client.HTTPException) as e:
            if time.time() > end:
                raise SystemExit(f"RED: no MCP answer at {o.hostport} within {secs} s: {e}") from e
            time.sleep(2)


def user_ids(o):
    """The `run` tool's user: `id -u` must say 1000 (the tool's default on V2) before any case counts."""
    err, text, _ = mp.call(o, "run", {"path": "id", "args": ["-u"], "timeout_ms": 30000})
    if err:
        raise SystemExit(f"RED: run id -u: {text}")
    end, out, _ = parse_run(text)
    if end != "exit 0" or out.strip() != "1000":
        raise SystemExit(f"RED: the run tool starts programs as uid {out.strip()!r} ({end}), not as the normal user 1000")
    err, text, _ = mp.call(o, "run", {"path": "id", "args": ["-G"], "timeout_ms": 30000})
    groups = parse_run(text)[1].strip() if not err else f"unknown ({text})"
    print(f"user: uid 1000, groups {groups}", flush=True)


COMING = ("waiting", "creating")


def data_ready(o, still_s=300, poll_s=1.0):
    """The user's files live on /data (/data/home/1000): wait while V2 still makes or mounts it, and refuse a /data
    that is not there or not writable. The kernel's phases only go forward (waiting, creating, then an end), so only
    a step forward is progress: the wait ends red on a state that stays for `still_s` without one, and on a state
    that goes back, which would reset the clock for ever (the same rule as abi-diff's `DataWait`,
    host/xtask/src/abi_diff/uid.rs; Rust and Python cannot share it)."""
    last, since = None, time.time()
    while True:
        err, text, _ = mp.call(o, "run", {"path": "cat", "args": ["/run/bitsos/data-state"], "timeout_ms": 30000})
        if err:
            raise SystemExit(f"RED: run cat /run/bitsos/data-state: {text}")
        end, out, errout = parse_run(text)
        state = out.strip() if end == "exit 0" else f"unreadable ({errout.strip()})"
        w = state.split()
        if len(w) >= 3 and w[0] == "mounted" and w[2] == "rw":
            print(f"data: {state}", flush=True)
            return
        if state not in COMING:
            raise SystemExit(f"RED: the user's files need a writable /data; /run/bitsos/data-state says {state!r}")
        rank = COMING.index(state)
        if last is not None and rank < last:
            raise SystemExit(f"RED: /run/bitsos/data-state went back from {COMING[last]!r} to {state!r}")
        if rank != last:
            last, since = rank, time.time()
        elif time.time() - since > still_s:
            raise SystemExit(f"RED: /data stayed {state!r} for {still_s} s")
        time.sleep(poll_s)


def main(argv):
    o = mp.options(argv, positional=2, values=("--wait",))
    wait = o.values["--wait"]
    if wait is not None:
        if not wait.isdigit():
            raise SystemExit(f"--wait wants seconds, not {wait!r}")
        wait_ready(o, int(wait))
    with open(o.rest[1]) as f:
        try:
            cases = parse_table(f.read())
        except ValueError as e:
            raise SystemExit(f"RED: {o.rest[1]}: {e}") from e
    user_ids(o)
    data_ready(o)
    red = []
    for c in cases:
        err, text, _ = mp.call(o, "run", run_args(c), timeout=c["seconds"] + 60)
        if err:
            bad = [f"run refused: {text.strip()}"]
            end = out = errout = ""
        else:
            try:
                end, out, errout = parse_run(text)
                bad = judge(c, end, out, errout)
            except ValueError as e:
                end, out, errout, bad = "", "", "", [f"answer not read: {e}: {text[:300]}"]
        if bad:
            red.append(c["name"])
            print(f"RED: {c['name']} ({' '.join(c['argv'])}): {'; '.join(bad)}\n--- stdout ---\n{out[-1500:]}--- stderr ---\n{errout[-1500:]}", flush=True)
        else:
            print(f"ok: {c['name']} ({end})", flush=True)
    if red:
        raise SystemExit(f"RED: {len(red)} of {len(cases)} programs as uid 1000: {', '.join(red)}")
    print(f"GREEN: {len(cases)} programs started as uid 1000 ended as the table says", flush=True)


if __name__ == "__main__":
    main(sys.argv[1:])
