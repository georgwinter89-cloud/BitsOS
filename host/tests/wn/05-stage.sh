#!/usr/bin/env bash
# WN-1: the staged Wine tree (user/ports/wine-launcher/scripts/stage-v2.sh) on the build host, about half a minute, no
# QEMU: the tree is the installed wine package's version, its Wine files are the signed package's byte for byte but
# the Wayland driver's three, which are user/ports/wine-wayland's rebuild (wave 63),
# it holds no link and only names FAT takes, leaves out what the stage says it leaves out, and every program and
# Unix library finds its libraries; then the launcher with the real Wine (a fake mount table makes a scratch folder
# the data volume, the drive map's program laufwerke is built for the host): --check, and a first console start that
# makes the Windows folder, runs cmd.exe and leaves C: and D: as the drive letters (Wine makes no z: of its own in a
# prefix whose dosdevices exist, and its device guesses go), marks the folder
# ready, and links nothing of C: anywhere but into the home folder (Wine's profile folders: Documents, Desktop);
# W53: Wine's own mark of the tree (.update-timestamp), a changed tree set up again without a window, and --prepare
# with the real Wine in the Background class; W63: the parts (stage-parts.sh) are their checked files' byte for byte
# (wine-mono's links as copies, its three left-out names absent), fontconfig takes Carlito and Caladea for Calibri and
# Cambria, and the launcher's preparation leaves Wine able to use them: Mono registered, a .NET program of wine-mono
# runs, Gecko found and loaded (its window needs a desktop: the Mini-PC's check), DXVK's and vkd3d-proton's DLLs in
# C: loaded as native for 64- and 32-bit programs (probe programs built here with mingw-w64), no download offer, and a
# folder of a tree without the parts set up again. Wine runs in a private /dev (bwrap: only /dev/ntsync of the host's
# devices) and, for the parts, without a network, so it reaches no GPU, disk, input device or server.
# RED without a stage: a test that cannot run is not green (CONTRACTS §4).
# proves: the staged Wine tree is the signed package byte for byte (the Wayland driver: wine-wayland's rebuild) with no link, its parts are their checked files, and the launcher with the real Wine makes the Windows folder with C: and D:, Mono, Gecko, DXVK and vkd3d-proton usable, and prepares a changed tree without a window
# run: gate
# vcpus: 0
# mem: 0
set -uo pipefail
cd "${BITSOS_ROOT:-$(git rev-parse --show-toplevel)}"
S=${WINE_STAGE:-/var/tmp/claude-v2/stage/wine}
L=$PWD/user/ports/wine-launcher/bitsos/wine
BB=$PWD/user/ports/busybox/out/busybox
CACHE=/var/cache/pacman/pkg
RUN_DIR="${BITSOS_RUN_DIR:-target/xtask/runs/wn-05-stage}"
mkdir -p "$RUN_DIR"
RUN_DIR="$(realpath "$RUN_DIR")"
[ -x "$S/bin/wine" ] || { echo "RED: no stage at $S (bash user/ports/wine-launcher/scripts/stage-v2.sh makes it)"; exit 1; }
for t in bsdtar gpg gpgv bwrap ldd fc-match x86_64-w64-mingw32-gcc i686-w64-mingw32-gcc; do command -v $t >/dev/null || { echo "RED: $t missing on this host"; exit 1; }; done
[ -x "$BB" ] || { echo "RED: no BusyBox build ($BB): user/ports/busybox/build.sh"; exit 1; }
[ -c /dev/ntsync ] || { echo "RED: this host has no /dev/ntsync (Linux 6.14+, ntsync module)"; exit 1; }
fails=0
check() { if (eval "$2"); then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi; }
# A step that waits on something outside the checks says so first: the gate's timeout of wave 61 ended this script
# after its last check with nothing in the log to tell which wait stood still (W63 KR).
step() { echo "step ${SECONDS}s: $1"; }

