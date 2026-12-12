#!/bin/bash
# rb/60's quiet storage stop on the real Mini-PC (Georg 28.11.2026: judged on the machine, QEMU checks only that
# the stop runs and names every layer). THIS RESTARTS THE MINI-PC: only with Georg's OK while he sits at it, said
# with --restart-now. The stop's lines come over the console mirror (CONFIG.TXT's mirror= to this machine) to V1's
# listener. By the desk over MCP, never a gate.
# Usage: bash host/tests/minipc/reboot-quiet.sh <host[:port]> --restart-now --tls auto --token-file <F>
# What it does: reboot_quiet.py.
# proves: on the real machine an MCP restart stops the storage quiet within its budget, and the machine comes back
# run: minipc-hand
set -euo pipefail
cd "$(dirname "$0")/../../.."
exec python3 -I host/tests/minipc/reboot_quiet.py "$@"
