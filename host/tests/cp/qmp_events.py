#!/usr/bin/env python3
"""Collects QEMU QMP events until one condition holds (CP-5 power scenario helper).

usage: qmp_events.py SOCKET CEILING_S [--quiet S --serial LOG] [--until-shutdown] [--resets N --boots M] [--quit]
Prints every event as one JSON line. --until-shutdown stops at the first SHUTDOWN event. --resets N with
--serial LOG and --boots M stops once N RESET events came and LOG holds M 'kernel start' lines (the machine
came back); a RESET past the N wanted before that ends the wait too (the machine resets in a loop, printing
every boot, so the log never goes quiet). --quiet S ends the wait once LOG has not grown for S seconds (the
machine makes no progress any more, as `xtask qemu --quiet`); CEILING_S only guards against a machine that keeps
printing forever. --quit ends
QEMU afterwards (if it still runs). Exit 0 when the condition held, 1 when the wait ended without it.

xtask may restart QEMU (its boot retries when OVMF stalls): the new instance opens the same socket path, so a
closed connection is followed by a new one until the timeout.
"""
import json
import os
import socket
import sys
import time

# The scenarios' bounds, as host/tests/lib-wait.bash holds them for the shell: xtask ktest.rs's QUIET_S and
# DEFAULT_TIMEOUT_S (its test holds both files equal to them).
QUIET_S = 180
CEILING_S = 3600


class Waiting:
    """Whether the wait goes on: before the ceiling, and (with a quiet bound) while the serial log still grows."""

    # What stood still when the quiet bound ends the wait (`why`), beside `measure`.
    QUIET = "no new serial output"

    def __init__(self, ceiling_s, quiet_s, serial):
        self.end = time.time() + ceiling_s
        self.quiet_s, self.serial = quiet_s, serial
        self.size, self.grew = -1, time.time()
        self.why = None

    def measure(self):
        """The progress: the serial log's size (pk_apps_check.py counts only the guest's own lines)."""
        return os.path.getsize(self.serial) if os.path.exists(self.serial) else 0

    def __bool__(self):
        now = time.time()
        if now >= self.end:
            self.why = "the ceiling"
            return False
        if self.quiet_s is None:
            return True
        size = self.measure()
        if size != self.size:
            self.size, self.grew = size, now
        elif now - self.grew >= self.quiet_s:
            self.why = f"{self.QUIET} for {self.quiet_s:g} s"
            return False
        return True


class Qmp:
    """One QMP connection with its own line buffer (a makefile() object may lose data after a timeout)."""

    def __init__(self, path, waiting):
        self.s = None
        self.buf = b""
        while waiting:
            if os.path.exists(path):
                s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                try:
                    s.connect(path)
                    s.settimeout(0.5)
                    self.s = s
                    self.send({"execute": "qmp_capabilities"})
                    return
                except OSError:
                    s.close()
                    self.s = None
            time.sleep(0.2)

    def send(self, obj):
        self.s.sendall((json.dumps(obj) + "\n").encode())

    def lines(self):
        """Complete lines received so far; [] after a quiet 0.5 s; EOFError when the connection closed."""
        try:
            chunk = self.s.recv(65536)
        except (socket.timeout, TimeoutError):
            return []
        except OSError:
            raise EOFError
        if not chunk:
            raise EOFError
        self.buf += chunk
        *done, self.buf = self.buf.split(b"\n")
        return [d for d in done if d.strip()]

    def close(self):
        if self.s:
            self.s.close()


def main():
    a = sys.argv[1:]
    if len(a) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    path, timeout = a[0], float(a[1])
    opt = a[2:]
    until_shutdown = "--until-shutdown" in opt
    quit_after = "--quit" in opt

    def val(name, default=None):
        return opt[opt.index(name) + 1] if name in opt else default

    resets = int(val("--resets", "0"))
    serial = val("--serial")
    boots = int(val("--boots", "0"))
    quiet = val("--quiet")
    if quiet is not None and not serial:
        print("qmp: --quiet needs --serial LOG", file=sys.stderr)
        return 2
    waiting = Waiting(timeout, None if quiet is None else float(quiet), serial)
    q = Qmp(path, waiting)
    if not q.s:
        print(f"qmp: no socket (the wait ended at {waiting.why})", file=sys.stderr)
        return 1
    seen_resets = 0
    ok = False
    while not ok and waiting:
        try:
            got = q.lines()
        except EOFError:
            q.close()
            print("qmp: connection closed; waiting for a new QEMU on the same socket", flush=True)
            time.sleep(1)
            q = Qmp(path, waiting)
            if not q.s:
                break
            continue
        for line in got:
            try:
                msg = json.loads(line)
            except ValueError:
                continue
            if "event" in msg:
                print(json.dumps(msg), flush=True)
                if msg["event"] == "SHUTDOWN" and until_shutdown:
                    ok = True
                if msg["event"] == "RESET":
                    seen_resets += 1
        if resets and seen_resets >= resets and serial and os.path.exists(serial):
            with open(serial, "rb") as fh:
                n = fh.read().count(b"kernel start")
            if n >= boots:
                ok = True
        if resets and not ok and seen_resets > resets:
            waiting.why = f"reset {seen_resets} (wanted {resets} before {boots} 'kernel start' lines)"
            break
    if not ok:
        print(f"qmp: the wait ended at {waiting.why}", flush=True)
    if q.s and not ok:
        # Say where the machine is (running, paused after a shutdown, ...) for the log.
        try:
            q.send({"execute": "query-status"})
            t_end = time.time() + 2
            while time.time() < t_end:
                for line in q.lines():
                    if b"return" in line:
                        print("status: " + line.decode(errors="replace"), flush=True)
                        t_end = 0
        except (EOFError, OSError):
            pass
    if quit_after and q.s:
        try:
            q.send({"execute": "quit"})
            time.sleep(0.5)
        except OSError:
            pass
    q.close()
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
