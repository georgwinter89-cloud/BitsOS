#!/usr/bin/env python3
"""Step 57c: the reader of plan/spec/windows-programme.md, the one place the list of Windows programs lives (its
results go to results.txt beside this file, never into the spec). Each program is a `### <id> — <name>` block under
one of the group headings, with `- <Feld>: <Wert>` lines in fixed German keys; the `Ablauf` line is the checker's
part (`key=value | ...` in backticks). read() refuses a list that breaks a rule of the spec's section "Regeln der
Liste" with one line naming the program and the field.

Usage: wl_list.py [FILE]   (default: the repository's plan/spec/windows-programme.md; prints one line per program)"""
import os
import re
import sys
from urllib.parse import urlsplit

HERE = os.path.dirname(os.path.abspath(__file__))
LIST = os.path.normpath(os.path.join(HERE, "..", "..", "..", "plan", "spec", "windows-programme.md"))

GROUPS = ("Werkzeuge", "Medien", "Büro", "Entwicklung", "Grafik", "Spiele")
FIELDS = ("Was es ist", "Seite des Herstellers", "Domain des Herstellers", "Datei liegt auf", "Seite geprüft", "Lizenz",
          "Installer", "Prüfsumme des Herstellers", "Braucht von Wine", "Chance", "Prüfung", "Ablauf", "Download erlaubt")
LICENCES = ("quelloffen", "freeware", "frei")
INSTALLERS = ("exe", "msi", "zip")
CHANCES = ("Platin", "Gold", "Silber", "Bronze", "Müll", "unbekannt")
ALLOWED = ("offen", "ja", "nein")
# What a program may need from Wine. What holds each back on BitsOS today stands only in the spec's table under
# NEEDS_TABLE (its third column); the checker prints that note before a run.
NEEDS = ("nichts Besonderes", ".NET (Mono)", "neues .NET", "HTML-Anzeige (Gecko)", "DirectX 9", "DirectX 11", "DirectX 12",
         "OpenGL", "Vulkan", "Netz mit TLS")
NEEDS_TABLE = "Was die Programme von Wine brauchen"
# Download portals, mirrors and package stores: never the maker's own page (the item's rule).
PORTALS = ("softpedia", "chip.de", "filehippo", "fosshub", "techspot", "dappcdn", "uptodown", "majorgeeks", "heise.de",
           "computerbild", "winget", "chocolatey", "scoop.sh", "ninite", "portableapps", "apps.microsoft.com")
KINDS = ("txt", "png", "wav", "svg", "md", "pdf", "js", "keine")
ARTS = ("konsole", "ende", "fenster")
STEPS = ("still", "prog", "art", "datei", "args", "exit", "ergebnis", "fenster", "ausgabe")
PLACES = ("{ein}", "{einordner}", "{aus}", "{ordner}")


class ListError(ValueError):
    pass


def read(path=LIST):
    with open(path, encoding="utf-8") as f:
        return parse(f.read())