ver=$(LC_ALL=C pacman -Q wine 2>/dev/null | cut -d' ' -f2)
arch=$(LC_ALL=C pacman -Qi wine 2>/dev/null | sed -n 's/^Architecture *: //p')
PKG=$CACHE/wine-$ver-$arch.pkg.tar.zst
check "VERSION.txt names the installed wine ($ver)" 'grep -q "^wine $ver wine-$ver-$arch.pkg.tar.zst$" "$S/VERSION.txt"'
step "the package's signature (stage-v2.sh --verify)"
check "the package in pacman's cache is the one pacman takes (a trusted key's signature, the sync database's SHA-256)" \
  '[ "$(bash user/ports/wine-launcher/scripts/stage-v2.sh --verify 2>&1)" = "$PKG" ]'
X=$RUN_DIR/pkg
rm -rf "$X"; mkdir -p "$X"
bsdtar -xf "$PKG" -C "$X" --include 'usr/bin/wine' --include 'usr/bin/wineserver' --include 'usr/lib/wine/*' --include 'usr/share/wine/*'
# The parts the stage leaves out, as stage-v2.sh names them (one list).
LEFT=$(sed -n '/^LEFT_OUT="/,/"$/p' user/ports/wine-launcher/scripts/stage-v2.sh | tr -d '"' | sed 's/^LEFT_OUT=//' | tr '\n' ' ')
[ "$(echo $LEFT | wc -w)" -ge 11 ] || { echo "RED: no LEFT_OUT list in stage-v2.sh"; exit 1; }
WW="lib/wine/x86_64-unix/winewayland.so lib/wine/x86_64-windows/winewayland.drv lib/wine/i386-windows/winewayland.drv"
diffs=$(cd "$S" && find bin lib/wine share/wine -type f ! -path 'share/wine/mono/*' ! -path 'share/wine/gecko/*' | while read -r f; do
  case " $WW " in *" $f "*) continue ;; esac
  cmp -s "$f" "$X/usr/$f" || echo "$f"
done)
check "every Wine file of the tree but the Wayland driver's and the parts' is the signed package's, unchanged" '[ -z "$diffs" ]'
check "the Wayland driver's three files are user/ports/wine-wayland's rebuild for wine ${ver%-*} (VERSION.txt says so)" \
  'for f in $WW; do cmp -s "$S/$f" "user/ports/wine-wayland/out/${f#lib/wine/}" || exit 1; done && [ "$(cat user/ports/wine-wayland/out/VERSION)" = "${ver%-*}" ] && grep -q "^winewayland ${ver%-*} rebuilt with user/ports/wine-wayland.s patches: 0001-" "$S/VERSION.txt"'
check "nothing of the package's bin/, lib/wine, share/wine is missing but what the stage leaves out" \
  '[ -z "$(cd "$X/usr" && find bin lib share -type f ! -name "*.a" ! -name winex11.drv | while read -r f; do case " $LEFT " in *" ${f##*/} "*) continue ;; esac; [ -e "$S/$f" ] || echo "$f"; done)" ]'
