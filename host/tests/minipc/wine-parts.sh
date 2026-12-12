#!/usr/bin/env bash
# plan/guides/wine.md step 2b: the desk against a machine whose desktop draws and whose GPU Wine reaches.
# W63 WB: Wine's parts on real hardware, where 05-stage cannot go (no GPU, no desktop on the build host): a Direct3D
# 11 device through DXVK (64- and 32-bit) and a Direct3D 12 device through vkd3d-proton on the machine's GPU, an HTML
# document drawn by Wine's Gecko in the desktop, a .NET program of wine-mono. The probe programs are
# host/tests/wn/tools/parts-probe.c, built here with mingw-w64 and written to /data/home/1000/wn50 (D: in Wine),
# removed again at the end. By the desk over MCP, never a gate.
# Usage: bash host/tests/minipc/wine-parts.sh <host[:port]> --tls auto --token-file F
# proves: Wine on real hardware makes Direct3D 11 and 12 devices through DXVK and vkd3d-proton, draws HTML with Gecko and runs a .NET program on wine-mono
# run: minipc-hand
set -euo pipefail
cd "$(dirname "$0")/../../.."
OUT=target/wn/parts-device
mkdir -p "$OUT"
for t in x86_64-w64-mingw32-gcc i686-w64-mingw32-gcc; do command -v $t >/dev/null || { echo "RED: $t missing on this host"; exit 1; }; done
x86_64-w64-mingw32-gcc -O2 -Wall -Wextra -Werror -o "$OUT/probe64.exe" host/tests/wn/tools/parts-probe.c -lole32 -loleaut32 -luuid
i686-w64-mingw32-gcc -O2 -Wall -Wextra -Werror -o "$OUT/probe32.exe" host/tests/wn/tools/parts-probe.c -lole32 -loleaut32 -luuid
exec python3 -I host/tests/wn/wn_parts.py "$OUT" "$@"
