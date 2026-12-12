# Shared by the scenarios that answer bitsinstall's console dialog through QEMU's USB keyboard (sourced, not a
# scenario itself): host/tests/mcp/98-console.sh, host/tests/pc/80-gp-round.sh.

# The code of the newest console dialog in serial log $1 ("tippe den Code  A B C D  ("), in lower case.
dialog_code() {
    grep -ao "tippe den Code  [A-Z ]*  (" "$1" | tail -1 | sed -e 's/tippe den Code  //' -e 's/  (//' -e 's/ //g' | tr 'A-Z' 'a-z'
}

# Types $2 on the guest's USB keyboard through the QMP socket $1, on V2's German layout ("\n" is Enter).
qmp_typed() {
    python3 -I "$(dirname "${BASH_SOURCE[0]}")/../mcp/qmp_type.py" "$1" "$2"
}

# Waits until serial log $1 holds the fixed string $2 more than $3 times, at most $4 s; status 1 if it never does.
wait_more() {
    local i
    for i in $(seq 1 $(( $4 * 2 ))); do
        [ "$(grep -acF -- "$2" "$1" || true)" -gt "$3" ] && return 0
        sleep 0.5
    done
    return 1
}