rm -rf "$X"
# W63: each part against its own file, as stage-parts.sh --verify names them (its SHA-256 and size those of
# parts.lock, an Arch package's signature good by bitspkg).
PARTS=$(bash user/ports/wine-launcher/scripts/stage-parts.sh --verify 2>&1) || { echo "RED: the parts' files do not check out: $PARTS"; exit 1; }
part() { awk -v n="$1" '$1 == n { print $2 }' <<<"$PARTS"; }
# The stage takes no file but the one parts.lock names: a copy of the parts with one text changed, and one with
# another package's signature beside a package, are refused.
BAD=$RUN_DIR/badparts
WP=${WINE_PARTS:-/var/tmp/claude-v2/wine-parts}
# Hard links only on the parts' own disk; across disks a half-made link copy is removed before the plain copy (cp -a
# into an existing folder would nest the parts one level deeper).
rm -rf "$BAD"; cp -al "$WP" "$BAD" 2>/dev/null || { rm -rf "$BAD"; cp -a "$WP" "$BAD"; }
f=$(part dxvk-license); rm "$BAD/${f#"$WP"/}"; { cat "$f"; echo; } >"$BAD/${f#"$WP"/}"
out=$(WINE_PARTS=$BAD bash user/ports/wine-launcher/scripts/stage-parts.sh --verify 2>&1); rc=$?
check "stage-parts: a part whose file is not the one parts.lock names is refused" '[ $rc = 1 ] && grep -q "dxvk-license-.*/LICENSE: size [0-9]*, parts.lock says" <<<"$out"'
rm "$BAD/${f#"$WP"/}"; cp "$f" "$BAD/${f#"$WP"/}"
a=$(part ttf-caladea) b=$(part ttf-carlito); rm "$BAD/${a#"$WP"/}.sig"; cp "$b.sig" "$BAD/${a#"$WP"/}.sig"
out=$(WINE_PARTS=$BAD bash user/ports/wine-launcher/scripts/stage-parts.sh --verify 2>&1); rc=$?
check "stage-parts: an Arch package whose signature bitspkg does not take is refused" '[ $rc = 1 ] && grep -q "ttf-caladea.*: bitspkg pgp verify against .*: abgelehnt" <<<"$out"'
rm -rf "$BAD"
X=$RUN_DIR/parts
rm -rf "$X"; mkdir -p "$X"
for p in wine-mono wine-gecko ttf-carlito ttf-caladea dxvk vkd3d-proton; do mkdir "$X/$p"; bsdtar -xf "$(part $p)" -C "$X/$p"; done
LEFT_MONO=$(sed -n 's/^MONO_LEFT_OUT="\(.*\)"$/\1/p' user/ports/wine-launcher/scripts/stage-parts.sh)
# A file of the package (a link followed: the tree has a copy of what it names) is the tree's, but for the names
# stage-parts.sh leaves out; every file of the tree comes from the package.
same_tree() { # PACKAGE-DIR TREE-DIR
  (cd "$1" && find . \( -type f -o -type l \) | while read -r f; do
    case "|$LEFT_MONO|" in *"|${f##*/}|"*) [ ! -e "$2/$f" ] || echo "left out but there: $f"; continue ;; esac
    cmp -s "$f" "$2/$f" || echo "$f"
  done; cd "$2" && find . -type f | while read -r f; do [ -e "$1/$f" ] || echo "not the package's: $f"; done)
}
check "wine-mono: share/wine/mono is the package's (links as copies), but the 3 names MONO_LEFT_OUT leaves out" \
  '[ "$(echo "$LEFT_MONO" | tr "|" "\n" | grep -c .)" = 3 ] && [ -z "$(same_tree "$X/wine-mono/usr/share/wine/mono" "$S/share/wine/mono")" ]'
check "wine-gecko: share/wine/gecko is the package's" '[ -z "$(same_tree "$X/wine-gecko/usr/share/wine/gecko" "$S/share/wine/gecko")" ]'
check "fonts: Carlito and Caladea are their packages'" \
  'for f in Carlito Caladea; do for st in Regular Bold Italic BoldItalic; do p=ttf-$(echo $f | tr A-Z a-z); cmp -s "$X/$p/usr/share/fonts/${p#ttf-}/$f-$st.ttf" "$S/fonts/$f-$st.ttf" || exit 1; done; done'
check "DXVK and vkd3d-proton: their release's DLLs, x64/x32 and x64/x86, nothing else" \
  '[ -z "$(same_tree "$X/dxvk/dxvk-$(sed -n "s/^dxvk \([^ ]*\) .*/\1/p" "$S/VERSION.txt")" "$S/dxvk")" ] && [ -z "$(same_tree "$X/vkd3d-proton/vkd3d-proton-$(sed -n "s/^vkd3d-proton \([^ ]*\) .*/\1/p" "$S/VERSION.txt")" "$S/vkd3d-proton" | grep -v "setup_vkd3d_proton.sh$")" ]'
