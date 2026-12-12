#!/usr/bin/env bash
# WN-1: the `wine` launcher (user/ports/wine-launcher/bitsos/wine) under BusyBox's sh on the build host, with a fake
# tree (a fake bin/wine that records its uid, arguments, environment and the drive letters it found, and on
# `wineboot --init` the letters it found and a registry, Wine's z:, com1 and a device guess d::), a fake ld.so, a fake desktop (a process with
# XDG_RUNTIME_DIR and a socket), fake mount tables and a fake pidof. Checks --check, every refusal's one German line,
# the wait for the data volume, the run folder, the environment, root's hand-over, the first start's order (the
# drive letters, wineboot, the server's end, the letters again, the ready mark, then the program) and a first start
# that did not finish running again, the drive letters through the real drive-map program `laufwerke` (built here
# for the host; c: and d:, z:, stale letters and device guesses gone, Wine's other entries kept, an old prefix of Wine's
# own put right with nothing lost, a refusal of the program stops the start, root's start runs it as uid 1000; its
# own refusals are host tests of user/lib/laufwerke), the exit code and SIGTERM; W53: the folder prepared without a
# window (`--prepare` after the desktop's first picture, in the Background class; nothing without a tree or a data
# volume; again for a changed tree; root hands over before it opens a file), one preparation at a time (a start waits
# for a running one, not for a zombie, for the Wine of a killed one, prepares a new folder itself, wineboot never with
# the desktop's display); W63: the tree's parts (Mono, Gecko, DXVK, vkd3d-proton, Carlito, Caladea) are checked, shown
# to Wine (Gecko's links and paths, Mono's path and registration, after wineboot and before the server's end), DXVK's
# and vkd3d-proton's DLLs are copied into the folder (a DLL there that is neither Wine's own nor the tree's is kept
# once beside it), the ready mark names the tree's parts and a folder of an older tree is set up again, root's start
# does the parts' file work through the hand-over, a failed registration stops the start.
# Host only, a few seconds, no Wine, no QEMU.
# proves: the wine launcher checks its tree, refuses plainly, sets drive letters through laufwerke, hands root over, and prepares the folder once without a window
# run: gate
# vcpus: 0
# mem: 0
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
wt=${BITSOS_ROOT:-$(cd "$here/../../.." && pwd)}
R=${BITSOS_RUN_DIR:-$wt/target/wn/launcher}/fake
L=$wt/user/ports/wine-launcher/bitsos/wine
BB=$wt/user/ports/busybox/out/busybox
[ -x "$BB" ] || { echo "RED: no BusyBox build ($BB): user/sysroot/build.sh and user/ports/busybox/build.sh"; exit 1; }
command -v python3 >/dev/null || { echo "RED: python3 missing (the fake desktop's socket)"; exit 1; }
rm -rf "$R"; mkdir -p "$R/bin" "$R/rootbin" "$R/userbin" "$R/xdg" "$R/tmp" "$R/user" "$R/data/home" "$R/datafat" "$R/stick"
# The drive-map program as the launcher runs it (static on BitsOS, for the host here).
LWT=$wt/target/user-host
(cd "$wt/user" && env -u CARGO_TARGET_DIR -u RUSTUP_TOOLCHAIN cargo build -q --offline --release -p laufwerke --target-dir "$LWT") \
  >"${R%/fake}/laufwerke-build.log" 2>&1 || { echo "RED: laufwerke does not build (${R%/fake}/laufwerke-build.log)"; exit 1; }
fails=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; echo "     output: $(tr '\n' '|' <"$R/out")"; fi; }
pids=
trap 'for p in $pids; do kill "$p" 2>/dev/null; done' EXIT
. "$wt/host/tests/lib-wait.bash"

"$BB" --install -s "$R/bin" 2>/dev/null || { for a in $("$BB" --list); do ln -sf "$BB" "$R/bin/$a"; done; }
rm -f "$R/bin/pidof"
printf '#!%s sh\n[ "$1" = bitscomp ] && [ -n "$FAKE_BITSCOMP" ] && echo "$FAKE_BITSCOMP"\n[ "$1" = wineserver ] && exec %s pidof wineserver\nexit 0\n' "$BB" "$BB" >"$R/bin/pidof"
# Root's tools: id says 0; chown succeeds (the build host's user cannot give files away); chpst is chpst.ok when a
# check wants the hand-over to work.
printf '#!%s sh\necho "${FAKE_UID:-0}"\n' "$BB" >"$R/rootbin/id"
printf '#!%s sh\nexit 0\n' "$BB" >"$R/rootbin/chown"
# After the hand-over id says 1000 also in a cleared environment (Wine's, and the launcher that root's --prepare starts
# as uid 1000 again).
printf '#!%s sh\necho 1000\n' "$BB" >"$R/userbin/id"
# chpst.ok records each command it hands over (root's file work in uid 1000's folders must go through it).
printf '#!%s sh\n[ "$1" = -u ] && shift 2 && echo "$*" >>"%s/chpst-calls" && FAKE_UID=1000 PATH="%s" WINE_PATH="%s" exec "$@"\nexit 111\n' "$BB" "$R" "$R/userbin:$R/bin" "$R/userbin:$R/bin" >"$R/rootbin/chpst.ok"
# laufwerke: records the uid it runs as and its command, then is the real program.
printf '#!%s sh\necho "$(id -u) laufwerke $1" >>"%s/lw-calls"\nexec %s "$@"\n' "$BB" "$R" "$LWT/release/laufwerke" >"$R/bin/laufwerke"
# bitscomp ctl boot: what $R/boot-answer says (the desktop's first picture or not yet); chrt: records, then is chrt.
printf '#!%s sh
[ "$1 $2 $4" = "ctl --socket boot" ] && echo "$3 $(cat "%s/boot-answer" 2>/dev/null)" >>"%s/ctl-calls" && exec cat "%s/boot-answer"
exit 1
' "$BB" "$R" "$R" "$R" >"$R/bin/bitscomp"
echo "boot.desktop_ready ms=900 renderer=gles" >"$R/boot-answer"
rm -f "$R/bin/chrt"
printf '#!%s sh
echo "chrt $*" >>"%s/chrt-calls"
exec %s chrt "$@"
' "$BB" "$R" "$BB" >"$R/bin/chrt"
chmod +x "$R/bin/pidof" "$R/rootbin/id" "$R/userbin/id" "$R/rootbin/chown" "$R/rootbin/chpst.ok" "$R/bin/laufwerke" "$R/bin/bitscomp" "$R/bin/chrt"

T=$R/mnt/BITSOS2/wine
U=$T/lib/wine/x86_64-unix
mkdir -p "$U" "$T/bin" "$T/lib/wine/x86_64-windows" "$T/lib/wine/i386-windows" "$T/share/wine/nls" "$T/share/wine/fonts" \
  "$T/etc/fonts" "$T/fonts"
