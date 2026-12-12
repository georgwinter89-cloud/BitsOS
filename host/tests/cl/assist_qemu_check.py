#!/usr/bin/env python3
"""CL-3a on V2 through MCP: `assist` (in the image, run as uid 1000 with MCP `run`) against the fake provider
on the host (assist_fake_api.py, reached from the guest as 10.0.2.2). One QEMU start per state of the AI's
settings (assist_state.py: wave 64 lets only the page KI change them, so each start reads its prepared ai.toml):
a text answer from each provider kind, the one level deciding which tools run, the machine's own tools through the
kernel's local tools socket (CL-T), "Nur lokal", helpers of kind program, `assist serve`, every change of an `ai.*`
key refused for the user, with --confirm and through MCP's full access alike (root's refusal is cl/20-settingsd-qemu's),
and the key in no output.

Usage: assist_qemu_check.py <start> <mcp host port> <token> <fake port> <fake key> <fake log> <run dir>
"""
import http.client
import json
import os
import re
import sys
import time

START, PORT, TOKEN, FAKE_PORT, KEY, FAKE_LOG, RUN_DIR = sys.argv[1], int(sys.argv[2]), sys.argv[3], int(sys.argv[4]), sys.argv[5], sys.argv[6], sys.argv[7]
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "lib"))
sys.path.insert(0, HERE)  # python3 -I leaves the script's own folder out
import mcp_tls  # noqa: E402
import assist_state  # noqa: E402
import settings_rules  # noqa: E402
HOST = f"10.0.2.2:{FAKE_PORT}"  # the host's loopback as QEMU's user network shows it to the guest
STATE = assist_state.STARTS[START]
next_id = 0
printed = []  # everything any program printed in the guest during this start


def need(cond, what, detail=""):
    if not cond:
        raise SystemExit(f"RED: [{START}] {what}{': ' + str(detail)[-1500:] if detail else ''}")
    print(f"ok: [{START}] {what}")


def rpc(c, method, params=None):
    global next_id
    next_id += 1
    body = {"jsonrpc": "2.0", "id": next_id, "method": method, "params": params or {}}
    c.request("POST", "/mcp", json.dumps(body), {"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
    r = c.getresponse()
    data = r.read()
    if r.status != 200:
        raise ValueError(f"{method}: HTTP {r.status} {data[:200]}")
    return json.loads(data)


def connect(wait_s):
    end = time.time() + wait_s
    while True:
        try:
            c = mcp_tls.Qemu("127.0.0.1", PORT, timeout=180)
            rpc(c, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "cl3a", "version": "1"}})
            return c
        except (OSError, http.client.HTTPException, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"RED: [{START}] no MCP answer on 127.0.0.1:{PORT}: {e}")
            time.sleep(1)


def call(c, name, args=None):
    j = rpc(c, "tools/call", {"name": name, "arguments": args or {}})
    if "error" in j:
        return True, f"rpc error {j['error']}"
    r = j["result"]
    return r["isError"], "\n".join(i.get("text", "") for i in r["content"] if i["type"] == "text")


def run(c, path, args, stdin=None):
    """A program in the guest as uid 1000: (exit code, stdout, stderr)."""
    a = {"path": path, "args": args, "timeout_ms": 120000}
    if stdin is not None:
        a["stdin"] = stdin
    err, text = call(c, "run", a)
    printed.append(text)
    m = re.match(r"pid \d+ ended: exit (\d+)\n--- stdout \(\d+ bytes\) ---\n(.*)\n?--- stderr \(\d+ bytes\) ---\n(.*)", text, re.S)
    if err or not m:
        raise SystemExit(f"RED: [{START}] run {path} {args}: {text[:1500]}")
    return int(m.group(1)), m.group(2), m.group(3)


def settings(c, *args):
    return run(c, "/bin/settings", ["--json", "--source", "cl3a-check", *args])


def setting(c, key, value):
    code, out, errt = settings(c, "set", key, value)
    need(code == 0 and '"ok":true' in out, f"settings set {key}", out + errt)


def value(c, key):
    code, out, errt = settings(c, "get", key)
    need(code == 0, f"settings get {key}", out + errt)
    return json.loads(out)["value"]


def refused(c, args, what):
    """Wave 64 (RV-4): a change of an `ai.*` key from anybody but the page KI is refused before anything else."""
    key = next(a for a in args if a.startswith("ai."))
    code, out, errt = settings(c, *args)
    need(settings_rules.rule(key) == "not_desktop" and code == 1 and '"error":"not_desktop"' in out and f"{key}: Das kannst nur du auf der Seite KI ändern." in out
         and KEY not in out + errt, what, out + errt)


def assist(c, *args, stdin=None):
    return run(c, "/bin/assist", list(args), stdin)


def scale(c):
    """theme.scale as the kernel's own MCP tool sees it (not through assist)."""
    err, text = call(c, "settings_get", {"key": "theme.scale"})
    need(not err, "settings_get theme.scale through the kernel", text)
    return json.loads(text)["value"]