check "VERSION.txt names each part with its file" \
  'for p in wine-mono wine-gecko ttf-carlito ttf-caladea dxvk vkd3d-proton; do grep -q "^$p [^ ]* $(basename "$(part $p)")$" "$S/VERSION.txt" || exit 1; done'
rm -rf "$X"
check "no link in the tree" '[ -z "$(find "$S" -type l -print -quit)" ]'
check "no two names in one folder that FAT takes as one (case)" '[ -z "$(find "$S" | tr "[:upper:]" "[:lower:]" | sort | uniq -d)" ]'
check "no name FAT refuses" '[ -z "$(find "$S" -name "*[\":*?<>|\\\\]*" -print -quit)" ] && [ -z "$(find "$S" -name "* *" -print -quit)" ]'
check "left out: $LEFT and winex11.drv" \
  'for f in $LEFT; do [ ! -e "$S/lib/wine/x86_64-unix/$f" ] || exit 1; done; [ ! -e "$S/lib/wine/x86_64-windows/winex11.drv" ] && [ ! -e "$S/lib/wine/i386-windows/winex11.drv" ]'
check "left out: import libraries, headers, the build tools" \
  '[ -z "$(find "$S" -name "*.a" -print -quit)" ] && [ ! -e "$S/include" ] && for t in widl winebuild winegcc winedump winemaker wmc wrc; do [ ! -e "$S/bin/$t" ] || exit 1; done'
check "the WoW64 build: 64-bit Unix side, both PE folders, no i386-unix" \
  '[ -d "$S/lib/wine/x86_64-unix" ] && [ -f "$S/lib/wine/i386-windows/ntdll.dll" ] && [ -f "$S/lib/wine/x86_64-windows/wow64cpu.dll" ] && [ ! -e "$S/lib/wine/i386-unix" ]'
check "every program and Unix library finds its libraries on this host (x86_64-unix on the path: ntdll.so)" \
  'out=$(for f in "$S/bin/wine" "$S/bin/wineserver" "$S"/lib/wine/x86_64-unix/*.so; do LD_LIBRARY_PATH="$S/lib/wine/x86_64-unix" ldd "$f" 2>&1; done) && ! grep -q "not found" <<<"$out"'
check "fonts: Liberation and DejaVu; Wine's own Tahoma and Marlett" '[ -f "$S/fonts/LiberationSans-Regular.ttf" ] && [ -f "$S/fonts/DejaVuSans.ttf" ] && [ -f "$S/share/wine/fonts/tahoma.ttf" ] && [ -f "$S/share/wine/fonts/marlett.ttf" ]'
# W63: what a Windows program asks for and gets, through the tree's fontconfig (its paths moved to this stage).
FC=$RUN_DIR/fc
rm -rf "$FC"; mkdir -p "$FC/cache"
sed "s|/boot/BITSOS2/wine|$S|g" "$S/etc/fonts/fonts.conf" >"$FC/fonts.conf"
fcm() { FONTCONFIG_FILE="$FC/fonts.conf" XDG_CACHE_HOME="$FC/cache" fc-match -f '%{family[0]}' "$1"; }
for pair in "Calibri:Carlito" "Cambria:Caladea" "Arial:Liberation Sans" "Times New Roman:Liberation Serif" "Courier New:Liberation Mono"; do
  check "fonts: $(echo "${pair%%:*}") is drawn in its metric twin ${pair#*:}" '[ "$(fcm "${pair%%:*}")" = "${pair#*:}" ]'
done
check "fonts.conf names /boot/BITSOS2/wine/fonts, its conf.d and the user's cache" \
  'grep -q "<dir>/boot/BITSOS2/wine/fonts</dir>" "$S/etc/fonts/fonts.conf" && grep -q "/boot/BITSOS2/wine/etc/fonts/conf.d" "$S/etc/fonts/fonts.conf" && grep -q "prefix=\"xdg\"" "$S/etc/fonts/fonts.conf"'