for f in ntdll.so win32u.so winewayland.so winealsa.so wine-preloader; do : >"$U/$f"; done
for f in ntdll.dll wineboot.exe explorer.exe notepad.exe winewayland.drv wow64cpu.dll; do : >"$T/lib/wine/x86_64-windows/$f"; done
for f in ntdll.dll kernel32.dll; do : >"$T/lib/wine/i386-windows/$f"; done
for f in share/wine/wine.inf share/wine/nls/l_intl.nls share/wine/fonts/tahoma.ttf etc/fonts/fonts.conf fonts/LiberationSans-Regular.ttf \
    fonts/Carlito-Regular.ttf fonts/Caladea-Regular.ttf; do
  : >"$T/$f"
done
# W63: the parts as stage-parts.sh puts them (each DLL's text names its file, so a copy is told from its neighbour).
MONO=$T/share/wine/mono/wine-mono-11.3.0 GECKO=$T/share/wine/gecko/wine-gecko-2.47.4
mkdir -p "$MONO/support" "$GECKO-x86_64" "$GECKO-x86" "$T/dxvk/x64" "$T/dxvk/x32" "$T/vkd3d-proton/x64" "$T/vkd3d-proton/x86"
: >"$MONO/support/winemono-support.msi"; : >"$GECKO-x86_64/xul.dll"; : >"$GECKO-x86/xul.dll"
# The DLL lists are the launcher's own; the literal WINEDLLOVERRIDES below pins them.
DXVK=$(sed -n 's/^DXVK_DLLS="\(.*\)"$/\1/p' "$L") VKD3D=$(sed -n 's/^VKD3D_DLLS="\(.*\)"$/\1/p' "$L")
[ -n "$DXVK" ] && [ -n "$VKD3D" ] || { echo "RED: no DXVK_DLLS or VKD3D_DLLS in $L"; exit 1; }
for d in $DXVK; do echo "dxvk x64 $d" >"$T/dxvk/x64/$d.dll"; echo "dxvk x32 $d" >"$T/dxvk/x32/$d.dll"; done
for d in $VKD3D; do echo "vkd3d x64 $d" >"$T/vkd3d-proton/x64/$d.dll"; echo "vkd3d x86 $d" >"$T/vkd3d-proton/x86/$d.dll"; done
printf 'wine 11.22-1.1 wine.pkg\nwine-mono 11.3.0-1 m.pkg\nwine-gecko 2.47.4-2 g.pkg\nttf-carlito 20230509-2 c.pkg\nttf-caladea 20200113-4 a.pkg\ndxvk 3.2 d.tgz\nvkd3d-proton 3.1 v.tzst\n' >"$T/VERSION.txt"
cat >"$T/bin/wine" <<EOF
#!$BB sh
# The preparation's registry and registration calls (W63) in a list of their own, with whether wineboot made the
# registry before them.
case "\$1" in reg|regsvr32)
  echo "\$(id -u) \$* \$([ -e "\$WINEPREFIX/system.reg" ] && echo after-wineboot)" >>"$R/parts-calls"
  [ ! -e "$R/regfail" ] || exit 5
  exit 0 ;;
esac
echo "\$(id -u) \$*" >>"$R/calls"
if [ "\$1" = wineboot ]; then
  mkdir -p "\$WINEPREFIX/drive_c/windows/system32/gecko/plugin" "\$WINEPREFIX/drive_c/windows/syswow64"
  env | sort >"$R/boot-env.txt"
  while [ -e "$R/slow" ]; do sleep 0.1; done
  [ ! -e "$R/bootfail" ] || exit 3
  # Wine's own mark of the tree it set the folder up with (wineboot's .update-timestamp: wine.inf's time, a Windows
  # line end).
  printf '%s\r\n' "\$(stat -c %Y "$T/share/wine/wine.inf")" >"\$WINEPREFIX/.update-timestamp"
  (cd "\$WINEPREFIX/dosdevices" && for e in *; do echo "\$e \$(readlink "\$e")"; done) >"$R/dd-boot.txt"
  [ -e "$R/noreg" ] || [ -s "\$WINEPREFIX/system.reg" ] || : >"\$WINEPREFIX/system.reg"
  ln -s / "\$WINEPREFIX/dosdevices/z:" && ln -s /dev/sr0 "\$WINEPREFIX/dosdevices/d::" && ln -sf /dev/ttyS0 "\$WINEPREFIX/dosdevices/com1"
  exit 0
fi
env | sort >"$R/env.txt"
(cd "\$WINEPREFIX/dosdevices" && for e in *; do echo "\$e \$(readlink "\$e")"; done) >"$R/dd.txt"
if [ -e "$R/hold" ]; then
  trap 'echo term >"$R/term"; exit 143' TERM
  : >"$R/trapped"
  while [ -e "$R/hold" ]; do sleep 0.1; done
fi
exit \$(cat "$R/rc" 2>/dev/null || echo 0)
EOF
printf '#!%s sh\n[ "$1" = -w ] && { echo "$(id -u) wineserver -w" | tee -a "%s/parts-calls" >>"%s/calls"; exit 0; }\nexit 1\n' "$BB" "$R" "$R" >"$T/bin/wineserver"
# ld.so --library-path DIRS --list FILE: one library each and libc; FAKE_MISSING adds one it cannot find.
cat >"$R/ldso" <<EOF
#!$BB sh
printf '\t%s-dep.so => $T/lib/%s-dep.so (0x3)\n\tlibc.so.6 => /usr/lib/libc.so.6 (0x2)\n' "\${4##*/}" "\${4##*/}"
[ -z "\$FAKE_MISSING" ] || printf '\tlibwayland-egl.so.1 => not found\n'
exit 0
EOF
chmod +x "$T/bin/wine" "$T/bin/wineserver" "$R/ldso"
echo "/dev/sda1 $R/mnt vfat rw 0 0" >"$R/mounts.none"
{ cat "$R/mounts.none"; echo "/dev/mapper/data $R/data ext4 rw,relatime 0 0"; } >"$R/mounts.data"
{ cat "$R/mounts.none"; echo "/dev/sdb1 $R/datafat vfat rw 0 0"; } >"$R/mounts.fat"
# The drive map's mount table: the data volume (D:, no letter of its own) and a stick whose id BitsOS cannot read yet.
printf '21 1 253:0 / %s rw,relatime - ext4 /dev/mapper/data rw\n31 1 8:17 / %s rw - vfat /dev/sdb1 rw\n' "$R/data" "$R/stick" >"$R/mountinfo"
NOID="$R/stick bekommt keinen Laufwerksbuchstaben: BitsOS kann seine Kennung nicht lesen"
python3 -I -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$R/xdg/wayland-bits-0"
env -i XDG_RUNTIME_DIR="$R/xdg" "$BB" sleep 120 & desk=$!; pids="$pids $desk"
sleep 0.2
PFX=$R/data/windows
DD=$PFX/dosdevices