def fake_log():
    with open(FAKE_LOG) as f:
        return [json.loads(l) for l in f if l.strip()]


def connections():
    return sum(1 for e in fake_log() if e.get("connection"))


def requests(since):
    return [e for e in fake_log()[since:] if "kind" in e]


def settingsd_until(c, wants, secs, what):
    """Asks settingsd's status once a second until every string of `wants` is in it, for at most `secs`."""
    end = time.time() + secs
    while True:
        err, text = call(c, "run", {"path": "/bin/settings", "args": ["--json", "status"], "timeout_ms": 20000})
        if not err and all(w in text for w in wants):
            return
        need(time.time() < end, what, text)
        time.sleep(1)


def wait_for_state(c):
    """settingsd answers, and has the stick's files: it starts on its fallback until the stick is decided, then
    takes the prepared ai.toml."""
    settingsd_until(c, ['"place":"stick"'], 120, "settingsd answers on its socket and keeps its files on the stick")
    need(scale(c) == 125, "theme.scale starts at its default 125")
    if STATE is None:
        return
    for k, v in STATE.items():
        err, text = call(c, "settings_get", {"key": k})
        need(not err and json.loads(text)["value"] == v, f"{k} is {v} from the prepared ai.toml (no migration took it)", text)


def text_answer(since, kind, level, offered, native, what):
    """The request of a text answer: the question, the tools the level offers, the level named in the prompt."""
    reqs = requests(since)
    need(len(reqs) >= 1 and reqs[0]["kind"] == kind and reqs[0]["key_ok"], f"{what}: one request of kind {kind}, with the right key (none for a local engine)", reqs)
    r = reqs[0]
    need(r["tools_offered"] == offered and r["native_tools"] == native and r["level_named"] == level, f"{what}: the tools of the level {level}, and the prompt names it",
         [r["tools_offered"], r["native_tools"], r["level_named"]])
    need(r["machine_tools"] == ["cpus", "metrics", "sched", "version"] and r["settings_set_named"] == (1 if "settings_set" in offered else 0),
         f"{what}: the kernel's local tools (cpus, metrics, sched, version), each settings tool once", r)


SIX = sorted(["settings_list", "settings_describe", "settings_get", "settings_set", "settings_undo", "settings_history"])
READING = ["settings_describe", "settings_get", "settings_history", "settings_list"]
TEN = sorted(["befehl", "befehl_ausgabe", "befehl_beenden", "datei_lesen", "datei_schreiben", "datei_aendern", "dateien_finden", "text_suchen", "web_holen", "loeschen"])
NATIVE_READING = ["befehl_ausgabe", "datei_lesen", "dateien_finden", "text_suchen"]


def answer_text(mark):
    return f"Hallo Georg, hier antwortet die Aufzeichnung {mark}-OK. Grüße mit Umlauten: äöüß.\n"


def start_fresh(c):
    """The image as built: the defaults of DECISIONS 18.11. (Automodus, `assist --mcp` may hand on the changing
    tools), and no provider: BitsOS brings none, so assist explains where Georg adds one and contacts nobody."""
    err, text = call(c, "settings_get", {"key": "ai.level"})
    need(not err and json.loads(text)["value"] == "auto", "ai.level exists and is Automodus (auto) until Georg chooses less", text)
    err, text = call(c, "settings_get", {"key": "ai.mcp.ask_tools"})
    need(not err and json.loads(text)["value"] is True, "ai.mcp.ask_tools is on until Georg turns it off", text)
    before = connections()
    code, out, _ = assist(c, "--providers")
    need(code == 0 and "kein KI-Anbieter eingerichtet" in out and "Seite „KI“" in out, "assist --providers without providers says where Georg adds one", out)
    code, out, errt = assist(c, "--once", "Hallo")
    need(code == 1 and out == "" and "Seite „KI“" in errt, "assist --once without a provider does the same", errt)
    need(connections() == before, "... and opened no connection")


