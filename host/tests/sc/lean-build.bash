# Shared by the sc/ scenarios that build kernel crates for the kernel target in a target dir of their own (so the
# gate's target is not rebuilt), checking that each build has no warning (CONTRACTS §4: no warning in any cfg the
# gate builds). Sourced after `cd "$BITSOS_ROOT"`, with RUN set; defines ok, bad (which sets fail=1) and
# lean_build.

fail=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fail=1; }

# RUSTFLAGS replaces the target rustflags of .cargo/config.toml, so they are taken from there.
KERNEL_RUSTFLAGS=$(sed -n '/^\[target\.x86_64-unknown-none\]/,/^\]/p' .cargo/config.toml | grep -v '^ *#' \
    | grep -o '"[^"]*"' | tr -d '"' | tr '\n' ' ')
case "$KERNEL_RUSTFLAGS" in
    *code-model=kernel*) ;;
    *) echo "FAIL no kernel target rustflags found in .cargo/config.toml"; exit 1 ;;
esac

# lean_build <label> <target dir name> <package[+features]> <artifact> <extra rustflags> [VAR=value ...]: builds
# <package> (with the comma-separated features after a `+`) in release for the kernel target into target/<dir name>
# (with the environment given after the flags) and copies <artifact> (a file of its release dir) to
# $RUN/<dir name>-<artifact>. Reports under <label>. Cargo's messages (JSON, one per line) land in
# $RUN/build-<dir name>.json, the compiler's text in $RUN/build-<dir name>.txt.
lean_build() {
    local label="$1" name="$2" pkg="${3%%+*}" art="$4" extra="$5"
    local features=()
    [ "$pkg" = "$3" ] || features=(--features "${3#*+}")
    shift 5
    local dir="$BITSOS_ROOT/target/$name" log="$RUN/build-$name.txt"
    if env "$@" CARGO_TARGET_DIR="$dir" RUSTFLAGS="$KERNEL_RUSTFLAGS $extra" \
        cargo build -q -p "$pkg" "${features[@]}" --target x86_64-unknown-none --release \
        --message-format=json-render-diagnostics > "$RUN/build-$name.json" 2> "$log"; then
        cp "$dir/x86_64-unknown-none/release/$art" "$RUN/$name-$art"
        ok "$label builds"
        if grep -q '^warning' "$log"; then
            bad "$label builds with warnings ($(basename "$log"))"
            grep -A3 '^warning' "$log" | head -20
        else
            ok "$label builds without a warning"
        fi
    else
        bad "$label does not build ($(basename "$log"))"
        tail -20 "$log"
    fi
}