launch() { ${LEXEC:+exec} env -i WINE_MOUNT="$R/mnt" WINE_MOUNTS="$R/mounts.${MNT:-data}" WINE_MOUNTINFO="$R/mountinfo" WINE_PATH="${XPATH:-$R/bin}" WINE_DATA="$R/${DATA_DIR:-data}" \
  WINE_TMP="$R/tmp" WINE_USER_RUN="$R/user" WINE_LDSO="$R/ldso" WINE_ALSA_SYS=/nonexistent WINE_NTSYNC="$R/nontsync" \
  WINE_DATA_STATE="${STATEF:-$R/nostate/data-state}" ${WAIT:+WINE_DATA_WAIT=$WAIT} FAKE_BITSCOMP="${DESK-$desk}" FAKE_MISSING="${FAKE_MISSING:-}" \
  ${WINE_LANG:+WINE_LANG=$WINE_LANG} ${CALLER_XDG:+XDG_RUNTIME_DIR=$CALLER_XDG} PATH="${XPATH:-$R/bin}" \
  "$BB" sh "$L" "$@" >"$R/${OUT:-out}" 2>&1; }
told() { [ "$(grep "^» " "$R/out")" = "» $1" ]; }
envv() { grep -qx -- "$1" "$R/env.txt"; }
letters() { (cd "$DD" && for e in [a-z]: [a-z]::; do [ -L "$e" ] && echo "$e $(readlink "$e")"; done); }

launch --check; rc=$?
check "--check passes on a whole tree with a data volume" '[ $rc = 0 ] && grep -qx "wine: tree $T: ok" "$R/out"'
check "--check names the tree's parts" 'grep -qx "wine: parts: wine-mono 11.3.0-1; wine-gecko 2.47.4-2; ttf-carlito 20230509-2; ttf-caladea 20200113-4; dxvk 3.2; vkd3d-proton 3.1" "$R/out"'
check "--check counts the libraries of bin/wine, bin/wineserver and the Unix libraries" 'grep -qx "wine: libraries: 7 found, none missing" "$R/out"'
check "--check: desktop, user, the Windows folder made at the first start, the map, ntsync and sound" \
  'grep -qx "wine: desktop: $R/xdg/wayland-bits-0" "$R/out" && grep -qx "wine: user: runs as uid $(id -u)" "$R/out" && grep -qx "wine: windows folder: $PFX (data volume; made at the first start; C: = $PFX/drive_c)" "$R/out" && grep -qx "wine: drive map: C: $PFX/drive_c; D: $R/data; $NOID" "$R/out" && grep -qx "wine: ntsync: $R/nontsync is missing (Wine then waits through wineserver)" "$R/out" && grep -qx "wine: sound: no ALSA configuration (/nonexistent)" "$R/out"'
check "--check makes nothing" '[ ! -e "$R/data/home/1000" ] && [ ! -e "$PFX" ] && [ ! -e "$R/calls" ] && [ ! -e "$R/data/appdata" ] && [ "$(cat "$R/lw-calls")" = "$(id -u) laufwerke map" ]'
# A desktop whose environment uid 1000 cannot read (another uid's): the caller's runtime folder finds its socket.
env -i "$BB" sleep 120 & desk2=$!; pids="$pids $desk2"
sleep 0.2
DESK=$desk2 CALLER_XDG="$R/xdg" OUT=out-xdg launch --check
check "--check with the caller's runtime folder finds the desktop" 'grep -qx "wine: desktop: $R/xdg/wayland-bits-0" "$R/out-xdg"'
DESK=$desk2 OUT=out-noxdg launch --check
check "--check with neither runtime folder names why" 'grep -qx "wine: desktop: its XDG_RUNTIME_DIR cannot be read (/proc/$desk2/environ)" "$R/out-noxdg"'
FAKE_MISSING=1 launch --check; rc=$?
check "--check fails on a missing library" '[ $rc = 1 ] && grep -qx "wine: libraries missing: libwayland-egl.so.1 => not found" "$R/out"'
MNT=none launch --check; rc=$?
check "--check without a data volume fails and says why" '[ $rc = 1 ] && grep -qx "wine: windows folder: none: no data volume at $R/data" "$R/out"'

# Every refusal: one German line for the person at the screen, nothing started.
launch; rc=$?
check "no program: refused" '[ $rc = 1 ] && told "Wine startet nicht: Es wurde kein Programm genannt."'
mv "$U/winewayland.so" "$R/wl"; launch notepad; rc=$?
check "a missing file of the tree: refused" '[ $rc = 1 ] && grep -q "^wine: tree $T: lib/wine/x86_64-unix/winewayland.so is missing" "$R/out" && told "Wine startet nicht: Auf dem Stick fehlen Dateien von Wine." && [ ! -e "$R/calls" ]'
mv "$R/wl" "$U/winewayland.so"
# Every file of the parts the launcher's tree check names, one at a time.
for f in "$MONO/support/winemono-support.msi" "$GECKO-x86_64/xul.dll" "$GECKO-x86/xul.dll" "$T/fonts/Carlito-Regular.ttf" \
    "$T/fonts/Caladea-Regular.ttf" "$T/VERSION.txt" $(for d in $DXVK; do echo "$T/dxvk/x64/$d.dll $T/dxvk/x32/$d.dll"; done) \
    $(for d in $VKD3D; do echo "$T/vkd3d-proton/x64/$d.dll $T/vkd3d-proton/x86/$d.dll"; done); do
  mv "$f" "$R/part.away"; launch notepad; rc=$?; mv "$R/part.away" "$f"
  check "a tree without ${f#"$T"/}: refused (Wine would offer a download, or a Direct3D program would find no DLL)" \
    '[ $rc = 1 ] && grep -q "^wine: tree $T: ${f#"$T"/} is missing" "$R/out" && told "Wine startet nicht: Auf dem Stick fehlen Dateien von Wine." && [ ! -e "$R/calls" ]'
