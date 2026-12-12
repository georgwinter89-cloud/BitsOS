# The pids listed in file $1 that still run (neither gone nor a zombie), one per line, as the real pidof answers:
# the launcher test's fake pidof (br/20-launcher.sh) runs this with BusyBox sh. Not a scenario.
[ -r "$1" ] || exit 0
for p in $(cat "$1"); do
  kill -0 "$p" 2>/dev/null && ! grep -q '^State:[[:space:]]*Z' "/proc/$p/status" 2>/dev/null && echo "$p"
done
exit 0
