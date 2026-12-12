#!/usr/bin/env python3
"""Step 57c without a machine (30-list.sh): the real plan/spec/windows-programme.md read by wl_list.py, each rule of
the list refused on a broken copy, the fixtures' formats, and wl_check.py's verdicts against a stand-in for the
Mini-PC's MCP (host/tests/minipc/selftest.py's server and answers): a wrong exit code, a missing output line, a file
too short, a missing installer, a crash word, a window that never comes, one that stays after its close, a window
process of another user, a call stuck past its bound, a RED of bits_ctl midway, and a program Georg has not said
yes to; a stale fixture cleared before the program runs, the check's folders cleared after it, no machine address
in results.txt, and a window list whose title or app id tries to pass for other fields. The real Mini-PC path is not run here.

Usage: wl_selftest.py <scratch dir>"""
import base64
import contextlib
import io
import json
import os
import re
import struct
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "..", "minipc"))
import bits_ctl  # noqa: E402
import wl_check  # noqa: E402
import wl_fixtures  # noqa: E402
import wl_list  # noqa: E402
from selftest import TOKEN, answer, serve  # noqa: E402  (host/tests/minipc/selftest.py)

SETUP = "/data/home/1000/wl/setup"
SAMPLE = r"""# Probe

## Was die Programme von Wine brauchen

| Wort in der Liste | Was es heißt | Was heute auf BitsOS fehlt |
|---|---|---|
| nichts Besonderes | Wine allein | nichts |
| .NET (Mono), neues .NET, HTML-Anzeige (Gecko) | Laufzeiten | kommt mit 57b |
| DirectX 9, DirectX 11, DirectX 12, Vulkan, Netz mit TLS | anderes | fehlt |
| OpenGL | offene Grafik | Wine findet OpenGL nicht |

## Überblick

| Id | Programm | Gruppe | Braucht von Wine |
|---|---|---|---|
| `packer` | Packer | Werkzeuge | nichts Besonderes |
| `maler` | Maler | Grafik | OpenGL |

## Werkzeuge

### packer — Packer
- Was es ist: packt
- Seite des Herstellers: https://www.packer.example.org/download
- Domain des Herstellers: packer.example.org, github.com/packer
- Datei liegt auf: github.com/packer
- Seite geprüft: ja, 1.12.2026
- Lizenz: quelloffen (MIT)
- Installer: exe
- Prüfsumme des Herstellers: nein
- Braucht von Wine: nichts Besonderes
- Chance: unbekannt
- Prüfung: packt die Textdatei
- Ablauf: `still=/S | prog=C:\Program Files\Packer\pack.exe | art=konsole | datei=txt | args=a {aus}\probe.pk {ein} | exit=0 | ergebnis=probe.pk>=32 | fenster=- | ausgabe=Ok`
- Download erlaubt: ja

## Grafik

### maler — Maler
- Was es ist: malt
- Seite des Herstellers: https://maler.example.net/
- Domain des Herstellers: maler.example.net
- Datei liegt auf: dl.maler.example.net
- Seite geprüft: nein: die Seite wies ab
- Lizenz: freeware
- Installer: zip
- Prüfsumme des Herstellers: ja
- Braucht von Wine: OpenGL
- Chance: Gold
- Prüfung: nur Start und Schließen
- Ablauf: `still=- | prog={ordner}\maler.exe | art=fenster | datei=png | args={ein} | exit=0 | ergebnis=- | fenster=Maler.exe | ausgabe=-`
- Download erlaubt: ja
"""
# Each rule of the list: (a change to SAMPLE, the words of its refusal).
BROKEN = [
    (("### maler — Maler", "### packer — Maler"), "ids twice"),
    (("Datei liegt auf: github.com/packer", "Datei liegt auf: www.softpedia.com"), "download portal"),
    (("https://www.packer.example.org/download", "http://www.packer.example.org/download"), "want an https page"),
    (("https://www.packer.example.org/download", "https://www.other.example.com/packer"), "maker's domain"),
    (("Datei liegt auf: github.com/packer", "Datei liegt auf: github.com/someone"), "want a host of the maker's domains"),
    (("Lizenz: quelloffen (MIT)", "Lizenz: kostenlos"), "Lizenz: starts with"),
    (("- Installer: exe", "- Installer: 7z"), "Installer: '7z'"),
    (("- Chance: unbekannt", "- Chance: gut"), "Chance: 'gut'"),
    (("- Download erlaubt: ja\n\n## Grafik", "- Download erlaubt: vielleicht\n\n## Grafik"), "Download erlaubt: 'vielleicht'"),
    (("- Braucht von Wine: nichts Besonderes", "- Braucht von Wine: Zauberei"), "Braucht von Wine: want words"),
    ((" | ausgabe=Ok", ""), "missing ausgabe"),
    (("still=- | prog={ordner}", "still=/S | prog={ordner}"), "still=- exactly for a zip"),
    (("args=a {aus}\\probe.pk {ein}", "args=a {ordner}\\probe.pk {ein}"), "only for a zip"),
    (("ergebnis=- | fenster=Maler.exe", "ergebnis=bild.png | fenster=Maler.exe"), "ergebnis=<name>"),
    (("| `maler` | Maler | Grafik | OpenGL |", "| `maler` | Maler | Grafik | nichts Besonderes |"), "overview does not match"),
    (("- Prüfung: packt die Textdatei\n", ""), "Prüfung: missing"),
    (("## Grafik\n", "## Hinweise\n\n### x — Y\n\n## Grafik\n"), "outside the groups"),
    (("art=fenster | datei=png | args={ein}", "art=fenster | datei=png | args=-"), "a datei other than keine"),
    (("datei=txt | args=a {aus}\\probe.pk {ein} | exit=0 | ergebnis=probe.pk>=32", "datei=keine | args=- | exit=0 | ergebnis=-"), "gets its work through args"),
    (("fenster=Maler.exe", "fenster=-"), "exactly for art=fenster"),
    (("exit=0 | ergebnis=probe.pk", "exit=null | ergebnis=probe.pk"), "no exit code"),
    (("prog=C:\\Program Files\\Packer\\pack.exe", "prog=/usr/bin/pack"), "a C:\\ path"),
    (("- Lizenz: freeware\n", "- Lizenz: freeware\n- Lizenz: frei\n"), "Lizenz twice"),
    (("| OpenGL | offene Grafik | Wine findet OpenGL nicht |\n", ""), "want each of"),
    (("| nichts Besonderes | Wine allein |", "| nichts Besonderes, OpenGL | Wine allein |"), "'OpenGL' twice"),
]