done
DESK= launch notepad; rc=$?
check "a window program without the desktop: refused" '[ $rc = 1 ] && told "Wine startet nicht: Die Arbeitsfläche ist nicht erreichbar." && [ ! -e "$R/calls" ]'
MNT=none launch --console cmd /c ver; rc=$?
check "no data volume: refused (no Windows folder in RAM)" '[ $rc = 1 ] && told "Wine startet nicht: Es gibt keinen Datenträger für die Windows-Programme ($R/data fehlt)." && [ ! -e "$R/calls" ]'
MNT=fat DATA_DIR=datafat launch --console cmd /c ver; rc=$?
check "a FAT data volume: refused (dosdevices are links)" '[ $rc = 1 ] && told "Wine startet nicht: Der Datenträger $R/datafat ist FAT; Wine braucht ext4." && [ ! -e "$R/calls" ]'
XPATH="$R/rootbin:$R/bin" launch --console cmd /c ver; rc=$?
check "root that cannot hand over: refused" '[ $rc = 1 ] && told "Wine startet nicht mit Verwalterrechten. Bitte als normaler Benutzer starten." && [ ! -e "$R/calls" ]'
XPATH="$R/rootbin:$R/bin" launch --check; rc=$?
check "root that cannot hand over: --check says refused" '[ $rc = 1 ] && grep -q "^wine: user: runs as uid 0: refused, root cannot hand over to uid 1000" "$R/out"'
: >"$R/bootfail"; launch --console cmd /c ver; rc=$?; rm "$R/bootfail"
check "a failed wineboot --init: refused, the program not started" '[ $rc = 1 ] && told "Wine startet nicht: Der Windows-Ordner ließ sich nicht einrichten." && [ "$(cat "$R/calls")" = "$(id -u) wineboot --init" ]'
check "a failed wineboot --init: the folder is not marked ready" '[ ! -e "$PFX/.bitsos-ready" ]'
rm -f "$R/calls"
: >"$R/regfail"; launch --console cmd /c ver; rc=$?; rm "$R/regfail"
check "a failed registration of Mono and Gecko: refused, the program not started, not marked ready" \
  '[ $rc = 1 ] && grep -q "^wine: Mono and Gecko cannot be shown to Wine" "$R/out" && told "Wine startet nicht: Der Windows-Ordner ließ sich nicht einrichten." && ! grep -q "cmd /c ver" "$R/calls" && [ ! -e "$PFX/.bitsos-ready" ]'
rm -rf "$PFX" "$R/calls" "$R/parts-calls"
: >"$R/noreg"; launch --console cmd /c ver; rc=$?; rm "$R/noreg"
check "wineboot --init that left no registry on disk: refused, the program not started, not marked ready" \
  '[ $rc = 1 ] && grep -q "^wine: wineboot --init made no $PFX/system.reg" "$R/out" && told "Wine startet nicht: Der Windows-Ordner ließ sich nicht einrichten." && ! grep -q "cmd /c ver" "$R/calls" && [ ! -e "$PFX/.bitsos-ready" ]'
rm -rf "$PFX" "$R/calls" "$R/parts-calls"
mkdir -p "$R/nostate2"; echo "waiting for the stick" >"$R/nostate2/data-state"
MNT=none STATEF=$R/nostate2/data-state WAIT=2 launch --console cmd /c ver; rc=$?
check "the data volume still coming: waits, says so, then refuses" \
  '[ $rc = 1 ] && grep -qx "wine: data volume: waiting for it (waiting for the stick)" "$R/out" && grep -qx "wine: data volume: /data is still not there (waiting for the stick); not waiting longer" "$R/out" && told "Wine startet nicht: Es gibt keinen Datenträger für die Windows-Programme ($R/data fehlt)." && [ ! -e "$R/calls" ]'
RUNF=$R/tmp/wine-$(id -u)
rm -rf "$RUNF"; mkdir "$R/runelse"; ln -s "$R/runelse" "$RUNF"
launch --console cmd /c ver; rc=$?
check "a run folder that is a link (a shared /tmp): refused, nothing written there" \
  '[ $rc = 1 ] && told "Wine startet nicht: Ein Ordner für Wine lässt sich nicht verwenden." && [ -z "$(ls -A "$R/runelse")" ] && [ ! -e "$R/calls" ]'
rm "$RUNF"
LETTERS=$R/data/appdata/laufwerke/letters
mkdir -p "${LETTERS%/*}"; printf 'laufwerke 1\nZ fat 0000-0001\n' >"$LETTERS"; launch --console cmd /c ver; rc=$?
check "a refusal of the drive map stops the start (a damaged letters file: Z: is never a drive)" \
  '[ $rc = 1 ] && grep -qx "wine: drives: laufwerke: Die Laufwerksliste $LETTERS ist beschädigt, Zeile 2: Z: wird nie einem Stick gegeben" "$R/out" && told "Wine startet nicht: Die Laufwerke ließen sich nicht eintragen." && [ ! -e "$R/calls" ] && [ ! -e "$PFX/dosdevices" ]'
rm -rf "$PFX" "${LETTERS%/*}"
mkdir "$R/elsewhere"; ln -s "$R/elsewhere" "$PFX"; launch --console cmd /c ver; rc=$?
check "a Windows folder that is a link: refused" '[ $rc = 1 ] && told "Wine startet nicht: Der Windows-Ordner $PFX lässt sich nicht verwenden." && [ ! -e "$R/calls" ]'
rm "$PFX"

# The first start: the drive letters, wineboot --init, the server's end, the letters again, the ready mark, then the
# program; the letters it finds are the map's (c:, d:), Wine's z: and d:: are gone, its com1 stays.
launch --console cmd /c ver; rc=$?
check "the first start: exit 0, wineboot first, wineserver -w, then the program" \
  '[ $rc = 0 ] && [ "$(cat "$R/calls")" = "$(id -u) wineboot --init
$(id -u) wineserver -w
$(id -u) cmd /c ver" ]'
check "the first start: the map's letters are there before wineboot (Wine then makes no c: and z: of its own)" '[ "$(cat "$R/dd-boot.txt")" = "c: ../drive_c
d: $R/data" ]'
check "the first start: the folder is marked ready, the mark names the tree's parts" '[ -f "$PFX/.bitsos-ready" ] && cmp -s "$T/VERSION.txt" "$PFX/.bitsos-ready"'
# W63: Gecko's two paths, Mono's path and its registration, after wineboot made the registry and before the server's
# end (which writes the registry to disk); the backslashes are Wine's own.
sed "s|@U@|$(id -u)|; s|@T@|$T|" >"$R/parts-want" <<'EOF'
@U@ reg add HKLM\Software\Wine\MSHTML\2.47.4 /v GeckoPath /d C:\windows\system32\gecko\2.47.4\wine_gecko /f /reg:64 after-wineboot
@U@ reg add HKLM\Software\Wine\MSHTML\2.47.4 /v GeckoPath /d C:\windows\syswow64\gecko\2.47.4\wine_gecko /f /reg:32 after-wineboot
@U@ reg add HKCU\Software\Wine\Mono /v RuntimePath /d \\?\unix@T@/share/wine/mono/wine-mono-11.3.0 /f after-wineboot
@U@ regsvr32 /s mscoree.dll after-wineboot
@U@ wineserver -w
EOF
check "the first start: Gecko's and Mono's paths and Mono's registration after wineboot, before the server's end" 'cmp -s "$R/parts-want" "$R/parts-calls"'
check "the first start: Gecko's C: folders are links into the tree's Gecko (64-bit and 32-bit)" \
  '[ "$(readlink "$PFX/drive_c/windows/system32/gecko/2.47.4/wine_gecko")" = "$GECKO-x86_64" ] && [ "$(readlink "$PFX/drive_c/windows/syswow64/gecko/2.47.4/wine_gecko")" = "$GECKO-x86" ]'