check "Wine's font aliases (30-win32-aliases) and the metric aliases in conf.d" '[ -f "$S/etc/fonts/conf.d/30-win32-aliases.conf" ] && [ -f "$S/etc/fonts/conf.d/30-metric-aliases.conf" ]'
check "licences: Wine's and every copied package's" \
  'for p in wine ttf-liberation ttf-dejavu noto-fonts fontconfig wine-mono wine-gecko ttf-carlito ttf-caladea dxvk vkd3d-proton; do [ -n "$(ls "$S/LICENSES/$p" 2>/dev/null)" ] || exit 1; done && [ -s "$S/LICENSES/README.txt" ]'
check "the rebuilt driver's changed source beside Wine's licence (its patch, README and build script)" \
  'for p in user/ports/wine-wayland/0*.patch; do cmp -s "$S/LICENSES/wine/winewayland/${p##*/}" "$p" || exit 1; done && cmp -s "$S/LICENSES/wine/winewayland/README.md" user/ports/wine-wayland/README.md && [ -s "$S/LICENSES/wine/winewayland/build.sh" ]'

# The launcher with the real Wine: a scratch data volume (the fake mount table says ext4 rw), BusyBox's sh and tools
# as on V2, a private /dev with the host's /dev/ntsync only.
F=$RUN_DIR/fake
rm -rf "$F"
# shellcheck source=host/tests/wn/tools/fake-volume.bash
. host/tests/wn/tools/fake-volume.bash
step "laufwerke for the host (cargo, target/user-host)"
fake_volume "$F" "$RUN_DIR/laufwerke-build.log"
mkdir -p "$F/data/home/1000/Documents"
fake_env "$F"
# Wine's box: the host as it is, a private /dev with only /dev/ntsync of the host's devices.
BOX=(bwrap --dev-bind / / --dev /dev --dev-bind /dev/ntsync /dev/ntsync)
run() { "${BOX[@]}" "${FAKE_ENV[@]}" "$@"; }
# --check alone in a PID namespace of its own: "no desktop" must not depend on bitscomp processes of other tests on
# this host (a wave 63 lane saw "2 desktops run" from them). --check starts nothing that outlives it.
out=$("${BOX[@]}" --unshare-pid --die-with-parent --proc /proc "${FAKE_ENV[@]}" --check 2>&1); rc=$?
echo "$out" >"$RUN_DIR/check.txt"
check "--check: exit 0, tree ok, libraries found, ntsync, no desktop" \
  '[ $rc = 0 ] && grep -q "^wine: tree $S: ok$" <<<"$out" && grep -q "^wine: libraries: [0-9]* found, none missing$" <<<"$out" && grep -q "^wine: ntsync: /dev/ntsync$" <<<"$out" && grep -q "^wine: desktop: none runs" <<<"$out"'
check "--check: the Windows folder is made at the first start, the map has C: and D:" \
  'grep -q "^wine: windows folder: $F/data/windows (data volume; made at the first start; C: = $F/data/windows/drive_c)$" <<<"$out" && grep -q "^wine: drive map: C: $F/data/windows/drive_c; D: $F/data$" <<<"$out"'
step "the first console start (wineboot --init, cmd.exe)"
out=$(run --console cmd /c ver 2>&1); rc=$?
echo "$out" >"$RUN_DIR/first.txt"
check "the first console start: wineboot, then cmd.exe answers, exit 0" \
  '[ $rc = 0 ] && grep -q "is new: wineboot --init" <<<"$out" && grep -q "Microsoft Windows 10.0" <<<"$out" && grep -q "^wine: Wine ended (code 0)" <<<"$out"'