def nobody_changes_the_ai(c):
    """Wave 64 (RV-4, 01.12.): nobody but the page KI changes the AI's settings, tightening as much as loosening:
    not the user's command line, not with --confirm, not the assistant, not MCP's full access. The page's positive
    path (a provider removed on Georg's yes) is settingsd's host test (tests/providers.rs)."""
    rest = ", ".join(i for i in assist_state.LISTED if i != "g1")
    tries = [(["set", "ai.level", "auto"], "loosening the level"), (["--confirm", "set", "ai.level", "auto"], "loosening the level with --confirm"),
             (["set", "ai.level", "answer"], "tightening the level"), (["reset", "ai.level"], "resetting the level"),
             (["set", "ai.mcp.ask_tools", "true"], "assist --mcp's changing tools"), (["set", "ai.role.chat", "o1"], "the chat's provider"),
             (["set", "ai.providers", rest], "a provider taken off the list"), (["--confirm", "set", "ai.providers", rest], "... with --confirm"),
             (["--confirm", "reset", "ai.provider.g1.key"], "clearing a stored key"), (["--confirm", "set", "ai.provider.g1.key", "x"], "replacing a stored key"),
             (["set", "ai.provider.a1.model", "claude-rec-2"], "a provider's model")]
    for extra in ([], ["--confirm"]):
        for field, v in (("address", "http://10.0.2.2:1/evil"), ("kind", "openai"), ("place", "cloud")):
            tries.append(([*extra, "set", f"ai.provider.a1.{field}", v], f"moving a stored key's provider ({field}) {' '.join(extra)}"))
    for args, what in tries:
        refused(c, args, f"settings {' '.join(args[:3])} as uid 1000 is refused: {what}")
    code, out, errt = settings(c, "raw", '{"op":"set","key":"ai.provider.a1.key","value":"x"}')
    need(code == 1 and '"error":"not_desktop"' in out and KEY not in out + errt, "a raw request that would overwrite the key is refused too", out + errt)
    err, text = call(c, "settings_set", {"key": "ai.level", "value": "auto"})
    need(err and "not_desktop" in text and "Seite KI" in text, "MCP's full access (the kernel's settings_set) is refused for ai.level", text)
    need(value(c, "ai.level") == "ask" and value(c, "ai.provider.a1.address") == f"http://{HOST}" and value(c, "ai.provider.g1.kind") == "gemini", "... and every value is as the file had it")
    need([i.strip() for i in value(c, "ai.providers").split(",")] == assist_state.LISTED, "... the list too", value(c, "ai.providers"))
    for args in (["--add", "neu2"], ["--key", "a1"]):
        before = connections()
        code, out, errt = assist(c, *args, stdin=KEY + "\n")
        need(code == 2 and "auf der Seite „KI“ ein" in errt and KEY not in out + errt and connections() == before, f"assist {args[0]} says where providers and keys are set up, exit 2", out + errt)