dlls_in() { for d in $DXVK; do cmp -s "$T/dxvk/x64/$d.dll" "$PFX/drive_c/windows/system32/$d.dll" && cmp -s "$T/dxvk/x32/$d.dll" "$PFX/drive_c/windows/syswow64/$d.dll" || return 1; done
  for d in $VKD3D; do cmp -s "$T/vkd3d-proton/x64/$d.dll" "$PFX/drive_c/windows/system32/$d.dll" && cmp -s "$T/vkd3d-proton/x86/$d.dll" "$PFX/drive_c/windows/syswow64/$d.dll" || return 1; done; }
check "the first start: DXVK's and vkd3d-proton's 64-bit DLLs in system32, their 32-bit ones in syswow64" 'dlls_in'
check "the program found the map's letters only (c:, d:), Wine's com1 kept, z: and d:: gone" \
  '[ "$(cat "$R/dd.txt")" = "c: ../drive_c
com1 /dev/ttyS0
d: $R/data" ]'
check "the drive map says the stick it gives no letter" 'grep -qx "wine: drives: $NOID" "$R/out"'
check "the home and the Windows folder are made, mode 700" '[ "$(stat -c %a "$R/data/home/1000")" = 700 ] && [ "$(stat -c %a "$PFX")" = 700 ]'
check "the start is said and its end with the code" 'grep -qx "wine: drives now: c: -> ../drive_c; d: -> $R/data;" "$R/out" && grep -q "^wine: Wine ended (code 0)" "$R/out"'
for kv in "WINEPREFIX=$PFX" "HOME=$R/data/home/1000" "LD_LIBRARY_PATH=$T/lib" "FONTCONFIG_FILE=$T/etc/fonts/fonts.conf" \
    "WINEDLLOVERRIDES=d3d8,d3d9,d3d10core,d3d11,dxgi,d3d12,d3d12core=n" WINEDEBUG=fixme-all DBUS_SESSION_BUS_ADDRESS=disabled: DBUS_SYSTEM_BUS_ADDRESS=disabled: LANG=de_DE.UTF-8 XDG_CURRENT_DESKTOP=BitsOS; do
  check "environment: $kv" 'envv "$kv"'
done
check "--console: no Wayland display and nothing of the caller's (no WINE_*, no DISPLAY)" '! grep -q "^WAYLAND_DISPLAY=\|^XDG_RUNTIME_DIR=\|^WINE_\|^DISPLAY=" "$R/env.txt"'
# A second start in the desktop: no wineboot; z: and a device d:: (Wine's guesses) go, a stale d: is put right.
rm -f "$R/calls"
(cd "$DD" && ln -s / z: && rm d: && ln -s /tmp d: && ln -s /dev/sda1 d::)
WINE_LANG=en_US.UTF-8 launch notepad; rc=$?
check "a second start: no wineboot, the program in the desktop" '[ $rc = 0 ] && [ "$(cat "$R/calls")" = "$(id -u) notepad" ] && envv "WAYLAND_DISPLAY=wayland-bits-0" && envv "XDG_RUNTIME_DIR=$R/xdg" && envv LANG=en_US.UTF-8'
check "a second start: z: and d:: gone, d: is the data volume again, c: and com1 stay" '[ "$(letters)" = "c: ../drive_c
d: $R/data" ] && [ -L "$DD/com1" ]'
check "a desktop start logs into the run folder" 'grep -q "^wine: starting notepad (log $R/tmp/wine-$(id -u)/wine.log)" "$R/out"'
# A first start that was cut off (the registry on disk, no ready mark): the next start runs wineboot again.
rm -f "$R/calls" "$PFX/.bitsos-ready"; launch --console cmd /c ver; rc=$?
check "a folder without the ready mark: wineboot --init again, then marked" \
  '[ $rc = 0 ] && grep -q "wineboot --init" "$R/calls" && [ -f "$PFX/.bitsos-ready" ]'
rm -f "$PFX/.bitsos-ready"; launch --check
check "--check names a folder without the mark as made at the first start" 'grep -qx "wine: windows folder: $PFX (data volume; made at the first start; C: = $PFX/drive_c)" "$R/out"'
cp "$T/VERSION.txt" "$PFX/.bitsos-ready"
echo 7 >"$R/rc"; launch --console cmd /c exit; rc=$?
check "Wine's exit code is the launcher's" '[ $rc = 7 ] && grep -q "^wine: Wine ended (code 7)" "$R/out"'
rm -f "$R/rc"
mv "$DD" "$R/dd.real"; ln -s "$R/dd.real" "$DD"; launch --console cmd /c ver; rc=$?
check "dosdevices that is a link: refused, nothing started" '[ $rc = 1 ] && grep -qx "wine: drives: laufwerke: $DD ist eine Verknüpfung statt eines Ordners; die Laufwerke werden nicht geschrieben" "$R/out" && told "Wine startet nicht: Die Laufwerke ließen sich nicht eintragen."'
rm "$DD"; mv "$R/dd.real" "$DD"
# W63: a folder prepared with an older tree (its mark names Wine only, as every folder made before W63 has none of
# the parts): set up again, Mono, Gecko and the DLLs come in, nothing lost.
# Its DLLs: d3d11 the person's own DXVK, d3d12 an older one whose first is kept already, d3d9 and d3d8 Wine's own
# (Wine's builtin and placeholder marks at offset 64), the others the tree's copies.
W=$PFX/drive_c/windows
wine_mark() { { head -c 64 /dev/zero; printf '%s' "$1"; head -c 16 /dev/zero; } >"$2"; }
echo "wine 11.22-1.1 wine.pkg" >"$PFX/.bitsos-ready"; rm -f "$R/calls" "$R/parts-calls"
echo "my own dxvk" >"$W/system32/d3d11.dll"; echo older >"$W/system32/d3d12.dll"; echo first >"$W/system32/d3d12.dll.bitsos-old"
wine_mark "Wine builtin DLL" "$W/syswow64/d3d9.dll"; wine_mark "Wine placeholder DLL" "$W/syswow64/d3d8.dll"
echo mine >"$PFX/drive_c/kept-parts.txt"
launch --check
check "--check: a folder of a tree without these parts is set up again" 'grep -qx "wine: windows folder: $PFX (data volume; C: = $PFX/drive_c; Wine'"'"'s tree changed: set up again before the next program)" "$R/out"'
launch --console cmd /c ver; rc=$?
check "a folder of a tree without these parts: wineboot, the parts, then the program, nothing lost" \
  '[ $rc = 0 ] && [ "$(cat "$R/calls")" = "$(id -u) wineboot --init
