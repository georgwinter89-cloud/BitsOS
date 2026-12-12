#!/bin/bash
# Step 57c on the real Mini-PC: one Windows program of plan/spec/windows-programme.md installed and used by its
# scripted check as uid 1000 through Wine (host/tests/wl/wl_check.py). Only a program Georg said yes to in that list,
# its installer pushed to the machine by the desk first; never a download, never QEMU. By the desk over MCP, never a
# gate. Each run adds one line to host/tests/wl/results.txt.
# Usage: bash host/tests/minipc/wl-check.sh <host[:port]> <id> --installer PATH --tls auto --token-file <F>
# proves: a listed Windows program installs and does its scripted work under Wine on the real machine, as uid 1000
# run: minipc-hand
set -euo pipefail
cd "$(dirname "$0")/../../.."
exec python3 -I host/tests/wl/wl_check.py "$@"
