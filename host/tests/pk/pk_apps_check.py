#!/usr/bin/env python3
"""PK-0 on V2 through MCP (QEMU hostfwd) and the root console shell (MCP's keys): /apps on /data survives a reboot.

Usage: pk_apps_check.py <phase> <host port> <token> <serial log> <tar with pkg/>
Phases (one boot each; QEMU ends with the MCP reboot of phases 1, -no-reboot):
  data-1   /run/bitsos/apps-state says `data: stick data.img 64 MB`, /apps is a mount; the fixture package installs as
           root (typed into the console shell: MCP's run is uid 1000 and /data/apps is root's), its settings key is
           registered; version 2 installs over it (links and renames on the bound /apps); verify --store clean; reboot
  data-2   apps-state again; `bitspkg list` still shows 2 and 1, `verify --store` clean, `space` names the volume;
           settingsd keeps no package key across a boot, and the serial log shows init's `bitspkg register` giving
           it back (settingsd's `registered owner=bitspkg` after it listened, before register's `done`); then remove:
           no package, no store or trash entry, no data folder of the package left (B2; ctxd's own folder stays)
  tmpfs-1  without a data image: apps-state `tmpfs: no data volume (data_img_mb=0)`; installs; reboot
  tmpfs-2  the same line, the package is gone (expected: /apps was the initramfs tmpfs)
Exit status 0 = green."""
import base64
import http.client
import json
import os
import re
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "cp"))
from qmp_events import CEILING_S, QUIET_S, Waiting  # noqa: E402
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__import__("os").path.abspath(__file__)), "..", "lib"))
import sudo_console  # noqa: E402  (STB: the first start's answer and sudo, host/tests/lib)
import mcp_tls  # noqa: E402

PHASE, PORT, TOKEN, LOG, TAR = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4], sys.argv[5]
BP = "/bin/bitspkg"
W = "/tmp/pk0"
NAME = "appsdemo"
KEY = "app.appsdemo.note"
# Data folders of system services, not of packages: ctxd's one folder, made when the service starts
# (user/services/ctxd/DESIGN.md section 4, src/system.rs DATA); removing a package never touches it.
SERVICE_DIRS = {"/data/appdata/ctxd"}
next_id = 0


def need(cond, what, detail=""):
    if not cond:
        raise SystemExit(f"RED: {what}\n{str(detail)[:3000]}")
    print(f"ok   {what}", flush=True)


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
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "pk0", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"RED: no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(1)


def call(c, name, args=None):
    r = rpc(c, "tools/call", {"name": name, "arguments": args or {}})
    return r["isError"], "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")


def read(c, path):
    err, t = call(c, "read_file", {"path": path})
    if err:
        return None
    try:
        j = json.loads(t)
        return j["text"] if "text" in j else base64.b64decode(j.get("data", "")).decode("utf-8", "replace")
    except (ValueError, KeyError, TypeError):
        return t


def put(c, path, data):
    step = 96 * 1024
    for off in range(0, len(data), step):
        err, t = call(c, "write_file", {"path": path, "data": base64.b64encode(data[off:off + step]).decode(), "offset": off})
        if err:
            raise SystemExit(f"RED: write_file {path} at {off}: {t}")


def run(c, argv, timeout_ms=60000):
    """(exit status line, stdout, stderr) of a program run over MCP (uid 1000)."""
    err, t = call(c, "run", {"path": argv[0], "args": argv[1:], "timeout_ms": timeout_ms, "kill_after_ms": timeout_ms})
    if err or "\n--- stdout (" not in t:
        return None, t, t
    head, rest = t.split("\n--- stdout (", 1)
    out, errpart = rest.split("\n--- stderr (", 1)
    body = lambda part: part.split(") ---", 1)[1].removeprefix("\n")
    return head.splitlines()[0], body(out), body(errpart)


def ok(st):
    return bool(st) and st.endswith("exit 0")


def serial():
    with open(LOG, "rb") as f:
        return f.read().decode("utf-8", "replace")


# The lines the script's own `bitspkg list` over MCP leaves in the serial log: no progress of the guest's work.
PROBE = re.compile(r"ppid=0 path=/bin/bitspkg |proc run\.start |program=bitspkg code=|preload\.session exe=/bin/bitspkg ")


def guest_lines():
    """The serial log's lines but the script's own probes."""
    return [l for l in serial().splitlines() if not PROBE.search(l)]