check "the Windows folder: uid $(id -u)'s, mode 700, the registry, C:'s system32" \
  '[ "$(stat -c "%u %a" "$F/data/windows")" = "$(id -u) 700" ] && [ -s "$F/data/windows/system.reg" ] && [ -f "$F/data/windows/drive_c/windows/system32/notepad.exe" ]'
check "drive letters: c: -> ../drive_c and d: -> the data volume only (Wine's z: -> / and its device guesses are gone)" \
  '[ "$(cd "$F/data/windows/dosdevices" && for e in [a-z]: [a-z]::; do [ -L "$e" ] && echo "$e $(readlink "$e")"; done)" = "c: ../drive_c
d: $F/data" ]'
out=$(run --console cmd /c 'dir /b D:\' 2>&1); rc=$?
echo "$out" >"$RUN_DIR/dir-d.txt"
check "D: in Wine is the data volume: cmd's dir D:\ lists home and appdata; Wine hides its own folder windows" \
  '[ $rc = 0 ] && grep -qx "home.\{0,1\}" <<<"$out" && grep -qx "appdata.\{0,1\}" <<<"$out" && ! grep -q "^windows" <<<"$out"'
check "the Windows folder is marked ready after the first start" '[ -f "$F/data/windows/.bitsos-ready" ]'
# Wine's profile folders link to the home's own folders where they exist (Documents here); W63: Gecko's two C:
# folders link into the tree's Gecko. No other link in C:.
links=$(find "$F/data/windows/drive_c" -type l -printf '%p -> %l\n')
echo "$links" >"$RUN_DIR/c-links.txt"
GV=$(sed -n 's/^wine-gecko \([^ ]*\)-[^ -]* .*/\1/p' "$S/VERSION.txt")
GL="/windows/system32/gecko/$GV/wine_gecko -> $S/share/wine/gecko/wine-gecko-$GV-x86_64
/windows/syswow64/gecko/$GV/wine_gecko -> $S/share/wine/gecko/wine-gecko-$GV-x86"
check "C: links only into the home folder (Documents -> $F/data/home/1000/Documents) and Gecko's two into the tree" \
  'grep -q "/Documents -> $F/data/home/1000/Documents$" <<<"$links" && [ "$(grep -v " -> $F/data/home/1000/" <<<"$links" | sed "s|^$F/data/windows/drive_c||" | sort)" = "$GL" ]'
out=$(run --console 'C:\windows\syswow64\cmd.exe' /c ver 2>&1); rc=$?
check "32-bit cmd.exe through WoW64" '[ $rc = 0 ] && grep -q "Microsoft Windows 10.0" <<<"$out"'
. host/tests/wn/tools/parts-checks.sh
step "wineserver -w after the 32-bit start"
"${BOX[@]}" env -i WINEPREFIX="$F/data/windows" "$S/bin/wineserver" -w
# W53: Wine's own rule for its setup window, which the launcher follows: wineboot leaves wine.inf's time in the
# folder's .update-timestamp (with a Windows line end), and a Wine that finds another time there sets the folder up again by itself (in the
# desktop with its window "Die Konfiguration von Wine ... wird aktualisiert").
INF=$(stat -c %Y "$S/share/wine/wine.inf")
check "wineboot leaves wine.inf's time in .update-timestamp" '[ "$(tr -d '"'"'\r'"'"' <"$F/data/windows/.update-timestamp")" = "$INF" ]'
echo 1 >"$F/data/windows/.update-timestamp"
"${BOX[@]}" env -i PATH=/usr/bin HOME="$F/run" WINEPREFIX="$F/data/windows" \
  WINEDEBUG=-all LD_LIBRARY_PATH="$S/lib" sh -c '"$1/bin/wine" cmd /c ver && "$1/bin/wineserver" -w' _ "$S" \
  >"$RUN_DIR/update.txt" 2>&1
check "Wine itself sets up a folder whose .update-timestamp is not wine.inf's time" '[ "$(tr -d '"'"'\r'"'"' <"$F/data/windows/.update-timestamp")" = "$INF" ]'
echo 1 >"$F/data/windows/.update-timestamp"
out=$(run --check 2>&1)
check "--check: a folder of another tree is set up again" 'grep -q "Wine.s tree changed: set up again before the next program" <<<"$out"'
out=$(run --console cmd /c ver 2>&1); rc=$?
echo "$out" >"$RUN_DIR/changed.txt"
check "a changed tree: the launcher sets the folder up again without a window, then cmd.exe" \
  '[ $rc = 0 ] && grep -q "tree changed: wineboot --init again (without a window)" <<<"$out" && grep -q "Microsoft Windows 10.0" <<<"$out" && [ "$(tr -d '"'"'\r'"'"' <"$F/data/windows/.update-timestamp")" = "$INF" ]'
# --prepare with the real Wine in the Background class (BusyBox's chrt and ionice), after a fake desktop's first
# picture (a socket and a bitscomp that answers `ctl boot`).
rm -rf "$F/data/windows"
step "--prepare with the real Wine in the Background class"
python3 -I -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$F/run/wayland-x"
printf '#!%s sh\necho "boot.desktop_ready ms=1 renderer=gles"\n' "$BB" >"$F/bb/bitscomp"; chmod +x "$F/bb/bitscomp"
out=$("${BOX[@]}" \
  env -i PATH="$F/bb" WINE_TREE="$S" WINE_DATA="$F/data" WINE_MOUNTS="$F/mounts" WINE_MOUNTINFO="$F/mountinfo" WINE_USER_RUN="$F/run" WINE_TMP="$F/run" \
  WINE_PATH="$F/bb" WINE_DATA_STATE="$F/nostate/x" WINE_LANG=en_US.UTF-8 XDG_RUNTIME_DIR="$F/run" WAYLAND_DISPLAY=wayland-x "$BB" sh "$L" --prepare 2>&1); rc=$?
echo "$out" >"$RUN_DIR/prepare.txt"
check "--prepare with the real Wine: one line, the folder ready, Wine's mark of this tree" \
  '[ $rc = 0 ] && grep -qx "wine: folder prepared (done, [0-9]* s)" <<<"$out" && [ "$(wc -l <<<"$out")" = 1 ] && [ -f "$F/data/windows/.bitsos-ready" ] && [ "$(tr -d '"'"'\r'"'"' <"$F/data/windows/.update-timestamp")" = "$INF" ] && [ -f "$F/data/windows/drive_c/windows/system32/notepad.exe" ]'
step "wineserver -w after --prepare"
"${BOX[@]}" env -i WINEPREFIX="$F/data/windows" "$S/bin/wineserver" -w
# What the launcher relies on: Wine makes its own c: and z: only in a prefix without dosdevices.
P=$F/bare
mkdir -p "$P/dosdevices" "$P/drive_c" && chmod 700 "$P" && ln -s ../drive_c "$P/dosdevices/c:"
step "wineboot --init in a prefix whose dosdevices exist (log $RUN_DIR/bare.txt)"
"${BOX[@]}" env -i PATH=/usr/bin HOME="$F/run" WINEPREFIX="$P" \
  WINEDEBUG=-all LD_LIBRARY_PATH="$S/lib" sh -c '"$1/bin/wine" wineboot --init && "$1/bin/wineserver" -w' _ "$S" \
  >"$RUN_DIR/bare.txt" 2>&1; rc=$?
check "Wine makes no letter of its own in a prefix whose dosdevices exist (wineboot --init: c: alone)" \
  '[ $rc = 0 ] && [ "$(ls "$P/dosdevices")" = "c:" ] && [ -f "$P/system.reg" ]'
[ $fails != 0 ] || rm -rf "$F"
if [ $fails != 0 ]; then echo "RED: $fails check(s) failed"; exit 1; fi
echo "GREEN: the staged Wine tree and its launcher with the real Wine"
