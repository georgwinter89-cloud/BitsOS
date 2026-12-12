#!/usr/bin/env python3
"""GP-ROUND rehearsal client (host/tests/pc/80-gp-round.sh): the first stick round on the Gaming-PC, in QEMU. MCP over
QEMU's hostfwd with the stick's token, over mutual TLS with the key store the desk's pairing made (wave 65: as the
remote desk reaches the real machine through bitsmcp; host/tests/lib/mcp_tls.py), QEMU's QMP for the keyboard
behind the second PCI root (as Georg's hands).

Usage: gp_round_check.py <mcp port> <token> <qmp socket> <out dir> <key store> <report file name>
  1. MCP answers; hw_info names the profile with both tiers.
  2. The report page is up by itself (no key was sent): MCP's screen text shows "Seite 1 von N", and hw_info's
     report section holds every group's title; the text is saved to <out dir>/mcp-report.txt.
  3. With more than one page: after 20 s the page turned by itself.
  4. Keys on the keyboard behind the second root turn the pages; after the last one the console is there (at the
     stick's first start the sudo password is asked first and answered, host/tests/lib/sudo_console.py).
  5. `ls /boot/BITSOS2` typed on that keyboard lists the stick, REPORT among it.
  6. reboot (QEMU runs with -no-reboot, so the reset ends it).
Exit status 0 = green."""
import http.client
import os
import ssl
import sys
import time

for d in ("mcp", "lib"):
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", d))
import mcp_tls  # noqa: E402
import qmp_type  # noqa: E402  (the German layout's keys through QMP send-key)
import sudo_console  # noqa: E402  (STB: the first start's sudo password, then the user's shell)

PORT, TOKEN, QMP, OUT, STORE, FILE = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5], sys.argv[6]
HOSTPORT = f"127.0.0.1:{PORT}"
# What a call may fail with while BitsOS is not there (yet, or any more after the reboot).
DOWN = (OSError, http.client.HTTPException, ssl.SSLError, ValueError)
GROUPS = ["Startprogramm, Profil und Freigaben", "Prozessor, Uhr und Tabellen", "Geräteschutz", "Geräteliste (beide Anschluss-Stränge)",
          "Platten", "Bild", "USB", "Netzwerk", "Grafikkarte", "Wächter", "Ton"]


def need(cond, what, detail=""):
    if not cond:
        raise SystemExit(f"RED: {what}\n{detail}")
    print(f"  ok: {what}")


def call(name, args=None):
    """One tools/call over TLS -> (isError, text); a key that is not the paired one ends the check."""
    try:
        return mcp_tls.call(HOSTPORT, TOKEN, name, args, timeout=60, tls=STORE)
    except mcp_tls.PinError as e:
        raise SystemExit(f"RED: {e}")


def wait_mcp(wait_s):
    end = time.time() + wait_s
    while True:
        try:
            err, t = call("version")
            if not err:
                return
            last = t
        except DOWN as e:
            last = str(e)
        if time.time() > end:
            raise SystemExit(f"RED: no MCP answer over TLS on {HOSTPORT}: {last}")
        time.sleep(1)


def screen():
    err, t = call("screen", {"format": "text"})
    need(not err, "screen answers in text mode", t[:300])
    return t


def page_of(t):
    for line in t.splitlines()[:4]:
        if "Seite " in line and " von " in line:
            tail = line[line.rindex("Seite "):].split()
            return int(tail[1]), int(tail[3])
    return None


wait_mcp(300)
need(True, "MCP answers over TLS with the paired key and the stick's token")
err, t = call("hw_info", {"section": "kernel"})
need(not err and "profile=gaming-pc reason=dmi tiers=net,stick" in t, "hw_info names the profile and both tiers", t[:1500])

end = time.time() + 150
report = ""
while time.time() < end:
    err, report = call("hw_info", {"section": "report"})
    # The page comes first; the stick's file follows from its own thread and then renews the file's row.
    if not err and "not ready yet" not in report and "wird geschrieben, sobald" not in report:
        break
    time.sleep(2)
need("not ready yet" not in report and "BitsOS-Bericht für den Gaming-PC" in report, "the report is ready by itself, with no key sent", report[:800])
for g in GROUPS:
    need(f"\n{g}\n" in report, f"the report holds the group '{g}'", report[:3000])
for want in ["Sicherer Modus für den Gaming-PC (am Mainboard erkannt).", "Netzwerk über Kabel: an. WLAN bleibt aus.",
             "Start-Stick: darf beschrieben werden", "Eingebaute Platten: kein Treiber, nicht gelesen.",
             "Anschluss-Stränge: 2", "Speicherschutz für Geräte:", "USB-Baustein", "MCP erreichbar unter 10.0.2.15:8765",
             "Gekoppelt: ja, mit einem Rechner (nur gekoppelte Rechner erreichen MCP, verschlüsselt)", f"Bericht auf dem Stick: \\BITSOS2\\REPORT\\{FILE}", "Wächter im Chipsatz:", "Ton:"]:
    need(want in report, f"the report says: {want}", report[:4000])
open(f"{OUT}/mcp-report.txt", "w", encoding="utf-8").write(report + "\n")

t = screen()
p = page_of(t)
need(p is not None and p[0] == 1, "the page is on the screen by itself: Seite 1", t[:1500])
pages = p[1]
print(f"  the report has {pages} page(s) at this screen size")
# Line 0 is the tool's own line ("console 160x45 cells ..."); the page starts below it.
need(len(t.splitlines()) > 1 and "BitsOS-Bericht" in t.splitlines()[1], "the page's head names the report", t[:300])
open(f"{OUT}/screen-page1.txt", "w", encoding="utf-8").write(t + "\n")
if pages > 1:
    time.sleep(23)
    t2 = screen()
    p2 = page_of(t2)
    need(p2 is not None and p2[0] == 2, "after 20 s the page turned by itself to Seite 2", str(p2))
    open(f"{OUT}/screen-page2.txt", "w", encoding="utf-8").write(t2 + "\n")

# The machine has no PS/2 (i8042=off) and one USB keyboard, the one behind the second root, so QEMU's keyboard
# input reaches only it.
q = qmp_type.connect(QMP)
shown = page_of(screen())
for _ in range(pages + 2):
    if shown is None:
        break
    qmp_type.press(q, ["spc"])
    time.sleep(1.0)
    shown = page_of(screen())
need(shown is None, "keys on the keyboard behind the second root turned the pages, the last one ended the page")
time.sleep(1.0)
# STB (wave 64): a stick's first start asks for the sudo password before the user's shell.
sudo_console.first_start(screen, lambda line: qmp_type.type_text(q, line + "\n"))
qmp_type.type_text(q, "ls /boot/bitsos2\n")
seen = ""
for _ in range(20):
    time.sleep(0.5)
    seen = screen()
    if "REPORT" in seen.upper() and "SYS" in seen:
        break
# Since wave 64 the user's shell starts while init and the kernel still write lines to the console, and they break
# into the command's echo anywhere; the listing itself is what only the typed command makes: one line naming the
# stick's own entries.
listed = any(all(n in line for n in ("CONFIG.TXT", "REPORT", "STICK.ID", "SYS")) for line in seen.splitlines())
need(listed and "ls" in seen, "the shell took 'ls /boot/bitsos2' from that keyboard and listed the stick", seen[-1500:])
try:
    call("reboot")
except DOWN:
    pass
print("  ok: reboot sent")
