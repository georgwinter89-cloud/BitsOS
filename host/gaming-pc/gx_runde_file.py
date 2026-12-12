"""The round file of the RX 9070 XT's first desktop round as gx-runde-eval.py reads it: the desk's MCP answers, each
under the line `=== <tool> <json arguments> ===`, the `log` tool's journal lines (`#<seq> [time] L subsystem name
fields | message`), and Georg's words (`=== georg {} ===`, lines `<row key>: <what he saw>`). The view
`gpu_round view=protocol` is the start at boot in the measurement protocol's form: it is read by the
measurement's own parser (gx_messung_proto.Proto)."""

import json
import os
import re
import tempfile

from gx_messung_proto import Proto

FORMAT = "1"
HEAD = re.compile(r"^=== (\S+) (\{.*\}) ===$")
LOG = re.compile(r"^#(\d+) \[\s*([\d.]+)\] (\w) (\S+) (\S+)(?: (.*))?$")


class Section:
    def __init__(self, n, tool, args):
        self.n, self.tool, self.args = n, tool, args
        self.lines = []  # (line no, text)

    def has(self, pat):
        rx = re.compile(pat)
        return [(n, t) for n, t in self.lines if rx.search(t)]

    def tagged(self, tag):
        """The text of the lines under `tag: `."""
        p = tag + ": "
        return [(n, t[len(p):]) for n, t in self.lines if t.startswith(p)]


class Event:
    def __init__(self, n, m):
        self.n, self.seq, self.time, self.level, self.subsystem, self.name = n, int(m.group(1)), float(m.group(2)), m.group(3), m.group(4), m.group(5)
        rest = m.group(6) or ""
        if rest.startswith("| "):
            fields, self.message = "", rest[2:]
        else:
            fields, _, self.message = rest.partition(" | ")
        self.fields = dict(x.split("=", 1) for x in fields.split(" ") if "=" in x)


class Round:
    def __init__(self, path):
        self.path = path
        with open(path, encoding="utf-8", errors="replace") as f:
            self.raw = f.read().split("\n")
        self.format = None
        self.sections = []
        self.events = []
        self.georg = {}
        cur = None
        for i, line in enumerate(self.raw, 1):
            if i == 1:
                m = re.match(r"^RUNDE format=(\S+)$", line)
                self.format = m.group(1) if m else None
                continue
            m = HEAD.match(line)
            if m:
                try:
                    args = json.loads(m.group(2))
                except ValueError:
                    args = {"unreadable": m.group(2)}
                cur = Section(i, m.group(1), args)
                self.sections.append(cur)
                continue
            if cur is None or not line:
                continue
            cur.lines.append((i, line))
            if cur.tool == "log":
                e = LOG.match(line)
                if e:
                    self.events.append(Event(i, e))
            elif cur.tool == "georg":
                k, _, v = line.partition(": ")
                self.georg[k.strip()] = (i, v.strip())

    def view(self, name, stage=None):
        for s in self.sections:
            if s.tool == "gpu_round" and s.args.get("view", "start") == name and s.args.get("stage") == stage:
                return s
        return None

    def answer(self, tool):
        for s in self.sections:
            if s.tool == tool:
                return s
        return None

    def event(self, name):
        return [e for e in self.events if e.name == name]

    def proto(self):
        """The protocol view as the measurement's parser reads it (read once), or None."""
        if not hasattr(self, "_proto"):
            self._proto = self._read_proto()
        return self._proto

    def _read_proto(self):
        v = self.view("protocol")
        if v is None:
            return None
        fd, tmp = tempfile.mkstemp(prefix="gx-runde-", suffix=".txt")
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                f.write("\n".join(t for _, t in v.lines) + "\n")
            p = Proto(tmp)
        finally:
            os.unlink(tmp)
        # The protocol's own line numbers are the view's; the round file's are what the desk reads.
        p.offset = v.lines[0][0] - 1 if v.lines else 0
        return p