def check(cond, what, detail=""):
    if not cond:
        raise SystemExit(f"RED: {what}\n{detail}")
    print(f"ok: {what}", flush=True)


def real_list():
    progs, _ = wl_list.read()
    check(len(progs) >= 30, f"the real list reads: {len(progs)} programs in {len({p['group'] for p in progs})} groups")
    check({p["group"] for p in progs} == set(wl_list.GROUPS), "every group has programs")
    kinds = set(wl_fixtures.ON_STICK) | set(wl_fixtures.WRITTEN)
    check(kinds == set(wl_list.KINDS) - {"keine"}, "every kind of datei has a fixture", kinds)
    used = {p["steps"]["datei"] for p in progs} - {"keine"}
    check(used <= kinds, "every program's datei is one the checker can write", used - kinds)


def rules():
    progs, _ = wl_list.parse(SAMPLE)
    check([p["id"] for p in progs] == ["packer", "maler"] and progs[0]["steps"]["argv"] == ["a", "{aus}\\probe.pk", "{ein}"], "the sample list reads")
    check(wl_list.result_name(progs[0]["steps"]) == ("probe.pk", 32) and wl_list.result_name(progs[1]["steps"]) is None, "ergebnis: name and least bytes")
    check(progs[0]["held"] == [] and progs[1]["held"] == [("OpenGL", "Wine findet OpenGL nicht")], "what holds a program back comes from the spec's needs table", [p["held"] for p in progs])
    for (old, new), why in BROKEN:
        assert old in SAMPLE, old
        try:
            wl_list.parse(SAMPLE.replace(old, new, 1))
            check(False, f"the list with {new!r} is refused")
        except wl_list.ListError as e:
            check(why in str(e), f"refused: {why}", str(e))


