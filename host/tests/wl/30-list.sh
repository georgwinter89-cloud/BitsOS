#!/bin/bash
# Step 57c (wave 63): the list of Windows programs for Georg (plan/spec/windows-programme.md) and its Mini-PC
# checker (wl_check.py, run by the desk on the machine, never here). wl_selftest.py reads the real list with
# wl_list.py, refuses a broken copy for each of the list's rules, checks the fixtures' formats and wl_check.py's
# verdicts against a stand-in for the Mini-PC's MCP (host/tests/minipc/selftest.py's). Host only: no QEMU, no
# ports, no hardware, nothing downloaded.
# proves: the Windows programs' list keeps its rules (maker's own pages, fixed words, one block per program) and the checker turns every wrong answer of a machine red
# run: fullrun
# vcpus: 0
# mem: 0
set -euo pipefail
ROOT="${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
cd "$ROOT"
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/wl-30-list}"
mkdir -p "$RUN_DIR"
# The list wl_list.py reads (named here too, so `cargo xtask affected` sends a change of it to this scenario).
LIST=plan/spec/windows-programme.md
[ -f "$LIST" ] || { echo "RED: no $LIST"; exit 1; }
if python3 -I host/tests/wl/wl_selftest.py "$RUN_DIR" | tee "$RUN_DIR/selftest.txt"; then
    echo "GREEN"
else
    echo "RED: the list of Windows programs ($LIST) or its checker (see $RUN_DIR/selftest.txt)"
    exit 1
fi