def parse(text):
    """-> (programs, overview): programs is a list of dicts (id, name, group, the fields, `needs`, `held` as (need,
    the needs table's note) for each need that misses something today, `steps` from Ablauf); the overview the rows of
    the table under `## Überblick` as (id, name, group, needs)."""
    progs, overview, notes, group, section, cur = [], [], {}, None, None, None
    for n, line in enumerate(text.splitlines(), 1):
        if line.startswith("## "):
            section = line[3:].strip()
            group = section if section in GROUPS else None
            cur = None
        elif line.startswith("### "):
            if group is None:
                raise ListError(f"line {n}: a program block outside the groups ({', '.join(GROUPS)}): {line}")
            m = re.fullmatch(r"### ([a-z0-9]+) — (\S.*)", line)
            if not m:
                raise ListError(f"line {n}: want `### <id> — <name>` (id in a-z0-9): {line}")
            cur = {"id": m.group(1), "name": m.group(2).strip(), "group": group, "line": n}
            progs.append(cur)
        elif cur is not None and line.startswith("- "):
            key, sep, value = line[2:].partition(": ")
            if not sep or key not in FIELDS:
                raise ListError(f"line {n}: {cur['id']}: unknown field {key!r} (the fields: {', '.join(FIELDS)})")
            if key in cur:
                raise ListError(f"line {n}: {cur['id']}: {key} twice")
            cur[key] = value.strip()
        elif section == "Überblick" and line.startswith("| ") and not line.startswith("| Id") and not line.startswith("|--"):
            cells = [c.strip() for c in line.strip().strip("|").split("|")]
            if len(cells) != 4:
                raise ListError(f"line {n}: an overview row wants 4 cells (Id, Programm, Gruppe, Braucht von Wine): {line}")
            overview.append(tuple(c.strip("`") for c in cells))
        elif section == NEEDS_TABLE and line.startswith("| ") and not line.startswith("| Wort") and not line.startswith("|--"):
            cells = [c.strip() for c in line.strip().strip("|").split("|")]
            if len(cells) != 3:
                raise ListError(f"line {n}: a row of {NEEDS_TABLE!r} wants 3 cells (Wort, Was es heißt, Was heute fehlt): {line}")
            for word in cells[0].split(", "):
                if word in notes:
                    raise ListError(f"line {n}: {word!r} twice in the table {NEEDS_TABLE!r}")
                notes[word] = cells[2]
    if sorted(notes) != sorted(NEEDS):
        raise ListError(f"the table {NEEDS_TABLE!r} names {', '.join(sorted(notes)) or 'nothing'}; want each of {', '.join(NEEDS)} once")
    if not progs:
        raise ListError("no program block")
    for p in progs:
        check(p)
        p["held"] = [(x, notes[x]) for x in p["needs"] if notes[x] != "nichts"]
    ids = [p["id"] for p in progs]
    twice = sorted({i for i in ids if ids.count(i) > 1})
    if twice:
        raise ListError(f"ids twice: {', '.join(twice)}")
    want = [(p["id"], p["name"], p["group"], p["Braucht von Wine"]) for p in progs]
    if overview != want:
        diff = next((f"{a} != {b}" for a, b in zip(overview, want) if a != b), f"{len(overview)} rows for {len(want)} programs")
        raise ListError(f"the overview does not match the program blocks: {diff}")
    return progs, overview


def check(p):
    def bad(field, why):
        raise ListError(f"line {p['line']}: {p['id']}: {field}: {why}")

    for f in FIELDS:
        if not p.get(f):
            bad(f, "missing or empty")
    domains = [d.strip() for d in p["Domain des Herstellers"].split(",")]
    if any(not re.fullmatch(r"[a-z0-9.-]+\.[a-z]+|github\.com/[A-Za-z0-9_.-]+", d) for d in domains):
        bad("Domain des Herstellers", f"want domains (or the maker's github.com/<account>), comma-separated: {p['Domain des Herstellers']!r}")
    u = urlsplit(p["Seite des Herstellers"])
    if u.scheme != "https" or not of_maker(f"{u.hostname}{u.path}", domains):
        bad("Seite des Herstellers", f"want an https page on the maker's domain ({', '.join(domains)}): {p['Seite des Herstellers']}")
    where = p["Datei liegt auf"].split(" ")[0]
    if any(x in where for x in PORTALS) or any(x in p["Seite des Herstellers"] for x in PORTALS):
        bad("Datei liegt auf", f"a download portal or store, not the maker: {where}")
    # A GitHub account counts only when it is the maker's own (named in the domains); SourceForge only as the
    # project the maker's page links to, which Georg is asked about (spec, question 2).
    if not (of_maker(where, domains) or re.fullmatch(r"sourceforge\.net/projects/[A-Za-z0-9_.-]+", where)):
        bad("Datei liegt auf", f"want a host of the maker's domains ({', '.join(domains)}) or sourceforge.net/projects/<name>: {where}")
    if not (p["Seite geprüft"].startswith("ja, ") or p["Seite geprüft"].startswith("nein: ")):
        bad("Seite geprüft", "want `ja, <date>` or `nein: <why>`")
    if p["Lizenz"].split(" ")[0] not in LICENCES:
        bad("Lizenz", f"starts with one of {', '.join(LICENCES)}")
    for f, words in (("Installer", INSTALLERS), ("Chance", CHANCES), ("Download erlaubt", ALLOWED), ("Prüfsumme des Herstellers", ("ja", "nein"))):
        if p[f] not in words:
            bad(f, f"{p[f]!r} is not one of {', '.join(words)}")
    needs = [x.strip() for x in p["Braucht von Wine"].split(",")]
    if any(x not in NEEDS for x in needs) or ("nichts Besonderes" in needs and len(needs) > 1):
        bad("Braucht von Wine", f"want words of {', '.join(NEEDS)}: {p['Braucht von Wine']!r}")
    p["needs"] = needs
    p["steps"] = steps(p, bad)