$(id -u) wineserver -w
$(id -u) cmd /c ver" ] && cmp -s "$R/parts-want" "$R/parts-calls" && dlls_in && cmp -s "$T/VERSION.txt" "$PFX/.bitsos-ready" && [ "$(cat "$PFX/drive_c/kept-parts.txt")" = mine ]'
check "a folder of an older tree: a DLL that is not Wine's own is kept once beside it and named in the log" \
  '[ "$(cat "$W/system32/d3d11.dll.bitsos-old")" = "my own dxvk" ] && grep -qx "wine: windows folder: drive_c/windows/system32/d3d11.dll was not Wine.s own; kept as d3d11.dll.bitsos-old" "$R/out"'
check "a folder of an older tree: a copy kept earlier stays (the person's came first), the replacement is named" \
  '[ "$(cat "$W/system32/d3d12.dll.bitsos-old")" = first ] && grep -qx "wine: windows folder: drive_c/windows/system32/d3d12.dll was not Wine.s own; replaced (an earlier one is kept as d3d12.dll.bitsos-old)" "$R/out"'
check "a folder of an older tree: Wine's own DLLs (builtin and placeholder) and the tree's copies are replaced, no copy kept" \
  '[ "$(cd "$W" && find system32 syswow64 -name "*.bitsos-old" | sort | tr "\n" " ")" = "system32/d3d11.dll.bitsos-old system32/d3d12.dll.bitsos-old " ]'

# Root's start: the Windows folder and the program as uid 1000.
cp "$R/rootbin/chpst.ok" "$R/rootbin/chpst"; rm -f "$R/calls" "$R/lw-calls"
XPATH="$R/rootbin:$R/bin" launch --console cmd /c ver; rc=$?
check "started by root: Wine runs as uid 1000" '[ $rc = 0 ] && [ "$(cat "$R/calls")" = "1000 cmd /c ver" ]'
check "started by root: the drive map runs as uid 1000, never as root" '[ "$(cat "$R/lw-calls")" = "1000 laufwerke dosdevices" ]'
# Root's start on a folder of an older tree: the preparation's file work in uid 1000's folder goes through the
# hand-over (the fake chpst lists it; the build host's user cannot tell owners apart), its Wine calls run as uid 1000.
echo "wine 11.22-1.1 wine.pkg" >"$PFX/.bitsos-ready"; echo "my own dxgi" >"$W/syswow64/dxgi.dll"
rm -f "$R/calls" "$R/parts-calls" "$R/chpst-calls"
XPATH="$R/rootbin:$R/bin" launch --console cmd /c ver; rc=$?
handed() { grep -qxF -- "$1" "$R/chpst-calls"; }
check "started by root on a folder of an older tree: Gecko's paths, Mono's path and registration as uid 1000" \
  '[ $rc = 0 ] && sed "s/^$(id -u) /1000 /" "$R/parts-want" | cmp -s - "$R/parts-calls"'
check "started by root: Gecko's C: folders and links made through the hand-over" \
  'handed "mkdir -p $W/system32/gecko/2.47.4" && handed "ln -sfn $GECKO-x86_64 $W/system32/gecko/2.47.4/wine_gecko" && handed "mkdir -p $W/syswow64/gecko/2.47.4" && handed "ln -sfn $GECKO-x86 $W/syswow64/gecko/2.47.4/wine_gecko"'
dlls_handed() { for d in $DXVK; do handed "cp $T/dxvk/x64/$d.dll $W/system32/$d.dll" && handed "cp $T/dxvk/x32/$d.dll $W/syswow64/$d.dll" || return 1; done
  for d in $VKD3D; do handed "cp $T/vkd3d-proton/x64/$d.dll $W/system32/$d.dll" && handed "cp $T/vkd3d-proton/x86/$d.dll $W/syswow64/$d.dll" || return 1; done; }
check "started by root: every DLL copied through the hand-over, a DLL not Wine's own kept through it too" \
  'dlls_handed && handed "mv $W/syswow64/dxgi.dll $W/syswow64/dxgi.dll.bitsos-old" && [ "$(cat "$W/syswow64/dxgi.dll.bitsos-old")" = "my own dxgi" ] && dlls_in'
check "started by root: the ready mark written through the hand-over" 'handed "cp $T/VERSION.txt $PFX/.bitsos-ready" && cmp -s "$T/VERSION.txt" "$PFX/.bitsos-ready"'

# SIGTERM to the launcher reaches Wine, and the launcher ends with Wine.
# The fake Wine says when its trap is set (W62 KR: under host load a TERM 0.3 s after its env.txt came before
# the trap and killed it); the launcher's own trap is set before it starts Wine.
: >"$R/hold"; rm -f "$R/term" "$R/trapped"
LEXEC=1 launch --console cmd & lp=$!
for _ in $(seq 600); do [ -e "$R/trapped" ] && break; kill -0 $lp 2>/dev/null || break; sleep 0.1; done
# The hold stays until the fake Wine's trap ended it (W63 KR: removed right after the TERM, the fake Wine's next
# 0.1 s look could find it gone and end with 0 before the launcher's trap, slow under load, handed the TERM on).
# Red after QUIET_S without the TERM arriving.
kill -TERM $lp
t0=$SECONDS
while kill -0 $lp 2>/dev/null && [ ! -e "$R/term" ] && [ $((SECONDS - t0)) -lt "$QUIET_S" ]; do sleep 0.1; done
rm -f "$R/hold"
wait $lp; rc=$?
check "SIGTERM: Wine gets it, the launcher ends with Wine's code" '[ -f "$R/term" ] && [ $rc = 143 ] && grep -q "^wine: Wine ended (code 143)" "$R/out"'

# An old Windows folder Wine made itself (its c:, its z: to the whole Linux tree, a device guess d::, a registry) but
# no ready mark: wineboot runs again with the map's letters already in place, z: and d:: are gone, nothing is lost.
rm -rf "$PFX" "$R/calls"
mkdir -p "$PFX/drive_c/users" "$DD"; chmod 700 "$PFX"
echo "old registry" >"$PFX/system.reg"; echo mine >"$PFX/drive_c/users/kept.txt"
(cd "$DD" && ln -s ../drive_c c: && ln -s / z: && ln -s /dev/sda1 d:: && ln -s /dev/ttyS0 com1)
launch --console cmd /c ver; rc=$?
check "an old Windows folder: wineboot --init again, then the program" '[ $rc = 0 ] && [ "$(cat "$R/calls")" = "$(id -u) wineboot --init
$(id -u) wineserver -w
$(id -u) cmd /c ver" ] && [ -f "$PFX/.bitsos-ready" ]'
check "an old Windows folder: z: and d:: gone before wineboot" '[ "$(cat "$R/dd-boot.txt")" = "c: ../drive_c
com1 /dev/ttyS0
d: $R/data" ]'
check "an old Windows folder: ends with c: and d:, z: removed, nothing lost" '[ "$(letters)" = "c: ../drive_c
d: $R/data" ] && [ -L "$DD/com1" ] && [ "$(cat "$PFX/system.reg")" = "old registry" ] && [ "$(cat "$PFX/drive_c/users/kept.txt")" = mine ]'