class GuestWaiting(Waiting):
    """qmp_events.py's wait with only the guest's own lines as progress (W63 KR: the probes' lines kept a wait alive
    whose install never came)."""

    QUIET = "no new serial output but the probes'"

    def __init__(self):
        super().__init__(CEILING_S, QUIET_S, LOG)

    def measure(self):
        return len(guest_lines())


def wait_serial(pattern, what):
    # The waits on the guest end on progress (W63 KR: `as_root` waited 90 s of wall clock and was red under the
    # gate's load): red once the serial log has not grown for QUIET_S, qmp_events.py's bounds.
    w = Waiting(CEILING_S, QUIET_S, LOG)
    rx = re.compile(pattern, re.M)
    while w:
        m = rx.search(serial())
        if m:
            return m
        time.sleep(0.5)
    raise SystemExit(f"RED: {what}: no /{pattern}/ in the serial log before {w.why}\n" + "\n".join(serial().splitlines()[-30:]))


def apps_state(c, want, wait_s=180):
    end = time.time() + wait_s
    t = None
    while time.time() < end:
        t = read(c, "/run/bitsos/apps-state")
        if t is not None and not t.startswith("waiting"):
            break
        time.sleep(1)
    need(t == want + "\n", f"/run/bitsos/apps-state says {want!r}", repr(t))


def listed(c):
    st, out, err = run(c, [BP, "list"])
    need(ok(st), "bitspkg list runs", f"{st}\n{out}{err}")
    return out


def verify_clean(c, packages=1, versions=1):
    st, out, err = run(c, [BP, "verify", "--store"], 120000)
    need(ok(st) and out.startswith(f"verify: all good ({packages} packages, {versions} versions"),
         f"bitspkg verify --store is clean ({packages} packages, {versions} versions)", f"{st}\n{out}{err}")


def key_known(c):
    st, out, err = run(c, ["/bin/settingsd", "describe", KEY])
    return ok(st) and KEY in out, f"{st}\n{out}{err}"


ROOT_SHELL = False


def as_root(c, line, done, what):
    """Types `line` into the root console shell, then waits until `done(bitspkg list)` holds."""
    global ROOT_SHELL
    if not ROOT_SHELL:
        wait_serial(r"init: (started the console shell|first start: asking)", "the console shell")
        if PHASE.startswith("tmpfs"):
            # The full access was given at the keyboard in this boot: bitsinstall's dialog cleared the console and
            # leaves "Erlaubt.", and the question or prompt waiting under it is no longer on the screen. Enter brings
            # it back as it would for a person (an empty password is asked for again, the shell prints its prompt).
            err, t = call(c, "send_keys", {"text": "\n"})
            need(not err, "Enter after the dialog at the keyboard", t)
        # STB: the first start's answer, then root's console shell through Alt+Up and sudo (as before wave 64).
        sudo_console.to_root_mcp(lambda n, a: call(c, n, a)[1])
        ROOT_SHELL = True
    # MCP's keys, paced by the kernel as the password before them. QEMU's keys (a 40 ms hold each) came twice under
    # the host's load (W69 AP: "bitsppkg install  /tmp/pk0/pkg", the console's repeat while the guest stood still).
    err, t = call(c, "send_keys", {"text": line + "\n"})
    need(not err, f"the line {line!r} typed into root's console shell", t)
    w = GuestWaiting()
    while w and not done(listed(c)):
        time.sleep(2)
    t = listed(c)
    tail = "\n".join(guest_lines()[-30:])
    need(done(t), what, f"{t}(the wait ended: {w.why})\n--- serial tail ---\n{tail}" if w.why else t)


def install_as_root(c, pkg="pkg", version="1", previous="-"):
    if pkg == "pkg":
        run(c, ["/bin/busybox", "mkdir", "-p", W])
        put(c, W + "/pkg.tar", open(TAR, "rb").read())
        st, out, err = run(c, ["/bin/busybox", "tar", "-xf", W + "/pkg.tar", "-C", W])
        need(ok(st), "the fixture packages are unpacked on V2", f"{st}\n{out}{err}")
    want = re.compile(rf"^{NAME} current {version} previous {previous} id \d+$", re.M)
    as_root(c, f"bitspkg install {W}/{pkg}", lambda t: bool(want.search(t)), f"the fixture package {version} installed as root")
    # `list` shows the package once its version is linked; the hooks (settingsd's register) run after that, and
    # install prints its line when they are through (INT-W38: describe ran 7 ms before the register, red once).
    wait_serial(rf"installed: {NAME} {version} \(", f"bitspkg install {version} finished")


