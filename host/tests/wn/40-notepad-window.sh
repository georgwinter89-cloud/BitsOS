#!/usr/bin/env bash
# minipc: plan/guides/wine.md step 2 (the desk against a machine whose desktop draws: the Mini-PC, the Gaming-PC once its GPU draws)
# WN-1: Wine's Notepad and foot side by side in bitscomp on real hardware (QEMU has no GPU, so no bitscomp: DECISIONS
# 18.11.), checked by what the compositor knows, never by imitating the person at the screen (Georg 17.11.):
# wn_window.py starts both through `bitscomp ctl spawn`, waits for both windows in `ctl list`, reads Notepad's title
# and app id, takes `ctl shot` and finds more than one colour inside Notepad's frame, sees /dev/ntsync among the
# wineserver's files, then closes both. No regular run starts it.
# Usage: bash host/tests/wn/40-notepad-window.sh <host[:port]> --tls auto --token-file F
# proves: Wine's Notepad and foot open side by side in bitscomp on real hardware with titles, a drawn frame and /dev/ntsync, as the compositor knows them
set -euo pipefail
cd "$(dirname "$0")/../../.."
exec python3 -I host/tests/wn/wn_window.py "$@"
