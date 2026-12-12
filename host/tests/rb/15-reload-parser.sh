#!/bin/bash
# RB-fl: the reload scenario's late checks (CONFIG, TSC re-check) read the new kernel's log over MCP. This checks
# their parsing offline against canned `log` answers in klogd's format, in seconds, so a format change shows without
# a Reload boot (20-reload.sh). reload-parse-check.mjs: which reload_info answers reload.mjs takes for a new start (an
# error or a text without the counter never does; gx/10-boot's W61 red), against the kernel's own format strings.
# proves: the reload scenario's late checks parse canned log answers in klogd's format right, and reload.mjs takes only a new Reload counter for the new start, offline
# run: gate
# vcpus: 0
# mem: 0
set -eu
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
python3 -I host/tests/rb/reload_scenario.py --selftest
node host/tests/rb/reload-parse-check.mjs