def register_at_boot():
    """Boot 2's serial log: settingsd listened, then got the package's key from init's register run."""
    log = serial()
    listening = log.find("settingsd listening socket=")
    got = log.find("settingsd registered owner=bitspkg keys=1", max(listening, 0))
    done = re.search(r"init: /bin/bitspkg register \(pid \d+\) done", log)
    need(listening >= 0 and got > listening and done and got < done.start(),
         "init's bitspkg register gave settingsd the package's key after it listened", "\n".join(l for l in log.splitlines() if "settingsd" in l or "register" in l)[-3000:])


def reboot(c):
    err, t = call(c, "reboot")
    need(not err, "MCP reboot answered", t)


def main():
    c = connect(300)
    if PHASE == "data-1":
        apps_state(c, "data: stick data.img 64 MB")
        st, out, err = run(c, ["/bin/busybox", "stat", "-c", "%d %n", "/", "/data", "/apps"])
        devs = dict(reversed(l.split(" ", 1)) for l in out.splitlines() if " " in l)
        need(ok(st) and devs.get("/apps") == devs.get("/data") and devs.get("/apps") != devs.get("/"),
             "/apps lies on the data volume (the bind of /data/apps), not on the initramfs", f"{st}\n{out}{err}")
        need("init: /apps: bound to /data/apps" in serial(), "init says it bound /apps")
        need(listed(c) == "", "no package yet", listed(c))
        install_as_root(c)
        known, why = key_known(c)
        need(known, f"the install registered {KEY}", why)
        install_as_root(c, "pkg2", "2", "1")
        verify_clean(c, 1, 2)
        reboot(c)
    elif PHASE == "data-2":
        apps_state(c, "data: stick data.img 64 MB")
        need(re.search(rf"^{NAME} current 2 previous 1 id \d+$", listed(c), re.M), "after the reboot bitspkg list still shows both versions", listed(c))
        verify_clean(c, 1, 2)
        st, out, err = run(c, [BP, "space"])
        need(ok(st) and "\nvolume data: stick data.img 64 MB\n" in out, "bitspkg space names the volume", f"{st}\n{out}{err}")
        wait_serial(r"init: /bin/bitspkg register \(pid \d+\) done", "init ran bitspkg register after settingsd came up")
        register_at_boot()
        known, why = key_known(c)
        need(known, f"settingsd knows {KEY} again after the boot", why)
        t = read(c, f"/apps/{NAME}/current/share/note.txt")
        need(t == "kept on /data v2\n", "the package's files read through /apps", repr(t))
        as_root(c, f"bitspkg remove {NAME}", lambda t: t == "", "the package removed as root")
        # list is empty as soon as the package is in the trash; the shell prints remove's line when it is through.
        wait_serial(rf"removed {NAME} \(", "bitspkg remove finished")
        st, out, err = run(c, ["/bin/busybox", "find", "/apps", "-mindepth", "1", "-not", "-name", ".lock", "-not", "-name", ".next-id"])
        need(ok(st) and set(out.split()) == {"/apps/.store", "/apps/.trash", "/apps/.pkgs"},
             "after remove /apps holds only the empty .store, .trash and .pkgs (PK-6d)", f"{st}\n{out}{err}")
        # B2 is about the removed package's data: /data/appdata keeps only its trash and the system services' own
        # folders (SERVICE_DIRS), and nothing named after the package.
        st, out, err = run(c, ["/bin/busybox", "find", "/data/appdata", "-mindepth", "1", "-maxdepth", "1"])
        left = set(out.split()) - {"/data/appdata/.trash"} - SERVICE_DIRS
        need(ok(st) and not left and not any(NAME in p for p in out.split()),
             f"after remove no data folder of {NAME} is left in /data/appdata (B2)", f"{st}\n{out}{err}")
        verify_clean(c, 0, 0)
    elif PHASE == "tmpfs-1":
        apps_state(c, "tmpfs: no data volume (data_img_mb=0)")
        install_as_root(c)
        reboot(c)
    elif PHASE == "tmpfs-2":
        apps_state(c, "tmpfs: no data volume (data_img_mb=0)")
        need(listed(c) == "", "without a data volume the package is gone after the reboot (expected)", listed(c))
    else:
        raise SystemExit(f"RED: unknown phase {PHASE}")


main()