def of_maker(place, domains):
    """place = host plus path; a domain counts with its subdomains, a github.com/<account> only for that account."""
    host, _, path = place.partition("/")
    for d in domains:
        if "/" in d:
            if host == "github.com" and (path + "/").startswith(d.split("/", 1)[1] + "/"):
                return True
        elif host == d or host.endswith("." + d):
            return True
    return False


def steps(p, bad):
    m = re.fullmatch(r"`([^`]+)`", p["Ablauf"])
    if not m:
        bad("Ablauf", "want one `key=value | ...` in backticks")
    s = {}
    for part in m.group(1).split(" | "):
        k, sep, v = part.partition("=")
        if not sep or k not in STEPS or k in s or not v:
            bad("Ablauf", f"{part!r}: want each of {', '.join(STEPS)} once as key=value")
        s[k] = v
    missing = [k for k in STEPS if k not in s]
    if missing:
        bad("Ablauf", f"missing {', '.join(missing)}")
    zip_ = p["Installer"] == "zip"
    if zip_ != (s["still"] == "-"):
        bad("Ablauf", "still=- exactly for a zip (unpacked, no installer); an exe or msi names its silent switches")
    if not (s["prog"].startswith("C:\\") or (zip_ and s["prog"].startswith("{ordner}\\"))) or not s["prog"].lower().endswith((".exe", ".com")):
        bad("Ablauf", f"prog {s['prog']!r}: a C:\\ path to an .exe or .com ({{ordner}}\\ only for a zip)")
    if s["art"] not in ARTS or s["datei"] not in KINDS:
        bad("Ablauf", f"art in {', '.join(ARTS)}, datei in {', '.join(KINDS)}")
    if not re.fullmatch(r"\d+", s["exit"]):
        bad("Ablauf", f"exit {s['exit']!r} is no exit code")
    words = [] if s["args"] == "-" else s["args"].split()
    used = set(re.findall(r"\{[a-z]+\}", s["args"]))
    if used - set(PLACES) or ("{ordner}" in used and not zip_):
        bad("Ablauf", f"args may use {', '.join(PLACES)} ({{ordner}} only for a zip)")
    if ("{ein}" in used or "{einordner}" in used) != (s["datei"] != "keine"):
        bad("Ablauf", "a datei other than keine is named in args as {ein} or {einordner}, and only then")
    if s["art"] != "fenster" and not words:
        bad("Ablauf", "a konsole or ende program gets its work through args")
    if (s["art"] == "fenster") != (s["fenster"] != "-"):
        bad("Ablauf", "fenster=<app id> exactly for art=fenster")
    if s["ergebnis"] != "-":
        if s["art"] == "fenster" or not re.fullmatch(r"[A-Za-z0-9_.\\-]+(>=\d+)?", s["ergebnis"]) or "{aus}" not in used:
            bad("Ablauf", "ergebnis=<name>[>=bytes] is a file the program writes into {aus} by itself (not with art=fenster)")
    s["argv"] = words
    return s


def result_name(s):
    """ergebnis -> (relative path below the output folder with /, least bytes) or None."""
    if s["ergebnis"] == "-":
        return None
    name, _, least = s["ergebnis"].partition(">=")
    return name.replace("\\", "/"), int(least or 1)


def main(argv):
    if len(argv) > 1:
        raise SystemExit(__doc__)
    try:
        progs, _ = read(argv[0] if argv else LIST)
    except ListError as e:
        raise SystemExit(f"RED: {e}") from e
    for p in progs:
        print(f"{p['id']:<12} {p['group']:<11} {p['Installer']:<4} {p['steps']['art']:<8} {p['Download erlaubt']:<6} {p['Braucht von Wine']}")
    print(f"{len(progs)} programs", flush=True)


if __name__ == "__main__":
    main(sys.argv[1:])
