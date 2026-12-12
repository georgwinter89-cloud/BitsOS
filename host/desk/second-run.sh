#!/bin/bash
# Whether a second full run is due:  bash host/desk/second-run.sh <gate-commit> <head>   (in a checkout of the repo)
# A second full run is due when the fixes after the gate changed product code (DECISIONS "Wave 53 without its full
# gate"); changed tests are run again alone. The judgement is the desk crate's (host/desk/src): a Rust file counts as
# test only where its changed lines lie inside #[test]/#[cfg(test)] code or a test module, anything unsure is product.
# Exit 0: not due, 10: due, 2: cannot say.
set -euo pipefail
. "$(dirname "$0")/lib.sh"

[ $# -eq 2 ] || die "usage: bash host/desk/second-run.sh <gate-commit> <head>"
git rev-parse --show-toplevel >/dev/null 2>&1 || die "run it inside a checkout of the repository"
st=0
cargo run --quiet --offline --manifest-path "$DESK_HERE/Cargo.toml" --bin desk -- second-run "$1" "$2" || st=$?
case $st in
0 | 10 | 2) exit "$st" ;;
*) die "the desk tool failed to build or run (exit $st): no verdict" ;;
esac
