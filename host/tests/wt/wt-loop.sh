#!/bin/sh
# helper: cachyos.sh and v2.sh run it, on both sides under BusyBox's sh
# WT (step 57a): runs winetest once per line of WORK/list.txt (a module, or module:unit), one item at a time, so the
# snapshots of V2's unanswered calls (/proc/bitsos/syscalls) before and after an item belong to it alone. Each item
# leaves WORK/items/<item, ':' as '@'>/: report.txt (winetest -o), out.txt (Wine's output), sys-before.txt and
# sys-after.txt (where the snapshot file exists), quiet (seconds, when it was ended for silence) and rc, written last:
# an item with rc is done and a second run of the loop skips it, so a cut-off run goes on where it stopped.
# winetest ends a unit itself after its own limit (code 258); this loop ends an item only when neither its report nor
# its output grew for QUIET seconds (build rule 9: no progress, not a budget), or when both together passed CAP bytes
# (a unit that keeps printing would fill the disk, the host's or V2's data volume; then `big` holds the size), then
# ends the Windows folder's wineserver with WT_KILL, so the next item starts clean. A signal (INT, TERM) ends the item's
# own launcher and watchdog by PID, runs WT_KILL and leaves the item without rc, so a second call runs it again.
# An item "-" is winetest's whole set in one call (the run that finds the units). Without a test name winetest refuses
# to run noninteractive unless it has a contact address (-m; programs/winetest/main.c of Wine 11.22); -o never submits
# the report, so a reserved address (RFC 2606's .invalid) stands in.
# Usage: wt-loop.sh WORK WINETEST TAG QUIET
#   WT_WINE   the launcher, as a command line ("sh /boot/BITSOS2/bin/wine"); it gets --console and winetest's arguments
#   WT_KILL   ends the Windows folder's wineserver (wineserver -k)
#   WT_SYSCALLS  the counters to snapshot (default /proc/bitsos/syscalls; absent on CachyOS: no snapshots)
set -u
WORK=$1 EXE=$2 TAG=$3 QUIET=$4
SYS=${WT_SYSCALLS:-/proc/bitsos/syscalls}
STEP=5
CAP=268435456
cd "$WORK" || { echo "wt: no work folder $WORK"; exit 1; }
[ -s list.txt ] || { echo "wt: no list.txt in $WORK"; exit 1; }
[ -n "${WT_WINE:-}" ] && [ -n "${WT_KILL:-}" ] || { echo "wt: WT_WINE and WT_KILL must name the launcher and the server's end"; exit 1; }
case $QUIET in '' | *[!0-9]*) echo "wt: QUIET '$QUIET' is no number of seconds"; exit 1 ;; esac
total=$(grep -c . list.txt)
[ "$total" -gt 0 ] || { echo "wt: list.txt in $WORK names no item"; exit 1; }
n=0 done_now=0 item= pid= dog=
grow() {
  s=0
  for f in "$1/report.txt" "$1/out.txt"; do [ ! -f "$f" ] || s=$((s + $(stat -c %s "$f"))); done
  echo $s
}
stop() {
  [ -z "$pid" ] || kill -TERM $pid 2>/dev/null
  [ -z "$dog" ] || kill $dog 2>/dev/null
  # shellcheck disable=SC2086 # WT_KILL is a command line
  $WT_KILL >/dev/null 2>&1 </dev/null
  echo "wt: stopped by a signal in item $item; a second call runs it again"
  exit "$1"
}
trap 'stop 130' INT
trap 'stop 143' TERM
while IFS= read -r item; do
  [ -n "$item" ] || continue
  n=$((n + 1))
  d=items/$(echo "$item" | tr ':' '@')
  [ ! -f "$d/rc" ] || continue
  rm -rf "$d"
  mkdir -p "$d" || { echo "wt: cannot make $d"; exit 1; }
  [ ! -r "$SYS" ] || cat "$SYS" >"$d/sys-before.txt"
  t0=$(date +%s)
  set -- -m none@invalid
  [ "$item" = - ] || set -- "$item"
  # shellcheck disable=SC2086 # WT_WINE is a command line
  $WT_WINE --console "$EXE" -c -t "$TAG" -o "$d/report.txt" "$@" >"$d/out.txt" 2>&1 </dev/null &
  pid=$!
  (
    last=-1 still=0
    while sleep $STEP; do
      now=$(grow "$d")
      if [ "$now" = "$last" ]; then still=$((still + STEP)); else still=0 last=$now; fi
      if [ "$now" -gt $CAP ]; then echo "$now" >"$d/big"
      elif [ $still -ge "$QUIET" ]; then echo $still >"$d/quiet"
      else continue; fi
      kill -TERM $pid 2>/dev/null
      sleep $STEP
      kill -KILL $pid 2>/dev/null
      exit 0
    done
  ) &
  dog=$!
  wait $pid
  rc=$?
  kill $dog 2>/dev/null
  wait $dog 2>/dev/null
  pid= dog=
  if [ -f "$d/quiet" ] || [ -f "$d/big" ]; then
    # shellcheck disable=SC2086
    $WT_KILL >>"$d/out.txt" 2>&1 </dev/null
  fi
  [ ! -r "$SYS" ] || cat "$SYS" >"$d/sys-after.txt"
  echo $rc >"$d/rc.new" && mv "$d/rc.new" "$d/rc"
  done_now=$((done_now + 1))
  why=
  [ ! -f "$d/quiet" ] || why=", ended after $(cat "$d/quiet") s of silence"
  [ ! -f "$d/big" ] || why=", ended at $(cat "$d/big") bytes of output"
  echo "wt: $n/$total $item rc=$rc $(($(date +%s) - t0)) s$why"
done <list.txt
echo "wt: done: $done_now item(s) now, $total in the list"