# W53: the folder prepared in the background (`--prepare`, as init starts it at the boot).
fresh() { rm -rf "$PFX" "$R/calls" "$R/parts-calls" "$R/boot-env.txt" "$R/chrt-calls" "$R/ctl-calls" "$R/tmp/wine-$(id -u)" "$R/user/wine" "$R/xdg/wine" "$R/victim"; }
# The preparation's lock (a flock on the run folder) is free.
lock_free() { "$BB" flock -n "$1" true; }
fresh; mv "$T" "$R/tree.away"; launch --prepare; rc=$?; mv "$R/tree.away" "$T"
check "--prepare without the tree: nothing, no line" '[ $rc = 0 ] && [ ! -s "$R/out" ] && [ ! -e "$R/calls" ] && [ ! -e "$PFX" ]'
MNT=none launch --prepare; rc=$?
check "--prepare without a data volume: nothing, no line" '[ $rc = 0 ] && [ ! -s "$R/out" ] && [ ! -e "$R/calls" ]'
MNT=fat DATA_DIR=datafat launch --prepare; rc=$?
check "--prepare with a FAT data volume: nothing, no line" '[ $rc = 0 ] && [ ! -s "$R/out" ] && [ ! -e "$R/calls" ]'
launch --prepare; rc=$?
check "--prepare on a new folder: one line with the seconds, wineboot and the server's end only" \
  '[ $rc = 0 ] && [ "$(wc -l <"$R/out")" = 1 ] && grep -qx "wine: folder prepared (done, [0-9]* s)" "$R/out" && [ "$(cat "$R/calls")" = "$(id -u) wineboot --init
$(id -u) wineserver -w" ]'
check "--prepare: wineboot without a window (no Wayland display, no runtime folder of the desktop)" \
  '[ -s "$R/boot-env.txt" ] && ! grep -q "^WAYLAND_DISPLAY=\|^XDG_RUNTIME_DIR=" "$R/boot-env.txt"'
check "--prepare: wineboot names the desktop (winemenubuilder writes the Start menu's entries only then)" \
  'grep -qx XDG_CURRENT_DESKTOP=BitsOS "$R/boot-env.txt"'
check "--prepare: Wine in the Background class (chrt -i 0, ionice -c 3)" 'grep -q "^chrt -i 0 ionice -c 3 " "$R/chrt-calls"'
check "--prepare: after the desktop's first picture (bitscomp ctl boot)" 'grep -q "^wayland-bits-0 boot.desktop_ready" "$R/ctl-calls"'
check "--prepare: the folder marked ready, the map's letters, the lock gone" \
  '[ -f "$PFX/.bitsos-ready" ] && [ "$(letters)" = "c: ../drive_c
d: $R/data" ] && lock_free "$R/tmp/wine-$(id -u)"'
rm -f "$R/calls" "$R/ctl-calls"; launch --prepare; rc=$?
check "--prepare on a ready folder: nothing, no line" '[ $rc = 0 ] && [ ! -s "$R/out" ] && [ ! -e "$R/calls" ]'
check "--prepare on a ready folder: no wait for the desktop" '[ ! -e "$R/ctl-calls" ]'
rm -f "$R/calls"; launch notepad; rc=$?
check "a start after the preparation: no wineboot, no setup" '[ $rc = 0 ] && [ "$(cat "$R/calls")" = "$(id -u) notepad" ]'
# Root hands the preparation over before it opens any file: a log name planted in root's run folder by uid 1000 (a
# link to a file of root's) is never written; the steps run as uid 1000 in the desktop's runtime folder, as a start
# from the desktop does.
fresh; mkdir -p -m 700 "$R/user/wine"; ln -s "$R/victim" "$R/user/wine/prepare.log"
XPATH="$R/rootbin:$R/bin" launch --prepare; rc=$?
check "--prepare started by root: Wine as uid 1000, the log in the desktop's runtime folder, root writes no planted name" \
  '[ $rc = 0 ] && [ "$(cat "$R/calls")" = "1000 wineboot --init
1000 wineserver -w" ] && [ -f "$R/xdg/wine/prepare.log" ] && [ ! -e "$R/victim" ] && grep -qx "wine: folder prepared (done, [0-9]* s)" "$R/out"'
check "--prepare started by root: uid 1000's wineboot names the desktop too" 'grep -qx XDG_CURRENT_DESKTOP=BitsOS "$R/boot-env.txt"'
check "--prepare started by root: Gecko's paths, Mono's path and registration as uid 1000" \
  'sed "s/^$(id -u) /1000 /" "$R/parts-want" | cmp -s - "$R/parts-calls"'
# A changed tree (wine.inf's time is not Wine's mark in the folder): set up again without a window, nothing lost.
echo mine >"$PFX/drive_c/kept.txt"; rm -f "$R/calls" "$R/boot-env.txt"
touch -d @1700000000 "$T/share/wine/wine.inf"; launch --check
check "--check names a changed tree" 'grep -qx "wine: windows folder: $PFX (data volume; C: = $PFX/drive_c; Wine'"'"'s tree changed: set up again before the next program)" "$R/out"'
launch --prepare; rc=$?
check "a changed tree: --prepare sets the folder up again without a window, nothing lost" \
  '[ $rc = 0 ] && [ "$(cat "$R/calls")" = "$(id -u) wineboot --init
$(id -u) wineserver -w" ] && ! grep -q "^WAYLAND_DISPLAY=" "$R/boot-env.txt" && [ "$(cat "$PFX/drive_c/kept.txt")" = mine ] && [ "$(tr -d "\r" <"$PFX/.update-timestamp")" = 1700000000 ]'
rm -f "$PFX/.update-timestamp" "$R/calls"; launch --console cmd /c ver; rc=$?
check "a ready mark without Wine's own mark (an older start): set up again, then the program" \
  '[ $rc = 0 ] && [ "$(cat "$R/calls")" = "$(id -u) wineboot --init
