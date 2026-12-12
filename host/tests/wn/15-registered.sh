#!/usr/bin/env bash
# WN-0: the syscalls Wine called on CachyOS (host/tests/wn/ref, strace -f of WN-0: console programs and Notepad on a
# private compositor) against V2's registrations, with BR-1's checker. Host only, about a second. Unregistered on
# purpose (plan/spec/programs.md §7): rseq (glibc falls back), userfaultfd (Wine's write watches fall back to
# mprotect), set_thread_area (32-bit code calls it through int 0x80, which V2 answers in crates/syscall/src/ldt.rs).
# proves: every syscall Wine called on Linux is registered in V2, apart from the three left out on purpose
# run: gate
# vcpus: 0
# mem: 0
set -euo pipefail
ROOT=${BITSOS_ROOT:-$(cd "$(dirname "$0")/../../.." && pwd)}
exec python3 -I "$ROOT/host/tests/br/tools/check-registered.py" "$ROOT" Wine host/tests/wn/ref rseq,userfaultfd,set_thread_area \
  wn0-console.txt wn0-notepad.txt
