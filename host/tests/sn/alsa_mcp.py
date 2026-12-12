#!/usr/bin/env python3
"""SN-4 scenario client: over MCP (QEMU hostfwd) it puts the test WAVs on V2, runs alsa-hw (raw ioctls; its
transcript must equal alsa-hw.expected), aplay -D hw:0,0 (S16 and FLOAT_LE at 48 kHz), aplay -D default (S16 at
44.1 kHz through plug), speaker-test, and prints each program's output for the log.

Usage: alsa_mcp.py <host port> <token> <dir with s48.wav f48.wav s441.wav> <alsa-hw.expected>
Exit status 0 = green."""
import base64
import http.client
import json
import sys
import time
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "lib"))
import mcp_tls  # noqa: E402

PORT, TOKEN, WAVS, EXPECTED = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
next_id = 0
fail = False


def rpc(c, method, params=None):
    global next_id
    next_id += 1
    c.request("POST", "/mcp", json.dumps({"jsonrpc": "2.0", "id": next_id, "method": method, "params": params or {}}),
              {"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
    r = c.getresponse()
    j = json.loads(r.read() or b"null")
    if r.status != 200 or not j or "result" not in j:
        raise ValueError(f"{method}: HTTP {r.status} {j}")
    return j["result"]


def connect(wait_s):
    end = time.time() + wait_s
    while True:
        try:
            c = mcp_tls.Qemu("127.0.0.1", PORT, timeout=120)
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "sn4-alsa", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(1)


def call(c, name, args):
    r = rpc(c, "tools/call", {"name": name, "arguments": args})
    return r["isError"], "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")


def need(cond, what, detail=""):
    global fail
    if cond:
        print(f"ok   {what}")
    else:
        print(f"FAIL {what}\n{detail}")
        fail = True


def put(c, path, data):
    step = 96 * 1024
    for off in range(0, len(data), step):
        err, t = call(c, "write_file", {"path": path, "data": base64.b64encode(data[off:off + step]).decode(), "offset": off})
        if err:
            raise SystemExit(f"RED: write_file {path} at {off}: {t}")


def ok(st):
    return bool(st) and st.endswith("exit 0")


def run(c, argv, timeout_ms=60000):
    err, t = call(c, "run", {"path": argv[0], "args": argv[1:], "timeout_ms": timeout_ms, "kill_after_ms": timeout_ms})
    if err or "\n--- stdout (" not in t:
        return None, t, t
    head, rest = t.split("\n--- stdout (", 1)
    out, errpart = rest.split("\n--- stderr (", 1)
    body = lambda part: part.split(") ---", 1)[1].removeprefix("\n")
    return head.splitlines()[0], body(out), body(errpart)


def main():
    c = connect(180)
    for name in ["s48", "f48", "s441"]:
        put(c, f"/tmp/{name}.wav", open(f"{WAVS}/{name}.wav", "rb").read())
    print("ok   the three WAVs are on V2")
    # SN-12: no word is the usage (exit 2, nothing opened or played); the self-test needs its word.
    st, out, err = run(c, ["/bin/alsa-hw"])
    need(bool(st) and st.endswith("exit 2") and out == "" and err.startswith("usage: alsa-hw "), "alsa-hw without a word: usage, exit 2", f"{st}\n{out}{err}")
    # Every malformed call is the usage too (SN-12 fixer): a typo, an extra word, a value that is no number.
    for argv in (["mastr", "5"], ["state", "x"], ["selftest", "x"], ["master", "abc"], ["jack", "1"]):
        st, out, err = run(c, ["/bin/alsa-hw"] + argv)
        need(bool(st) and st.endswith("exit 2") and out == "" and err.startswith("usage: alsa-hw "),
             f"alsa-hw {' '.join(argv)}: usage, exit 2, no write", f"{st}\n{out}{err}")
    st, out, err = run(c, ["/bin/alsa-hw", "selftest"])
    print(f"--- alsa-hw selftest: {st}\n{out}{err}")
    want = open(EXPECTED).read()
    need(ok(st) and out.rstrip("\n") == want.rstrip("\n"), "alsa-hw: every answer as linux-7.3.1 gives it",
         "\n".join(f"  got  {g}\n  want {w}" for g, w in zip(out.splitlines() + [""] * 40, want.splitlines()) if g != w))
    for argv in (["/bin/aplay", "-v", "-D", "hw:0,0", "/tmp/s48.wav"], ["/bin/aplay", "-D", "hw:0,0", "/tmp/f48.wav"],
                 ["/bin/aplay", "-v", "/tmp/s441.wav"]):
        st, out, err = run(c, argv)
        print(f"--- {' '.join(argv)}: {st}\n{out}{err}")
        need(ok(st) and "Playing WAVE" in err, f"{' '.join(argv[1:])}: played", err)
    st, out, err = run(c, ["/bin/aplay", "-l"])
    print(f"--- aplay -l: {st}\n{out}{err}")
    need(ok(st) and "card 0: BitsOS [BitsOS], device 0: BitsOS PCM [BitsOS Mixer]" in out, "aplay -l lists card 0", out + err)
    st, out, err = run(c, ["/bin/speaker-test", "-D", "default", "-c", "2", "-l", "1", "-t", "sine", "-f", "440", "-P", "4"], 120000)
    print(f"--- speaker-test: {st}\n{out}{err}")
    need(ok(st) and "Rate set to 48000Hz" in out, "speaker-test: one loop on both channels", out + err)
    # After the sample-exact plays: the control elements (QEMU's hda-duplex senses no jack).
    st, out, err = run(c, ["/bin/alsa-hw", "jack"])
    need(ok(st) and out.strip() == "jack 0 0", "alsa-hw jack: Headphone Jack reads 0", out + err)
    st, out, err = run(c, ["/bin/alsa-hw", "master", "16384"])
    need(ok(st) and out.strip() == "master 0 16384", "alsa-hw master 16384: written", out + err)
    st, out, err = run(c, ["/bin/alsa-hw", "master", "40000"])
    need(not ok(st) and out.strip() == "master -22 40000", "alsa-hw master 40000: EINVAL (above 32768)", out + err)
    run(c, ["/bin/alsa-hw", "master", "32768"])
    st, out, err = run(c, ["/bin/alsa-hw", "state"])
    lines = out.splitlines()
    need(ok(st) and [l.split()[0] for l in lines] == ["jack", "master", "switch", "cvolume", "cswitch"]
         and "jack 0 0 0" in lines and "master 0 32768 32768" in lines and "switch 0 1 1" in lines,
         "alsa-hw state: the controls, read only", out + err)
    st, out, err = run(c, ["/bin/cat", "/proc/asound/cards"])
    need(ok(st) and "BitsOS Mixer" in out, "/proc/asound/cards", out + err)
    sys.exit(1 if fail else 0)


if __name__ == "__main__":
    main()
