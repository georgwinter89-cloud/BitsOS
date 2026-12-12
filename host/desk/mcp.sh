#!/bin/bash
# One MCP call to a machine:  bash host/desk/mcp.sh <machine> <tool> [json] [timeout_s]
# As the desk's m.sh did for the Mini-PC; the address, token file and TLS folder come from the desk's machine file
# (<MACHINE>_HOST, MCP_TOKEN_FILE, MCP_TLS_DIR; see desk.env.example).
set -euo pipefail
. "$(dirname "$0")/lib.sh"

[ $# -ge 2 ] && [ $# -le 4 ] || die "usage: bash host/desk/mcp.sh <machine> <tool> [json] [timeout_s]"
machine=$1 tool=$2 json=${3:-'{}'} limit=${4:-30}
[[ $machine =~ ^[a-z0-9]+$ ]] || die "the machine '$machine' is not lower-case letters and digits"
[[ $limit =~ ^[1-9][0-9]*$ ]] || die "the timeout '$limit' is not a number of seconds"
hostkey=${machine^^}_HOST
desk_config "$hostkey" MCP_TOKEN_FILE MCP_TLS_DIR
exec timeout "$limit" node "$DESK_HERE/../mcp/mcp-call.mjs" "${!hostkey}" "$tool" "$json" --token-file "$MCP_TOKEN_FILE" --tls "$MCP_TLS_DIR"