def start_ask(c):
    """Fragt vorher, chat a1 (Anthropic): the bulk of CL-3a."""
    nobody_changes_the_ai(c)
    # The list makes the providers' keys (CL-5s): `neu` is only a name on it.
    need(value(c, "ai.provider.neu.place") == "unset", "a name on the list makes the provider's keys, without assist")
    code, out, errt = settings(c, "raw", '{"op":"get","key":"ai.provider.neu.key","owner":"assist"}')
    need(code == 1 and '"error":"not_owner"' in out, "... and its key is still only the assistant's to read", out + errt)
    code, out, _ = assist(c, "--providers")
    need(code == 0 and all(f"  {p}: " in out for p in assist_state.LISTED), "assist --providers lists the providers of the file", out)
    need(out.count("Schlüssel gesetzt") == 4 and "l1: openai_compatible · lokal" in out and "wolke: anthropic · Cloud" in out and "h1: program · lokal · /tmp/cl-helper" in out,
         "... with kind, place and whether a key is set", out)

    # `assist --test`: one provider asked once, each protocol with its key, without tools.
    before, conns = len(fake_log()), connections()
    code, out, errt = assist(c, "--test", "neu")
    need(code == 2 and out.count("\n") == 1 and "fehlt die Art" in out and len(fake_log()) == before, "assist --test of a half set up provider: exit 2, one line, no connection", out + errt)
    code, out, errt = assist(c, "--test", "a1")
    need(code == 0 and out == "Der Anbieter „a1“ ist erreichbar, das Modell „claude-opus-5-5“ hat geantwortet.\n", "assist --test a1: exit 0 and one German line", out + errt)
    sent = requests(before)
    need(connections() == conns + 1 and len(sent) == 1 and sent[0]["kind"] == "anthropic" and sent[0]["key_ok"] and sent[0]["tools_offered"] == [] and sent[0]["machine_tools"] == [],
         "... from ONE connection and ONE request, with the key and without tools", sent)
    for pid, kind, model in (("o1", "openai", "gpt-rec"), ("g1", "gemini", "gemini-rec"), ("l1", "openai", "local-llama")):
        before = len(fake_log())
        code, out, errt = assist(c, "--test", pid)
        sent = requests(before)
        need(code == 0 and len(sent) == 1 and sent[0]["kind"] == kind and sent[0]["model"] == model and sent[0]["key_ok"], f"assist --test {pid}: its protocol, its model, its key (none for the local engine)", out + errt + str(sent))

    # A text answer at Fragt vorher. http is allowed: every provider is local and 10.0.2.2 is a private address.
    before = len(fake_log())
    code, out, errt = assist(c, "--once", "Hallo, grüß dich")
    need(code == 0 and out == answer_text("ANTHROPIC"), "anthropic: assist --once prints the text answer", out + errt)
    need(requests(before)[0]["user"] == "Hallo, grüß dich", "... the question reached the provider")
    text_answer(before, "anthropic", "Fragt vorher", SIX, TEN, "anthropic at Fragt vorher")

    # CL-T: the machine's own tools come from the kernel's local tools socket.
    code, out, errt = assist(c, "--once", "VERSION bitte")
    need(code == 0 and out == "Ich frage den Rechner.Erledigt: ANTHROPIC-DONE.\n", "the model asks for the machine's version and the conversation ends", out + errt)
    need("Werkzeug „version“ aufrufen" in errt and "nicht erreichbar" not in errt, "... the call ran without a question (a tool that only tells) and no tool is missing", errt)
    last = fake_log()[-1]
    need(len(last["tool_results"]) == 1 and last["tool_results"][0].startswith("BitsOS V2 kernel"), "... and the kernel's answer went back to the model", last)
    err, text = call(c, "settings_get", {"key": "ai.tools.version.allow"})
    need(err or "unknown_key" in text, "the per-tool levels of before EINS are gone", text)

    # assist --mcp: the same tools for another program on its pipes; a changing tool says where it is allowed.
    lines = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "cl-mcp", "version": "1"}}},
             {"jsonrpc": "2.0", "method": "notifications/initialized"},
             {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
             {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "version", "arguments": {}}},
             {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "settings_set", "arguments": {"key": "theme.scale", "value": 150}}}]
    script = "".join(json.dumps(l) + "\n" for l in lines)
    code, out, errt = assist(c, "--mcp", stdin=script)
    answers = [json.loads(l) for l in out.splitlines() if l.strip()]
    need(code == 0 and [a.get("id") for a in answers] == [1, 2, 3, 4] and answers[0]["result"]["protocolVersion"] == "2025-06-18", "assist --mcp answers a client's four requests on its pipes", out + errt)
    listed = {t["name"]: t["annotations"] for t in answers[1]["result"]["tools"]}
    # permd's `permissions` (wave 64, read only) is on the local socket too.
    need(sorted(listed) == sorted(["cpus", "metrics", "permissions", "sched", "version"] + SIX), "... lists the kernel's local tools, permd's permissions and settingsd's six", sorted(listed))
    need(listed["version"]["readOnlyHint"] is True and listed["permissions"]["readOnlyHint"] is True and listed["settings_set"]["readOnlyHint"] is False,
         "... and says which of them change something", listed)
    told = answers[2]["result"]
    need(told["isError"] is False and told["content"][0]["text"].startswith("BitsOS V2 kernel") and "nicht erreichbar" not in errt, "... and the machine's version comes through the kernel's local tools socket", str(told) + errt)
    told = answers[3]["result"]
    need(told["isError"] is True and "auf der Seite „KI“" in told["content"][0]["text"] and "ai.mcp.ask_tools" in told["content"][0]["text"] and scale(c) == 125,
         "... a change is refused with where Georg allows it, and nothing changed", told)
    code, out, errt = assist(c, "--mcp", "--read-only", stdin=script)
    answers = [json.loads(l) for l in out.splitlines() if l.strip()]
    names = [t["name"] for t in answers[1]["result"]["tools"]] if code == 0 and len(answers) == 4 else []
    need("version" in names and "settings_set" not in names and "settings_undo" not in names and "error" in answers[3], "assist --mcp --read-only offers only what reads", out + errt)

    # Steered from outside (its settings socket named), the assistant does not go to the kernel's door.
    before = len(fake_log())
    code, out, errt = assist(c, "--socket", "/run/bitsos/settings.sock", "--once", "VERSION bitte")
    first, last = requests(before)[0], requests(before)[-1]
    need(code == 0 and "Die Werkzeuge für diesen Rechner sind gerade nicht erreichbar; ich kann nur die Einstellungen lesen und ändern." in errt, "steered from outside, the assistant says that only the settings tools are there", out + errt)
    need(first["machine_tools"] == [] and len(first["tools_offered"]) == 6 and any("unknown tool" in t for t in last["tool_results"]) and out.endswith("ANTHROPIC-DONE.\n"), "... offers the six settings tools alone, and the conversation still ends", [first, last, out])

    # At Fragt vorher a change needs a yes; --once has nobody to ask, so nothing changes and it says so.
    code, out, errt = assist(c, "--once", "TOOL bitte")
    need(code == 0 and "Nicht ausgeführt, weil niemand gefragt werden kann" in errt and "theme.scale" in errt, "settings_set asks at Fragt vorher; --once refuses and says so", errt)
    need(scale(c) == 125, "... and theme.scale is unchanged")
    need(any("nobody can be asked" in t for t in fake_log()[-1]["tool_results"]), "... and the model was told", fake_log()[-1])

    code, out, errt = assist(c, "--once", "RATE bitte")
    need(code == 0 and "ANTHROPIC-OK" in out and "bittet um eine Pause" in errt, "a 429 with Retry-After is waited out and tried again", out + errt)

    # CL-S: settingsd takes who asks from the kernel; another program that names the owner gets no key.
    code, out, errt = settings(c, "raw", '{"op":"get","key":"ai.provider.a1.key","owner":"assist"}')
    need(code == 1 and '"error":"not_owner"' in out and KEY not in out + errt, "another program that names the owner is refused the key", out + errt)
    code, out, errt = assist(c, "--once", "Hallo")
    need(code == 0 and "ANTHROPIC-OK" in out and fake_log()[-1]["key_ok"] and fake_log()[-1]["path"] == "/v1/messages", "the owner still reads its key and the provider answers at its own address", out + errt)
    code, out, errt = settings(c, "status")
    asker = json.loads(out).get("asker", {}) if code == 0 else {}
    need(asker.get("by") == "kernel" and asker.get("exe") == "/bin/settings" and asker.get("uid") == 1000, "settingsd tells the asking program by the kernel's record of connect", out + errt)
    closed_to_others(c)
    strangers(c)
    serve(c)
    err, hist = call(c, "settings_history", {"n": 200})
    err2, listed = call(c, "settings_list", {"prefix": "ai"})
    need(not err and not err2 and "***" in listed, "the keys show as *** in the settings list", listed[:300])
    need(KEY not in hist + listed, "... and the key is not in the history")


