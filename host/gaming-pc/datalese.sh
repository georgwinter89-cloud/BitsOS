#!/bin/bash
# Reads one folder of BitsOS's data area (/data) under CachyOS, read only (Georg 25.11.2026: a round's journal read
# on the Gaming-PC itself). The partition is named by its PARTUUID and must be on the Lexar and not mounted; the
# reader (fs-ext4's ignored test `copy_out`, built as the user) opens it read-only as root, over a device that
# refuses every write, and copies the folder into OUT, which then belongs to the user again.
#
#   bash host/gaming-pc/datalese.sh PARTUUID PATH OUT      e.g. PATH=system/journal
#
# The journal copy is then read with the journal's own query:
#   <bitsjournal> query --dir OUT boot=... subsystem=gx max=2000
set -eu
if [ $# -ne 3 ]; then
	echo "usage: bash host/gaming-pc/datalese.sh PARTUUID PATH OUT" >&2
	exit 2
fi
uuid=$1 path=$2 out=$3
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
dev=/dev/disk/by-partuuid/$uuid
if [ ! -b "$dev" ]; then
	echo "datalese: no partition with PARTUUID $uuid" >&2
	exit 1
fi
part=$(readlink -f "$dev")
disk=$(lsblk -no PKNAME "$part")
model=$(lsblk -dno MODEL "/dev/$disk")
case "$model" in
*Lexar*) ;;
*)
	echo "datalese: $part is on \"$model\", not on the Lexar: refused" >&2
	exit 1
	;;
esac
bs=$(cat "/sys/class/block/$disk/queue/logical_block_size")
if findmnt -S "$part" > /dev/null; then
	echo "datalese: $part is mounted: refused" >&2
	exit 1
fi
bin=$(cd "$ROOT" && cargo test -q -p fs-ext4 --lib --no-run --message-format=json 2> /dev/null |
	python3 -I -c 'import json,sys
for l in sys.stdin:
    m = json.loads(l)
    if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == "fs_ext4" and m.get("executable"):
        print(m["executable"])')
if [ -z "$bin" ] || [ ! -x "$bin" ]; then
	echo "datalese: the reader did not build (cargo test -p fs-ext4 --lib --no-run)" >&2
	exit 1
fi
mkdir -p "$out"
echo "datalese: $part on $model ($bs-byte blocks), /data/$path -> $out (read only; sudo asks for the password)"
status=0
sudo env BITSDATA_SRC="$part" BITSDATA_BS="$bs" BITSDATA_PATH="$path" BITSDATA_OUT="$out" "$bin" --ignored --exact tests::datalese::copy_out --nocapture --test-threads 1 || status=$?
sudo chown -R "$(id -u):$(id -g)" "$out"
exit $status