$(id -u) wineserver -w
$(id -u) cmd /c ver" ] && grep -q "Wine.s tree changed: wineboot --init again" "$R/out"'
# The desktop's first picture is waited for; nothing happens before it, and a boot without a desktop gets none.
WAITS="wine: folder waits for the desktop's first picture"
fresh; echo "boot none" >"$R/boot-answer"
LEXEC=1 OUT=out-bg launch --prepare & bg=$!; pids="$pids $bg"
for _ in $(seq 50); do [ -s "$R/ctl-calls" ] && break; sleep 0.1; done
sleep 1.2
check "--prepare before the desktop's first picture: waits, does nothing" 'kill -0 $bg 2>/dev/null && [ ! -e "$R/calls" ] && [ ! -e "$PFX" ]'
echo "boot.desktop_ready ms=900 renderer=gles" >"$R/boot-answer"
wait $bg; rc=$?
check "--prepare after the first picture came: prepared" '[ $rc = 0 ] && grep -qx "wine: folder prepared (done, [0-9]* s)" "$R/out-bg" && [ -f "$PFX/.bitsos-ready" ]'
check "--prepare before the desktop's first picture: one line that it waits, then its end" \
  '[ "$(wc -l <"$R/out-bg")" = 2 ] && [ "$(head -n 1 "$R/out-bg")" = "$WAITS" ]'
fresh; LEXEC=1 DESK= OUT=out-bg launch --prepare & bg=$!; pids="$pids $bg"
sleep 1.5
check "--prepare on a boot without a desktop: waits for one, prepares nothing, says so once" \
  'kill -0 $bg 2>/dev/null && [ ! -e "$R/calls" ] && [ ! -e "$PFX" ] && [ "$(cat "$R/out-bg")" = "$WAITS" ]'
kill $bg; wait $bg 2>/dev/null
# No process writes out-bg any more: `kill $bg` reached the launcher itself (LEXEC), not only the shell around it.
writes_bg() { for f in /proc/[0-9]*/fd/1; do [ "$(readlink "$f" 2>/dev/null)" = "$R/out-bg" ] && return 0; done; return 1; }
check "--prepare ended by its signal: no launcher left behind" '! writes_bg'
# A start while the preparation runs: one German line, no second setup, then the program.
fresh; : >"$R/slow"
LEXEC=1 OUT=out-bg launch --prepare & bg=$!; pids="$pids $bg"
for _ in $(seq 100); do [ -e "$R/boot-env.txt" ] && break; sleep 0.1; done
LEXEC=1 OUT=out-wait launch notepad & st=$!; pids="$pids $st"
for _ in $(seq 50); do grep -q "waiting" "$R/out-wait" 2>/dev/null && break; sleep 0.1; done
sleep 0.5
check "a start during the preparation waits: no wineboot of its own" 'kill -0 $st 2>/dev/null && [ "$(grep -c wineboot "$R/calls")" = 1 ] && ! grep -q notepad "$R/calls"'
rm -f "$R/slow"; wait $bg; wait $st; rc=$?
check "a start during the preparation: one German line, then the program in the desktop" \
  '[ $rc = 0 ] && [ "$(grep "^» " "$R/out-wait")" = "» Wine richtet gerade seinen Ordner ein. Das Programm startet danach von selbst." ] && [ "$(cat "$R/calls")" = "$(id -u) wineboot --init
$(id -u) wineserver -w
$(id -u) notepad" ] && envv "WAYLAND_DISPLAY=wayland-bits-0"'
# A holder that ended without being reaped (a zombie): it holds no lock, the start does not wait for it.
fresh; mkdir -p -m 700 "$R/tmp/wine-$(id -u)"
python3 -I -c '
import fcntl, os, sys, time
if os.fork() == 0:
    fcntl.flock(os.open(sys.argv[1], os.O_RDONLY), fcntl.LOCK_EX)
    os._exit(0)
time.sleep(30)' "$R/tmp/wine-$(id -u)" & zp=$!; pids="$pids $zp"
for _ in $(seq 50); do grep -q "^State:.Z" /proc/$(pgrep -P $zp | head -n 1)/status 2>/dev/null && break; sleep 0.1; done
launch notepad; rc=$?
check "a holder that is a zombie: the start does not wait, prepares the folder itself, then the program" \
  '[ $rc = 0 ] && ! grep -q waiting "$R/out" && ! grep -q "^» " "$R/out" && [ "$(cat "$R/calls")" = "$(id -u) wineboot --init
$(id -u) wineserver -w
$(id -u) notepad" ]'
kill $zp 2>/dev/null; wait $zp 2>/dev/null
# A preparation whose launcher was killed: its Wine still runs and keeps the lock; the start waits for it, then
# prepares the folder itself (no ready mark yet), without a window, then the program in the desktop.
fresh; : >"$R/slow"
LEXEC=1 OUT=out-bg launch --prepare & bg=$!; pids="$pids $bg"
for _ in $(seq 100); do [ -e "$R/boot-env.txt" ] && break; sleep 0.1; done
kill -KILL $bg; wait $bg 2>/dev/null; rm -f "$R/boot-env.txt"
OUT=out-wait launch notepad & st=$!; pids="$pids $st"
for _ in $(seq 50); do grep -q "waiting" "$R/out-wait" 2>/dev/null && break; sleep 0.1; done
check "a killed preparation whose Wine still runs: the start waits, no second wineboot beside it" \
  'kill -0 $st 2>/dev/null && [ "$(grep -c wineboot "$R/calls")" = 1 ] && ! grep -q notepad "$R/calls" && grep -q waiting "$R/out-wait"'
rm -f "$R/slow"; wait $st; rc=$?
check "a killed preparation: the start prepares the folder itself, without a window, then the program in the desktop" \
  '[ $rc = 0 ] && [ "$(cat "$R/calls")" = "$(id -u) wineboot --init
$(id -u) wineboot --init
$(id -u) wineserver -w
$(id -u) notepad" ] && ! grep -q "^WAYLAND_DISPLAY=" "$R/boot-env.txt" && grep -q "^WAYLAND_DISPLAY=wayland-bits-0" "$R/env.txt" && [ -f "$PFX/.bitsos-ready" ]'
# A new folder and no preparation: the first start prepares it without a window.
fresh; launch notepad; rc=$?
check "a first start in the desktop: wineboot without the desktop's display, the program with it" \
  '[ $rc = 0 ] && grep -q "is new: wineboot --init" "$R/out" && ! grep -q "^WAYLAND_DISPLAY=\|^XDG_RUNTIME_DIR=" "$R/boot-env.txt" && envv "WAYLAND_DISPLAY=wayland-bits-0" && [ -f "$PFX/.bitsos-ready" ]'
check "--help names --prepare" 'launch --help; grep -q "^  wine --prepare" "$R/out"'
[ -n "${KEEP:-}" ] || rm -rf "$R"
if [ $fails != 0 ]; then echo "RED: $fails check(s) failed"; exit 1; fi
echo "GREEN: the wine launcher (fake tree)"