def fixtures():
    w = wl_fixtures.wav()
    check(w[:4] == b"RIFF" and struct.unpack("<I", w[4:8])[0] == len(w) - 8 and w[8:16] == b"WAVEfmt ", "the wav's lengths add up")
    p = wl_fixtures.pdf()
    start = int(p.rsplit(b"startxref\n", 1)[1].split(b"\n")[0])
    check(p.startswith(b"%PDF-1.4") and p[start:start + 4] == b"xref" and p.endswith(b"%%EOF\n"), "the pdf's cross-reference offset points at its table")
    offs = [int(l[:10]) for l in p[start:].split(b"\n")[3:8]]
    check(all(p[o:].startswith(b"%d 0 obj" % (n + 1)) for n, o in enumerate(offs)), "each object's offset points at it")


class Machine:
    """The Mini-PC as wl_check.py sees it. The switches make it misbehave."""

    def __init__(self, **switches):
        # A wav of an earlier run still in ein/: the fixture clears it.
        self.files = {"/etc/os-release": 60, "/boot/BITSOS2/bin/brave.png": 5000, f"{SETUP}/packer.exe": 1000, f"{SETUP}/maler.zip": 1000,
                      f"{wl_check.BASE}/ein/probe.wav": 16044}
        self.exit, self.out_size, self.say, self.stderr, self.uid = 0, 64, "Everything is Ok\n", "", "1000"
        self.no_window = self.stays = self.check_hangs = self.odd_line = False
        self.ein_at_start = None
        self.calls, self.shown, self.ended = [], False, False
        self.__dict__.update(switches)

    def tool(self, name, a):
        self.calls.append((name, a))
        if name == "run":
            return self.run([a["path"], *a.get("args", [])], a)
        if name == "output":
            if not self.ended:
                return False, "call 7 run: running after 3 s\nwine: starting maler.exe\n"
            return False, "call 7 run: finished after 4 s\nlate progress\n" + answer(self.exit, "", self.stderr)
        if name == "stat":
            return (False, json.dumps({"size": self.files[a["path"]]})) if a["path"] in self.files else (True, f"stat {a['path']}: no such file")
        if name == "stop":
            return False, "call 7 run: stopped after 9 s\n" + answer(None, signal=9)
        raise ValueError(f"no such tool in the stand-in: {name}")

    def run(self, argv, a):
        if argv[:2] in (["id", "-u"], ["id", "-G"]):
            return False, answer(0, "1000\n")
        if argv == ["cat", "/run/bitsos/data-state"]:
            return False, answer(0, "mounted pool rw\n")
        if argv[:2] == ["/bin/sh", "-c"]:
            return False, self.shell(argv[2], argv[4:], a)
        if argv[:2] == ["/bin/sh", bits_ctl.WINE]:
            return self.wine(argv[2:])
        if argv[:2] == [bits_ctl.BITSCOMP, "ctl"]:
            return False, self.ctl(argv[2:])
        if argv[0] == "/bin/cat" and argv[1] == "/proc/41/status":
            return False, answer(0, f"Name:\tmaler.exe\nUid:\t{self.uid}\t{self.uid}\t{self.uid}\t{self.uid}\n")
        raise ValueError(f"the stand-in does not know {argv}")

    def shell(self, script, pos, a):
        if script.startswith("rm -rf "):
            gone = [re.sub(r"\$(\d)", lambda m: pos[int(m.group(1)) - 1], w) for w in re.findall(r'"([^"]+)"', script.split(" && ")[0])]
            self.files = {f: n for f, n in self.files.items() if not any(f == g or f.startswith(g + "/") for g in gone)}
        if 'cat > "$2"' in script:
            self.files[pos[1]] = len(base64.b64decode(a["stdin_b64"]))
        elif 'cp "$2" "$3"' in script:
            self.files[pos[2]] = self.files[pos[1]]
        return answer(0)

    def wine(self, rest):
        if rest == ["--check"] and self.check_hangs:
            return True, "Still running: run (call 7) did not return before its deadline passed.\n--- progress so far ---\n"
        if rest == ["--check"]:
            return False, answer(0, "wine: tree /boot/BITSOS2/wine: ok\nwine: windows folder: /data/windows (data volume; C: = /data/windows/drive_c)\n")
        if rest[0] == "msiexec" or rest[0].startswith(SETUP):
            return False, answer(0)
        if rest[0] == "--console":
            self.ein_at_start = sorted(f for f in self.files if f.startswith(f"{wl_check.BASE}/ein/"))
            self.files[f"{wl_check.BASE}/aus/probe.pk"] = self.out_size
            return False, answer(self.exit, self.say, self.stderr)
        self.pending = not self.no_window
        return True, "Still running: run (call 7) did not return before its deadline passed. output {\"call\":7} shows its progress\n--- progress so far ---\nwine: starting\n"

    def ctl(self, words):
        if words == ["list"]:
            self.shown = self.shown or getattr(self, "pending", False)
            lines = ['tile=0 page=0/1 visible=true focused=false frame=0,0 10x10 id=3 app_id=foot title="foot" pid=9 hung=false ws=1']
            if self.shown:
                lines.append('tile=1 page=0/1 visible=true focused=true frame=0,0 800x600 id=12 app_id=maler.exe title="Maler" pid=41 hung=false ws=1')
            if self.shown and self.odd_line:
                lines.append('tile=2 id=13 app_id=maler.exe without its title and pid')
            return answer(0, "\n".join(lines) + "\n")
        if words == ["close", "12"] and not self.stays:
            self.shown, self.pending, self.ended = False, False, True
        return answer(0, "ok\n")

    def used(self, tool):
        return [a for n, a in self.calls if n == tool]


