#!/usr/bin/env bash
# slow
# WT (step 57a): the V2 half of the winetest comparison (v2.sh, wt_v2.py) end to end in QEMU with the staged Wine
# tree, beside the CachyOS half on the same items, then the comparison of both. In place of WineHQ's winetest it runs
# standin/winetest-standin.c (mingw-w64, as 20-cachyos-standin.sh builds it), one item per unit as the loop splits
# them: pass (files in %TEMP%), fail, crash (an access violation), sock (a TCP connection over 127.0.0.1). Checks:
# MCP's run is uid 1000 and the loop runs as that user (build rule 11), root's part typed at the console made the
# Windows folder, winetest and the loop came over whole (sha256), V2's rows are CachyOS's (passed, failed, crashed
# with 0xc0000005, passed), each item has its snapshots of /proc/bitsos/syscalls with the Wine ktest's ACCEPTED
# answers left out, the work folder came back, and the comparison finds no gap. The image is made afresh and removed
# when green. RED without the Wine stage or mingw-w64: a test that cannot run is not green (CONTRACTS §4).
# Port: lane range + 60 (MCP forward) and + 61 (the HTTP server for winetest), as v2.sh takes them.
# proves: the V2 half of the winetest comparison runs Windows test units as uid 1000 in QEMU through the staged Wine, brings every verdict and its unanswered calls back, and matches the CachyOS half on the same units
# run: fullrun
# vcpus: 4
# mem: 6G
set -uo pipefail
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
H=host/tests/wt
NAME=wt-30-standin
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/wt-30-v2-standin}"
rm -rf "$RUN_DIR"; mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
command -v x86_64-w64-mingw32-gcc >/dev/null || { echo "RED: x86_64-w64-mingw32-gcc missing on this host (pacman: mingw-w64-gcc)"; exit 1; }
LC_ALL=C x86_64-w64-mingw32-gcc -O1 -Wall -Wextra -Werror -o "$RUN_DIR/winetest-standin.exe" $H/standin/winetest-standin.c -lws2_32 \
  >"$RUN_DIR/build.log" 2>&1 || { cat "$RUN_DIR/build.log"; echo "RED: the stand-in does not build"; exit 1; }
fails=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi; }
cols() { awk -F'\t' 'NR > 1 { print $1, $2, $3, $4, $9 }' "$1" | sort; }

printf 'standin:pass\nstandin:fail\nstandin:crash\nstandin:sock\n' >"$RUN_DIR/list.txt"
# A kept image would make v2.sh go on with an old run.
rm -f "target/xtask/$NAME.img"
bash $H/v2.sh "$RUN_DIR/winetest-standin.exe" "$RUN_DIR/v2" "$RUN_DIR/list.txt" "$NAME" >"$RUN_DIR/v2.out" 2>&1; rc=$?
cat "$RUN_DIR/v2.out"
[ $rc = 0 ] || { echo "RED: v2.sh ended $rc (run folder $RUN_DIR/v2)"; exit 1; }
bash $H/cachyos.sh "$RUN_DIR/winetest-standin.exe" "$RUN_DIR/c" "$RUN_DIR/list.txt" >"$RUN_DIR/c.out" 2>&1; rc=$?
cat "$RUN_DIR/c.out"
[ $rc = 0 ] || { echo "RED: cachyos.sh ended $rc (run folder $RUN_DIR/c)"; exit 1; }
v=$RUN_DIR/v2/rows.tsv c=$RUN_DIR/c/rows.tsv
check "V2's run: uid 1000, root's part made the Windows folder, everything came over whole and went back" \
  '(for w in "MCP.s run is uid 1000" "root.s first start of the launcher made the Windows folder" "came over whole .sha256." "wt-loop.sh runs as uid 1000" "the work folder came back"; do grep -q "^ok: .*$w" "$RUN_DIR/v2.out" || exit 1; done)'
check "V2 ran every item: four units, one item each" '[ "$(tail -n +2 "$v" | wc -l)" = 4 ] && [ "$(awk -F"\t" "NR > 1 && \$1 == \$11" "$v" | wc -l)" = 4 ]'
check "V2's verdicts, counts and exit codes are CachyOS's (passed, failed, crashed 0xc0000005, passed)" \
  '[ "$(cols "$v")" = "$(cols "$c")" ] && [ "$(awk -F"\t" "\$1 == \"standin:crash\" { print \$2, \$9 }" "$v")" = "crashed -1073741819" ]'
check "each V2 item has its snapshots of /proc/bitsos/syscalls (CachyOS has none)" \
  '[ "$(awk -F"\t" "NR > 1 && \$12 == \"n/a\"" "$v" | wc -l)" = 0 ] && [ "$(awk -F"\t" "NR > 1 && \$12 != \"n/a\"" "$c" | wc -l)" = 0 ]'
check "the Wine ktest's ACCEPTED answers are left out of V2's unanswered calls (TIOCGWINSZ on a file, userfaultfd)" \
  '! cut -f12 "$v" | grep -Eq "ioctl 0x5413|enosys userfaultfd"'
python3 -I $H/wt_compare.py --cachyos "$c" --v2 "$v" --out "$RUN_DIR/cmp" >"$RUN_DIR/cmp.txt" 2>&1 || { cat "$RUN_DIR/cmp.txt"; echo "RED: wt_compare.py"; exit 1; }
check "the comparison of both halves finds no gap (pass and sock pass on both, fail and crash on neither)" \
  'grep -qx "gap 0, skipped-v2 0, flaky-v2 0, flaky-cachyos 0, both-pass 2, cachyos-not-pass 2, v2-missing 0" "$RUN_DIR/cmp.txt"'
if [ $fails != 0 ]; then echo "RED: $fails check(s) failed (run folder $RUN_DIR)"; exit 1; fi
rm -rf "$RUN_DIR/c/fake"
rm -f "target/xtask/$NAME.img"
echo "GREEN: the V2 half of the winetest comparison in QEMU, equal to the CachyOS half"