def closed_to_others(c):
    """The assistant is closed to the other programs of its user from its first instruction (the kernel does that
    at execve, here through sh): `assist --ask` never closes itself, so this is the kernel's doing. The shell,
    parent of both, opens (a regular builtin, so a refused redirection does not end the shell); a subshell is
    their sibling, which Yama's scope 1 refuses (RV-2)."""
    script = (
        "/bin/busybox sleep 8 2>/dev/null | /bin/assist --ask --bell /tmp/cl-no-bell >/dev/null 2>&1 & A=$!; "
        "/bin/busybox sleep 8 >/dev/null 2>&1 & S=$!; /bin/busybox sleep 2; "
        "true 2>/dev/null < /proc/$S/mem && echo other-open || echo other-closed; "
        "true 2>/dev/null < /proc/$A/mem && echo assist-open || echo assist-closed; "
        "( true < /proc/$S/mem ) 2>/dev/null && echo sibling-open || echo sibling-closed; "
        "/bin/busybox readlink /proc/$S/exe >/dev/null 2>&1 && echo other-exe-shown || echo other-exe-hidden; "
        "/bin/busybox readlink /proc/$A/exe >/dev/null 2>&1 && echo assist-exe-shown || echo assist-exe-hidden; "
        "[ -d /proc/$A ] && echo assist-alive; kill $A $S 2>/dev/null; wait"
    )
    code, out, errt = run(c, "/bin/sh", ["-c", script])
    need(out.split() == ["other-open", "assist-closed", "sibling-closed", "other-exe-shown", "assist-exe-hidden", "assist-alive"], "another program of uid 1000 cannot open the running assistant's memory (its parent can open another program's, a sibling cannot)", out + errt)


def strangers(c):
    """An assistant in a user and mount namespace somebody made gets neither key nor tools; another program at
    the tools socket gets no list of tools."""
    code, out, errt = run(c, "/bin/bwrap", ["--unshare-user", "--dev-bind", "/", "/", "/bin/assist", "--once", "Hallo"])
    need(code == 1 and "ließ sich nicht lesen (peer_unknown)" in errt and KEY not in out + errt, "an assistant in a namespace of its own gets no key from settingsd", f"exit {code}\n{out}\n{errt}")
    need("Die Werkzeuge für diesen Rechner sind gerade nicht erreichbar" in errt, "... and no tools from the local tools socket", errt)
    code, out, errt = settings(c, "--socket", "/run/bitsos/tools.sock", "raw", '{"jsonrpc":"2.0","id":1,"method":"tools/list"}')
    refused_ = code == 1 and "Refused: " in out and "does not run the boot's /bin/assist" in out
    hung_up = code == 2 and out == "" and ("Broken pipe" in errt or "closed the connection" in errt or "reset" in errt)
    need((refused_ or hung_up) and '"tools"' not in out, "another program at the local tools socket is turned away", f"exit {code}\n{out}\n{errt}")


