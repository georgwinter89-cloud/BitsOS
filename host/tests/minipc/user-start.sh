#!/bin/bash
# WZ (wave 61, build rule 11): the big foreign programs (Brave, LibreOffice, Wine, Steam, vkQuake) as the
# normal user on the Mini-PC without a screen: `run` (uid 1000) starts each launcher's `--check` from the guides,
# and its exit code, stderr and the lines it must print are checked (uid-foreign.txt). They never go into QEMU
# (testregel); the desk runs this over MCP, never a gate. The same checker as QEMU's ab/40-user-start: user_start.py.
# Usage: bash host/tests/minipc/user-start.sh <host[:port]> --tls auto --token-file <F>
# proves: the big foreign programs' checks started as uid 1000 on the real machine end with exit 0 and the lines their guides name, without a crash or a refusal on stderr
# run: minipc-hand
set -euo pipefail
cd "$(dirname "$0")/../../.."
host="${1:?the machine: <host[:port]> --tls auto --token-file <F>}"
shift
exec python3 -I host/tests/ab/user_start.py "$host" host/tests/minipc/uid-foreign.txt "$@"