def run_check(machine, scratch, prog, allowed="ja"):
    """wl_check.py's main against `machine` -> (exit code or exit text, what it printed)."""
    wl_check.LIST = os.path.join(scratch, "list.md")
    with open(wl_check.LIST, "w", encoding="utf-8") as f:
        f.write(SAMPLE.replace("- Download erlaubt: ja", f"- Download erlaubt: {allowed}"))
    srv = serve(machine)
    installer = f"{SETUP}/{prog}.{'exe' if prog == 'packer' else 'zip'}"
    printed, code = io.StringIO(), None
    try:
        with contextlib.redirect_stdout(printed):
            code = wl_check.main([f"127.0.0.1:{srv.server_address[1]}", prog, "--installer", installer])
    except SystemExit as e:
        code = str(e.code)
    finally:
        srv.shutdown()
    return code, printed.getvalue()


def verdicts(scratch):
    wl_check.RESULTS = os.path.join(scratch, "results.txt")
    wl_check.CHECK_S = wl_check.PROGRAM_S = wl_check.CLOSE_S = 0.2
    wl_check.WINDOW_POLL_S = bits_ctl.POLL_S = 0.01
    m = Machine()
    code, text = run_check(m, scratch, "packer")
    check(code == 0 and "summary: 0 failed" in text, "a console program green on a machine that answers as it should", text)
    runs = [" ".join(a.get("args", [])) for a in m.used("run")]
    check(any(r == f"{bits_ctl.WINE} {SETUP}/packer.exe /S" for r in runs), "the installer ran with its silent switch", runs)
    check(any(r.startswith(f"{bits_ctl.WINE} --console C:\\Program Files\\Packer\\pack.exe a D:\\home\\1000\\wl\\aus\\probe.pk D:\\home\\1000\\wl\\ein\\probe.txt") for r in runs), "the program got its work with the folders filled in", runs)
    with open(wl_check.RESULTS) as f:
        lines = f.read().splitlines()
    check(" packer green wine: tree " in lines[-1] and "127.0.0.1" not in lines[-1], "results.txt got the run's line, without the machine's address", lines[-1])
    check(m.ein_at_start == [f"{wl_check.BASE}/ein/probe.txt"], "the program found only its own fixture in ein/ (an earlier run's file cleared)", m.ein_at_start)
    left = [f for f in m.files if f.startswith(f"{wl_check.BASE}/") and not f.startswith(SETUP + "/")]
    check(not left, "the check's folders on /data are cleared after the run", left)
    for why, switches, words in [
        ("a wrong exit code", {"exit": 2}, "ended: exit 2, want exit 0"),
        ("a missing output line", {"say": "nothing\n"}, "FAIL its output holds 'Ok'"),
        ("an output file too short", {"out_size": 10}, "FAIL the program wrote probe.pk (10 bytes, at least 32)"),
        ("a crash word", {"stderr": "mkdir: Permission denied\n"}, "FAIL its output shows no crash"),
    ]:
        code, text = run_check(Machine(**switches), scratch, "packer")
        check(code == 1 and words in text, f"red for {why}", text)
    m = Machine()
    del m.files[f"{SETUP}/packer.exe"]
    code, text = run_check(m, scratch, "packer")
    check(code == 1 and "FAIL the installer" in text and not [r for r in m.used("run") if "--console" in r.get("args", [])], "red for a missing installer, and the program is not started", text)

    m = Machine()
    code, text = run_check(m, scratch, "maler")
    check(code == 0 and "summary: 0 failed" in text, "a window program green: found, closed, ended", text)
    check(["close", "12"] in [a["args"][1:] for a in m.used("run") if a["path"] == bits_ctl.BITSCOMP] and not m.used("stop"), "it was closed by its close request, nothing killed")
    code, text = run_check(m := Machine(no_window=True), scratch, "maler")
    check(code == 1 and "FAIL a window with app id Maler.exe" in text and m.used("stop"), "red for a window that never comes, and the program is ended", text)
    code, text = run_check(m := Machine(stays=True), scratch, "maler")
    check(code == 1 and "FAIL the window is gone" in text and m.used("stop"), "red for a window that stays after its close, and the program is ended", text)
    code, text = run_check(Machine(uid="0"), scratch, "maler")
    check(code == 1 and "FAIL the window's process runs as uid 1000 (Uid 0)" in text, "red for a window process of another user", text)
    m = Machine(check_hangs=True)
    code, text = run_check(m, scratch, "packer")
    check(code == 1 and "FAIL every call on the machine ended within its bound" in text and m.used("stop"), "red for a call stuck past its bound, and it is stopped", text)
    check("cleared" in text and "results.txt: " in text, "a stuck run still clears its folders and writes its line", text)
    m = Machine(odd_line=True)
    code, text = run_check(m, scratch, "maler")
    check(code == 1 and "FAIL the check ran to its end" in text and "another shape" in text and m.used("stop"), "red for a RED of bits_ctl midway, and the program is stopped", text)
    left = [f for f in m.files if f.startswith(f"{wl_check.BASE}/") and not f.startswith(SETUP + "/")]
    check(not left and "results.txt: " in text and " maler red " in text, "a run ended by a RED still clears its folders and writes its line", text)
    m = Machine()
    code, text = run_check(m, scratch, "packer", allowed="offen")
    check(isinstance(code, str) and "Georg has not said yes" in code and not m.calls, "a program without Georg's yes is refused before the machine is asked", text)


