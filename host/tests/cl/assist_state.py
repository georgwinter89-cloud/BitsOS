"""cl/30-assist's start states (W65-9): wave 64's rule lets only the page KI change an `ai.*` key, also for root and
full access, so the scenario cannot set the AI's settings while the machine runs. Each QEMU start reads its state
from a prepared settings/ai.toml on the test image instead, with the marker settings/MIGRATED that says the one-time
migrations are done (else the first start drops a stored `ai.level = "ask"` as an old default, settingsd
migrate.rs). The checks of each start are in assist_qemu_check.py.

Usage: assist_state.py <start> <fake port> <fake key> <out dir>   writes <out dir>/ai.toml and <out dir>/MIGRATED
       assist_state.py --list                                      the starts in the order cl/30 runs them
"""
import os
import sys

# settingsd migrate.rs: PRELOAD_ALL, EINS, DEFAULTS_ON.
MIGRATED = ["preload_all", "eins_level", "defaults_on"]

# The providers of every start except the fresh one: id, kind, address path (after the fake's host:port, or a
# helper's full path), model, place, whether a key is stored. `neu` is only a name on the list.
PROVIDERS = [
    ("a1", "anthropic", "", "claude-opus-5-5", "local", True),
    ("o1", "openai", "/v1", "gpt-rec", "local", True),
    ("g1", "gemini", "/v1beta", "gemini-rec", "local", True),
    ("l1", "openai_compatible", "/v1", "local-llama", "local", False),
    ("wolke", "anthropic", "", "claude-opus-5-5", "cloud", True),
    ("h1", "program", "/tmp/cl-helper", "egal", "local", False),
    ("h2", "program", "/tmp/cl-helper2", "egal", "local", False),
]
LISTED = [p[0] for p in PROVIDERS] + ["neu"]

# What each start sets beyond the providers, in the order cl/30 runs them. `fresh` writes no ai.toml: the image as
# built.
STARTS = {
    "fresh": None,
    "ask": {"ai.level": "ask", "ai.mcp.ask_tools": False, "ai.role.chat": "a1"},
    "auto": {"ai.level": "auto", "ai.mcp.ask_tools": False, "ai.role.chat": "a1"},
    "answer": {"ai.level": "answer", "ai.mcp.ask_tools": False, "ai.role.chat": "o1"},
    "lokal-ask": {"ai.level": "ask", "ai.mcp.ask_tools": False, "ai.local_only": True, "ai.role.chat": "wolke", "ai.role.chat_fallback": "h2"},
    "helper": {"ai.level": "ask", "ai.mcp.ask_tools": False, "ai.timeout_s": 3, "ai.role.chat": "h1", "ai.role.chat_fallback": "g1"},
    "lokal-auto": {"ai.level": "auto", "ai.mcp.ask_tools": False, "ai.local_only": True, "ai.role.chat": "wolke", "ai.role.chat_fallback": "h2"},
    "lokal-answer": {"ai.level": "answer", "ai.mcp.ask_tools": False, "ai.local_only": True, "ai.role.chat": "wolke", "ai.role.chat_fallback": "h2"},
    "lokal-net": {"ai.level": "ask", "ai.mcp.ask_tools": False, "ai.local_only": True, "ai.role.chat": "wolke", "ai.role.chat_fallback": "l1"},
    "lokal-none": {"ai.level": "ask", "ai.mcp.ask_tools": False, "ai.local_only": True, "ai.role.chat": "wolke"},
}


def toml_value(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    return '"' + v.replace("\\", "\\\\").replace('"', '\\"') + '"'


def provider_lines(pid, kind, address, model, place, key=None):
    """One provider's keys as the page KI stores them; `key` None stores none."""
    fields = [("kind", kind), ("address", address), ("model", model), ("place", place)] + ([("key", key)] if key is not None else [])
    return [f"ai.provider.{pid}.{f} = {toml_value(v)}" for f, v in fields]


def ai_toml(start, host, key):
    """The file settingsd reads at the start: flat dotted keys (settingsd tomlish.rs)."""
    lines = [f"ai.providers = {toml_value(', '.join(LISTED))}"]
    for pid, kind, path, model, place, keyed in PROVIDERS:
        address = path if kind == "program" else ("https" if place == "cloud" else "http") + f"://{host}{path}"
        lines += provider_lines(pid, kind, address, model, place, key if keyed else None)
    lines += [f"{k} = {toml_value(v)}" for k, v in STARTS[start].items()]
    return "\n".join(lines) + "\n"


def write_state(out, toml_text):
    """<out>/ai.toml and the marker <out>/MIGRATED, as settingsd finds them in settings/ on the stick."""
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "ai.toml"), "w") as f:
        f.write(toml_text)
    with open(os.path.join(out, "MIGRATED"), "w") as f:
        f.write("\n".join(MIGRATED) + "\n")


def main():
    if sys.argv[1:] == ["--list"]:
        print(" ".join(STARTS))
        return
    start, port, key, out = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]
    if start not in STARTS or STARTS[start] is None:
        raise SystemExit(f"RED: no prepared state for start {start!r}")
    # The key is in the file only, as on Georg's stick; nothing of it goes to the output.
    write_state(out, ai_toml(start, f"10.0.2.2:{port}", key))


if __name__ == "__main__":
    main()