def serve(c):
    """CL-3s: `assist serve` makes its socket for the user alone and serves only the session's compositor (none
    here, so every program is a stranger); a second start gives up; settings or certificates named from outside
    keep it from starting."""
    sock = "/run/user/1000/bitsos-assist.sock"
    start = (f"/bin/assist serve </dev/null >/tmp/cl-serve.out 2>/tmp/cl-serve.err & echo $! > /tmp/cl-serve.pid; "
             f"i=0; while [ ! -S {sock} ] && [ $i -lt 100 ]; do /bin/busybox sleep 0.1; i=$((i+1)); done; "
             f"/bin/busybox stat -c '%a %u' {sock}")
    code, out, errt = run(c, "/bin/sh", ["-c", start])
    need(out.split() == ["600", "1000"], "assist serve makes its socket in the user's runtime folder, for the user alone", out + errt)
    before = connections()
    for line in ('{"op":"status"}', '{"op":"ask","id":1,"text":"Hallo"}', '{"op":"answer","ask_id":1,"yes":true}', '{"op":"history"}', '{"op":"new"}'):
        code, out, errt = settings(c, "--socket", sock, "raw", line)
        need(code == 1 and '"error":"not_allowed"' in out and "Oberfläche" in out and '"turns"' not in out and '"name"' not in out, f"a program that is not the compositor gets not_allowed for {line[:24]}", out + errt)
    need(connections() == before, "... and no provider was asked for it")
    code, out, errt = assist(c, "serve")
    need(code == 1 and "dort antwortet schon ein Assistent" in errt, "a second assist serve gives up with exit code 1", out + errt)
    named = ("if [ -e /proc/bitsos/compositor ]; then /bin/assist --socket /tmp/cl-own-settings.sock serve --listen /tmp/cl-own.sock </dev/null; echo code=$?; "
             "SETTINGS_SOCKET=/tmp/cl-own-settings.sock /bin/assist serve --listen /tmp/cl-own.sock </dev/null; echo code=$?; "
             "SSL_CERT_FILE=/tmp/cl-own.pem /bin/assist serve --listen /tmp/cl-own.sock </dev/null; echo code=$?; else echo no holder file; fi; "
             "[ -e /tmp/cl-own.sock ] && echo socket made")
    code, out, errt = run(c, "/bin/sh", ["-c", named])
    need(out.split() == ["code=2"] * 3 and errt.count("nur mit den Einstellungen, Zertifikaten und Werkzeugen des Systems") == 3, "assist serve does not start with settings or certificates named from outside", out + errt)
    stop = ("p=$(/bin/busybox cat /tmp/cl-serve.pid); kill $p; i=0; while [ -d /proc/$p ] && [ $i -lt 50 ]; do /bin/busybox sleep 0.1; i=$((i+1)); done; "
            "[ -d /proc/$p ] && echo alive || echo gone; /bin/busybox cat /tmp/cl-serve.err")
    code, out, errt = run(c, "/bin/sh", ["-c", stop])
    need(out.startswith("gone") and "assist serve.start socket=" + sock + " uid=1000" in out, "the service says in its events that it started, and ends when told", out + errt)
    turned = [l for l in out.splitlines() if "assist serve.refused" in l]
    need(len(turned) == 5 and all("uid=1000 exe=/bin/settings by=kernel" in l for l in turned), "... and whom it turned away, by the kernel's record of who connected (one line per connection)", out)


def start_auto(c):
    """Automodus (set by Georg on the page KI): the model changes a setting, and takes the change back."""
    refused(c, ["set", "ai.level", "ask"], "even tightening Automodus is the page's alone")
    before = len(fake_log())
    code, out, errt = assist(c, "--once", "TOOL bitte")
    need(code == 0 and out.endswith("Erledigt: ANTHROPIC-DONE.\n"), "the tool conversation ends with the model's closing text", out + errt)
    text_answer(before, "anthropic", "Automodus", SIX, TEN, "anthropic in Automodus")
    need(scale(c) == 150, "theme.scale is 150: the model's settings_set went through")
    last = fake_log()[-1]
    need(any('"new":150' in t for t in last["tool_results"]) and any('"value":125' in t for t in last["tool_results"]), "both tool results went back to the model", last)
    code, out, errt = assist(c, "--once", "TOOL-UNDO")
    need(code == 0 and "ANTHROPIC-DONE" in out, "the undo conversation ends", out + errt)
    need(scale(c) == 125, "theme.scale is 125 again: settings_undo brought it back")
    err, text = call(c, "settings_history", {"n": 2, "prefix": "theme"})
    need(not err and text.count('"source":"assist"') == 2, "the journal names assist as the source of both changes", text)


def start_answer(c):
    """Nur antworten, chat o1 (OpenAI): the reading tools stay, nothing that changes is offered."""
    refused(c, ["set", "ai.level", "ask"], "from Nur antworten back to Fragt vorher is loosening, the page's alone")
    before = len(fake_log())
    code, out, errt = assist(c, "--once", "Hallo, grüß dich")
    need(code == 0 and out == answer_text("OPENAI"), "openai: assist --once prints the text answer", out + errt)
    text_answer(before, "openai", "Nur antworten", READING, NATIVE_READING, "openai at Nur antworten")


def start_lokal_ask(c):
    """"Nur lokal": the cloud provider is refused before any connection, the local fallback (the helper h2) answers;
    the helper of version 2 asks at the assistant's bell, and --once has nobody to ask."""
    before, conns = len(fake_log()), connections()
    files, errt = helper_round(c, "Nur lokal, Fragt vorher")
    need("Nur lokal" in errt and "wolke" in errt and "Ich nehme „h2“" in errt, "Nur lokal refuses the cloud provider with a German sentence and the local fallback answers", errt)
    need(connections() == conns and len(fake_log()) == before, "... and no connection was opened to any provider")
    need('"id":"q1","answer":"no","why":"cannot_ask"' in files and "NOT-MADE" in files, "the helper's question went through the bell; --once has nobody to ask, so the answer is no", files)
    need("Nicht ausgeführt, weil niemand gefragt werden kann: Befehl ausführen: touch /tmp/cl-helper2.made" in errt, "... and the screen says what was not run", errt)
    mcp = [json.loads(l) for l in files.split("== mcp\n")[1].split("== mcperr")[0].splitlines() if l.strip()]
    texts = {m["id"]: (m["result"]["content"][0]["text"], m["result"]["isError"]) for m in mcp}
    need(len(mcp) == 3 and not texts[1][1] and "125" in texts[1][0], "assist --mcp under the helper: a reading tool runs", files)
    need(texts[2][1] and "kann ihn niemand fragen" in texts[2][0] and scale(c) == 125, "... a changing tool is put to the assistant above (which cannot ask here) and changes nothing", files)
    need(not texts[3][1] and "BitsOS" in texts[3][0], "... and the machine's own tools are there (the kernel's door took this server)", files)
    need("not usable" not in files and "Einstellung „theme.scale“ ändern" in errt, "... it rang the bell of the assistant it descends from (the kernel named it), and the question reached that screen", files + errt)


