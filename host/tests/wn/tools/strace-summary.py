#!/usr/bin/env python3
"""WN-0: one reference file from `strace -f -ttt -s 200` recordings of Wine on the build host.

usage: strace-summary.py TITLE TRACE... > ref.txt
Sections (the "## syscalls by count" table is the one host/tests/br/tools/check-registered.py reads):
  ## syscalls by count          every syscall name and how often it was called
  ## failed calls               syscall and errno with a count (ENOSYS, ENOTTY, ... are what V2 must answer alike)
  ## ioctls by count            the request as strace names it
  ## /proc, /sys, /dev, /etc and /run paths   each path opened or stat'ed there (numbers folded to N) and its result
"""
import collections
import re
import sys

CALL = re.compile(r"^\d+ +[\d.]+ +([a-z_0-9]+)\((.*)$")
RESUMED = re.compile(r"^\d+ +[\d.]+ +<\.\.\. ([a-z_0-9]+) resumed>(.*)$")
RESULT = re.compile(r"\) += (-?\d+|0x[0-9a-f]+|\?)(?: ([A-Z][A-Z0-9_]+))?")
IOCTL = re.compile(r"\d+, ([A-Z][A-Z0-9_]*|_IOC\([^)]*\)|0x[0-9a-f]+)")
PATH = re.compile(r'"(/(?:proc|sys|dev|etc|run)/[^"]*)"')
PATH_CALLS = {"openat", "open", "newfstatat", "stat", "lstat", "statx", "access", "faccessat", "faccessat2",
              "readlink", "readlinkat", "statfs", "execve", "opendir"}


def fold(p):
    p = re.sub(r"/proc/\d+", "/proc/N", p)
    p = re.sub(r"/task/\d+", "/task/N", p)
    p = re.sub(r"/fd/\d+", "/fd/N", p)
    p = re.sub(r"(cpu|index|node|card|ttyS|ttyUSB|ttyACM|lp|event|hidraw|js)\d+", r"\1N", p)
    p = re.sub(r"server-[0-9a-f]+-[0-9a-f]+", "server-DEV-INO", p)
    p = re.sub(r"/\.wine-\d+", "/.wine-UID", p)
    p = re.sub(r"/etc/cups/ppd/[^/]+", "/etc/cups/ppd/PRINTER", p)
    # The build host's own devices, named by kind only.
    p = re.sub(r"/run/udev/data/[^/]+", "/run/udev/data/ID", p)
    p = re.sub(r"/sys/bus/usb/devices/[^/]+", "/sys/bus/usb/devices/DEV", p)
    p = re.sub(r"/dev/(?:nvme\w+|sd[a-z]+\d*|zram\d+)", "/dev/BLOCK", p)
    p = re.sub(r"[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7]", "PCI", p)
    p = re.sub(r"(input|usb|hidraw|host)\d+", r"\1N", p)
    return p


def main():
    title, traces = sys.argv[1], sys.argv[2:]
    calls, fails, ioctls = collections.Counter(), collections.Counter(), collections.Counter()
    paths = collections.defaultdict(collections.Counter)
    pending = {}
    for t in traces:
        with open(t, errors="replace") as f:
            for line in f:
                pid = line.split(" ", 1)[0]
                m = CALL.match(line)
                if m:
                    name, rest = m.groups()
                    calls[name] += 1
                    if name == "ioctl":
                        q = IOCTL.match(rest)
                        ioctls[q.group(1) if q else "?"] += 1
                    if rest.endswith("<unfinished ...>\n"):
                        pending[pid] = (name, rest)
                        continue
                else:
                    m = RESUMED.match(line)
                    if not m:
                        continue
                    name, tail = m.groups()
                    rest = pending.pop(pid, (name, ""))[1].replace("<unfinished ...>\n", "") + tail
                r = RESULT.search(rest)
                ret, err = (r.group(1), r.group(2)) if r else ("?", None)
                if err and ret == "-1":
                    fails[f"{name} {err}"] += 1
                if name in PATH_CALLS:
                    for p in PATH.findall(rest):
                        paths[fold(p)][err or "ok"] += 1
    print(f"# {title}")
    print("# made by host/tests/wn/tools/strace-summary.py from: " + " ".join(t.rsplit("/", 1)[-1] for t in traces))
    print("\n## syscalls by count")
    for n, c in calls.most_common():
        print(f"{c:7d}  {n}")
    print("\n## failed calls")
    for n, c in sorted(fails.items(), key=lambda kv: (-kv[1], kv[0])):
        print(f"{c:7d}  {n}")
    print("\n## ioctls by count")
    for n, c in ioctls.most_common():
        print(f"{c:7d}  {n}")
    print("\n## /proc, /sys, /dev, /etc and /run paths")
    for p in sorted(paths):
        print(f"  {p}  " + " ".join(f"{k}:{v}" for k, v in sorted(paths[p].items())))


if __name__ == "__main__":
    main()