def answers():
    st, v = bits_ctl.answer("run", True, "Still running: run (call 4) did not return before its deadline passed.\n--- progress so far ---\nabc\n")
    check((st, v) == ("running", (4, "abc\n")), "run's Still running answer (an error) gives the call and the progress", v)
    st, v = bits_ctl.answer("output", False, "call 4 run: running after 9 s\ndef\n")
    check((st, v) == ("running", (4, "def\n")), "output while running gives the new progress", v)
    st, v = bits_ctl.answer("output", False, "call 4 run: finished after 9 s\nghi\n" + answer(3, "jkl\n", "err\n"))
    check((st, v) == ("ended", ("exit 3", "ghi\njkl\n", "err\n")), "output once ended gives run's own answer after its progress", v)
    hostile = ('tile=1 page=0/1 visible=true focused=true frame=0,0 8x8 id=12 app_id=x id=99 title="a\\" id=7 app_id=foo '
               'pid=3" pid=41 hung=false ws=1')
    w = bits_ctl.window_list(hostile + "\nend\n")
    check([(x["id"], x["app_id"], x["pid"], x["title"]) for x in w] == [("12", "x id=99", "41", '"a\\" id=7 app_id=foo pid=3"')],
          "a window's title and app id cannot pass for its id, app id or pid", w)
    try:
        bits_ctl.window_list("id=3 app_id=foot title=foot pid=9\n")
        check(False, "a window line of another shape is RED")
    except SystemExit as e:
        check("another shape" in str(e), "a window line of another shape is RED", str(e))
    try:
        bits_ctl.answer("run", True, "path not found")
        check(False, "a refused run is RED")
    except SystemExit as e:
        check("RED: MCP run: path not found" in str(e), "a refused run is RED", str(e))


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    scratch = sys.argv[1]
    os.makedirs(scratch, exist_ok=True)
    os.environ["BITSOS_TOKEN"] = TOKEN
    real_list()
    rules()
    fixtures()
    answers()
    verdicts(scratch)
    print("GREEN: the Windows programs' list and its checker against the stand-in", flush=True)


if __name__ == "__main__":
    main()