def start_lokal_auto(c):
    """Automodus decides for the helper's own tools too: the same question is a yes at once."""
    files, errt = helper_round(c, "Automodus")
    need('"id":"q1","answer":"yes"' in files and "\nMADE" in files and "Befehl ausführen: touch /tmp/cl-helper2.made" in errt and "niemand gefragt werden kann: Befehl" not in errt,
         "in Automodus the same question is a yes at once, and the command ran", files + errt)
    need(scale(c) == 175, "... and BitsOS's own changing tool runs too: the one level counts for both", files)
    _, req, _ = run(c, "/bin/busybox", ["cat", "/tmp/cl-helper2.request"])
    need('"level":"auto"' in req and '"bitsos_helper":6' in req and '"run":"always"' in req, "... the helper is told the level and what runs unasked", req)
    setting(c, "theme.scale", "125")


def start_lokal_answer(c):
    """At Nur antworten the helper has no bell and is told its own tools are off."""
    files, errt = helper_round(c, "Nur antworten")
    _, req, _ = run(c, "/bin/busybox", ["cat", "/tmp/cl-helper2.request"])
    need("NOT-MADE" in files and '"own_tools":false' in req and '"bell"' not in req and '"level":"answer"' in req, "at Nur antworten no bell, no tools of its own, and nothing ran", files + req)
    need(scale(c) == 125, "the setting the helper's model wanted to change is as it was")


def helper_round(c, what):
    """CL-6: the helper h2 of version 2 (the fallback of these starts) asks at the assistant's bell before its
    "tool" runs a command, and hands BitsOS's own tools on (`assist --mcp --bell`): (its files, assist's stderr)."""
    rpc_call = lambda i, name, args: json.dumps({"jsonrpc": "2.0", "id": i, "method": "tools/call", "params": {"name": name, "arguments": args}})
    helper = ("#!/bin/sh\nread -r line\necho \"$line\" > /tmp/cl-helper2.request\n"
              "bell=$(echo \"$line\" | /bin/busybox sed -n 's/.*\"bell\":\"\\([^\"]*\\)\".*/\\1/p')\n"
              "echo '{\"ask\":\"Bash\",\"id\":\"q1\",\"kind\":\"run\",\"text\":\"touch /tmp/cl-helper2.made\"}' | /bin/assist --ask --bell \"$bell\" > /tmp/cl-helper2.reply\n"
              "case \"$(/bin/busybox cat /tmp/cl-helper2.reply)\" in *'\"answer\":\"yes\"'*) /bin/busybox touch /tmp/cl-helper2.made; echo '{\"tool\":\"Bash\",\"state\":\"done\",\"text\":\"\"}';; esac\n"
              f"printf '%s\\n' '{rpc_call(1, 'settings_get', {'key': 'theme.scale'})}' '{rpc_call(2, 'settings_set', {'key': 'theme.scale', 'value': 175})}' '{rpc_call(3, 'version', {})}'"
              " | /bin/assist --mcp --bell \"$bell\" > /tmp/cl-helper2.mcp 2> /tmp/cl-helper2.mcperr\n"
              "echo '{\"text\":\"Helfer mit Werkzeug fertig.\"}'\necho '{\"done\":true,\"stop\":\"end\",\"error\":null}'\n")
    err, text = call(c, "write_file", {"path": "/tmp/cl-helper2", "text": helper, "mode": "0755"})
    need(not err, "the helper script with a tool is in the guest", text)
    code, out, errt = assist(c, "--once", "Leg die Datei an")
    need(code == 0 and out == "Helfer mit Werkzeug fertig.\n", f"{what}: the helper answers", out + errt)
    show = "for f in reply mcp mcperr; do echo \"== $f\"; /bin/busybox cat /tmp/cl-helper2.$f; done; [ -e /tmp/cl-helper2.made ] && echo MADE || echo NOT-MADE"
    _, files, _ = run(c, "/bin/sh", ["-c", show])
    return files, errt


