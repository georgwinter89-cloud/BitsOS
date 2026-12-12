#!/bin/bash
# An image for the hardware round:  bash host/desk/build.sh <worktree> <name>
# The release image as the desk's build-wNN.sh copies made it since generation 162 (normal system, ktests registered,
# no ktest runner): lean, fat LTO, one codegen unit, at nice 19, without the desk shell's display, update test key
# or root (envlib.sh); then the kernel's debug info stripped. The kernel's
# rustflags are the ones in .cargo/config.toml (the copies repeated them by hand in an environment variable, which
# only replaced them with the same words). The image lands in <worktree>/target/xtask/esp-<name>/BITSOS2.
set -euo pipefail
. "$(dirname "$0")/lib.sh"

[ $# -eq 2 ] || die "usage: bash host/desk/build.sh <worktree> <name>"
wt=$(cd "$1" 2>/dev/null && pwd) || die "no worktree $1"
name=$2
[[ $name =~ ^[a-z0-9][a-z0-9-]*$ ]] || die "the image name '$name' is not lower-case letters, digits and dashes"
[ -d "$DESK_SYSROOT" ] || die "the musl sysroot $DESK_SYSROOT is missing"
echo "desk: image $name from $wt at $(git -C "$wt" rev-parse --short HEAD) ($(git -C "$wt" log -1 --format=%s))"
cd "$wt"
desk_clean_env
step "build the image $name" nice -n 19 env CARGO_TARGET_DIR="$wt/target" V2_LEAN=1 V2_SYSROOT="$DESK_SYSROOT" \
	CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 cargo xtask image --name "$name" --release
step "strip the kernel's debug info" objcopy --strip-debug "$wt/target/xtask/esp-$name/BITSOS2/SYS/1/KERNEL"
echo "desk: image $name built: $wt/target/xtask/esp-$name/BITSOS2"
