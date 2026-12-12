#!/bin/bash
# An image onto a machine over MCP:  bash host/desk/install.sh <machine> <worktree> <name>
# Pushes the image's bitscomp-gpu, then installs its generation (SYS/1) and reboots the machine, as the desk's
# inst-wNN.sh copies did. This touches the real machine: only when Georg sits at it and said yes. The machine's
# address, the desk's own address and the MCP token file come from the desk's machine file (desk.env.example), never
# from git: <MACHINE>_HOST (e.g. MINIPC_HOST for minipc), DESK_BIND, MCP_TOKEN_FILE.
set -euo pipefail
. "$(dirname "$0")/lib.sh"
desk_only

[ $# -eq 3 ] || die "usage: bash host/desk/install.sh <machine> <worktree> <name>"
machine=$1 name=$3
wt=$(cd "$2" 2>/dev/null && pwd) || die "no worktree $2"
[[ $machine =~ ^[a-z0-9]+$ ]] || die "the machine '$machine' is not lower-case letters and digits"
hostkey=${machine^^}_HOST
desk_config "$hostkey" DESK_BIND MCP_TOKEN_FILE
host=${!hostkey}
[ -f "$MCP_TOKEN_FILE" ] || die "the token file that MCP_TOKEN_FILE names is missing"
esp=$wt/target/xtask/esp-$name/BITSOS2
[ -d "$esp/SYS/1" ] || die "no generation $esp/SYS/1: build it first (host/desk/build.sh)"
[ -f "$esp/bin/bitscomp-gpu" ] || die "no $esp/bin/bitscomp-gpu in the image"
mcp=$DESK_HERE/../mcp
step "push bitscomp-gpu to $machine" node "$mcp/push.mjs" "$host" --file "$esp/bin/bitscomp-gpu" --to /boot/BITSOS2/bin/bitscomp-gpu \
	--bind "$DESK_BIND" --port 8774 --tls auto --token-file "$MCP_TOKEN_FILE"
step "install the generation of $name on $machine and reboot it" node "$mcp/install.mjs" "$host" --bundle "$esp/SYS/1" \
	--bind "$DESK_BIND" --port 8773 --tls auto --reboot --token-file "$MCP_TOKEN_FILE"
echo "desk: $name installed on $machine; it reboots"