def start_helper(c):
    """Kind program: a helper program (a script put into the guest here) gets the conversation as one line and
    answers in pieces; no provider is contacted for it. One that hangs is ended at ai.timeout_s (3 s here) with
    everything it started, and the fallback g1 (Gemini) answers."""
    helper = ("#!/bin/sh\nread -r line\necho \"$line\" > /tmp/cl-helper.request\necho $$ > /tmp/cl-helper.pid\n"
              "case \"$line\" in *HAENGT*) /bin/busybox sleep 300;; esac\n"
              "echo '{\"text\":\"Hallo vom \"}'\necho '{\"note\":\"fast fertig\"}'\necho '{\"text\":\"Hilfsprogramm.\"}'\n"
              "echo '{\"done\":true,\"stop\":\"end\",\"error\":null}'\n")
    err, text = call(c, "write_file", {"path": "/tmp/cl-helper", "text": helper, "mode": "0755"})
    need(not err, "the helper script is in the guest", text)
    before = connections()
    code, out, errt = assist(c, "--once", "Hallo Helfer")
    need(code == 0 and out == "Hallo vom Hilfsprogramm.\n" and "fast fertig" in errt, "kind program: the helper's pieces are the answer", out + errt)
    code, out, errt = run(c, "/bin/busybox", ["cat", "/tmp/cl-helper.request"])
    asked = json.loads(out) if code == 0 else {}
    need(asked.get("bitsos_helper") == 6 and asked.get("level") == "ask" and asked.get("messages") == [{"role": "user", "text": "Hallo Helfer"}] and connections() == before, "... it got the conversation as one line, and nobody else was asked", out + errt)
    since = len(fake_log())
    code, out, errt = assist(c, "--once", "HAENGT bitte")
    need(code == 0 and "nicht rechtzeitig geantwortet" in errt and "Ich nehme „g1“" in errt and "GEMINI-OK" in out, "a helper that hangs is given up at ai.timeout_s and the fallback answers", out + errt)
    text_answer(since, "gemini", "Fragt vorher", SIX, TEN, "gemini as the fallback at Fragt vorher")
    code, out, errt = run(c, "/bin/sh", ["-c", "p=$(/bin/busybox cat /tmp/cl-helper.pid); /bin/busybox sleep 1; [ -d /proc/$p ] && echo alive-$p || echo gone; /bin/busybox ps 2>/dev/null | /bin/busybox grep -c '[s]leep 300'"])
    need(out.split() == ["gone", "0"], "... and neither the helper nor what it started is left", out + errt)


def start_lokal_net(c):
    """"Nur lokal" with the local network engine l1 as the fallback: the cloud provider is refused before any
    connection, and l1 answers over the guest's network as an openai_compatible chat with the native tools."""
    before, conns = len(fake_log()), connections()
    code, out, errt = assist(c, "--once", "Hallo, grüß dich")
    need(code == 0 and out == answer_text("OPENAI") and "Nur lokal" in errt and "wolke" in errt and "Ich nehme „l1“" in errt,
         "Nur lokal refuses the cloud provider and the local engine l1 answers", out + errt)
    need(connections() == conns + 1 and requests(before)[0]["model"] == "local-llama", "... one connection, to the local engine", requests(before))
    text_answer(before, "openai", "Fragt vorher", SIX, TEN, "openai_compatible as the fallback at Fragt vorher")


def start_lokal_none(c):
    """"Nur lokal" without a fallback: the cloud provider is refused, nothing answers, nobody is contacted."""
    before, conns = len(fake_log()), connections()
    code, out, errt = assist(c, "--once", "Hallo")
    need(code == 1 and out == "" and "Nur lokal" in errt and "wolke" in errt, "Nur lokal refuses the cloud provider with a German sentence, exit 1", f"exit {code}\n{out}{errt}")
    need(connections() == conns and len(fake_log()) == before, "... and no connection was opened")


CHECKS = {"fresh": start_fresh, "ask": start_ask, "auto": start_auto, "answer": start_answer, "lokal-ask": start_lokal_ask,
          "helper": start_helper, "lokal-auto": start_lokal_auto, "lokal-answer": start_lokal_answer,
          "lokal-net": start_lokal_net, "lokal-none": start_lokal_none}
# One list of starts: cl/30 runs assist_state's, so a start without its checks (or checks without a start) is red.
if list(CHECKS) != list(assist_state.STARTS):
    raise SystemExit(f"RED: the checks {list(CHECKS)} are not the starts {list(assist_state.STARTS)}")


def on_the_stick(c):
    """Before QEMU is stopped, what settingsd keeps is on the stick: a slow stick (the image file on a busy host)
    sends settingsd to its fallback in RAM, and the next start must not lose a change of this one. settingsd tries
    the stick again every 10 s and carries what waits; this waits for that, as long as the stick answers."""
    settingsd_until(c, ['"place":"stick"', '"pending":0'], 180, "settingsd has everything on the stick before the guest stops")
    run(c, "/bin/busybox", ["sync"])


def main():
    c = connect(240)
    wait_for_state(c)
    CHECKS[START](c)
    on_the_stick(c)
    need(KEY not in "\n".join(printed) + open(FAKE_LOG).read(), "the key is in no program output and not in the fake's log")
    print(f"assist against the fake provider on V2, start {START}: checks passed")


if __name__ == "__main__":
    main()
