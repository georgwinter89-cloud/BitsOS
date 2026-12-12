"""Runs a command in the root console shell of the scenario's own QEMU guest (MCP's `run` is always uid 1000): the
script goes to /tmp over MCP, its start is typed on the USB keyboard through QMP (qmp_type.py beside this file).
The console starts as the user since STB (wave 64): the first start's answer and Alt+Up with sudo's password come
first (host/tests/lib/sudo_console.py, the real path; nothing when root's shell already waits).

Used as a module: the caller passes its MCP `run(c, path, args, stdin=...)` -> (code, stdout, stderr)."""
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "lib"))
import sudo_console  # noqa: E402  (STB: the first start's answer and sudo, host/tests/lib)

calls = []


def as_root(run, c, qmp, serial_log, command, name):
    """`command` in the root shell; what it printed, its exit code last (`code=<n>`). `name` keeps the scenario's
    files in /tmp apart from another's."""
    # A file of its own per call: one root wrote last time cannot be removed by uid 1000 (/tmp is sticky), and its
    # old `code=` line would be read as this call's.
    calls.append(command)
    result = f"/tmp/{name}.{len(calls)}.out"
    script = f"( {command} ) > {result} 2>&1\necho code=$? >> {result}\n"
    code, out, errt = run(c, "/bin/sh", ["-c", f"/bin/busybox rm -f {result}; /bin/busybox cat > /tmp/{name}"], stdin=script)
    if code != 0:
        raise SystemExit(f"RED: the script for the root console is not in /tmp: {out}{errt}")
    qt = sudo_console.qmp_type_module()
    cmd = qt.connect(qmp)
    sudo_console.to_root_at(cmd, serial_log)
    qt.type_text(cmd, f"\nsh /tmp/{name}\n")
    end = time.time() + 60
    while True:
        code, out, errt = run(c, "/bin/busybox", ["cat", result])
        if "code=" in out:
            return out
        if time.time() > end:
            raise SystemExit(f"RED: the root console did not run the command: {out}{errt}")
        time.sleep(1)
