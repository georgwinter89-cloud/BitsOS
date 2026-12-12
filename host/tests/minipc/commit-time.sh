#!/bin/bash
# vs/80's commit budget on the real Mini-PC (Georg 28.11.2026: judged on the machine, QEMU checks only that the
# commits are right): 4 MiB into /data with fsync, alone and beside a Background reader of the stick; no commit over
# its budget (bitsvol.commit.slow). No screen needed, no setting changed. By the desk over MCP, never a gate.
# Usage: bash host/tests/minipc/commit-time.sh <host[:port]> --tls auto --token-file <F>
# What it does: commit_time.py.
# proves: no /data commit on the real machine is over its budget, alone and beside a Background reader of the stick
# run: minipc-hand
set -euo pipefail
cd "$(dirname "$0")/../../.."
exec python3 -I host/tests/minipc/commit_time.py "$@"
