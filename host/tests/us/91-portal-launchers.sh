#!/usr/bin/env bash
# Wave 62: what the launchers of Brave, LibreOffice and Steam give their program for the file dialog's portal, under
# BusyBox's sh on the build host with fake trees, a fake desktop and a fake session bus socket (BRAVE_SESSION_BUS).
# Brave: the person's session bus (portald's) while its socket is there, disabled: without it, the rest unchanged.
# LibreOffice: no session bus either way (its GTK dialog is no portal client: plan/spec/programs.md 4.4, Georg
# decides). Steam: its own bus (start_bus), never the person's; portald joins that one (sx/40-steam-launcher).
# Host only, a few seconds; no program runs, no QEMU, no screen. Red when it cannot do its work.
# proves: Brave's launcher hands over the person's session bus only while portald's socket is there, LibreOffice gets none and Steam keeps its own bus
# run: gate
# vcpus: 0
# mem: 0
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
wt=${BITSOS_ROOT:-$(cd "$here/../../.." && pwd)}
R=${BITSOS_RUN_DIR:-$wt/target/us/portal-launchers}/fake
BB=$wt/user/ports/busybox/out/busybox
if [ ! -x "$BB" ]; then
  V2_OFFLINE=1 sh "$wt/user/ports/busybox/build.sh" >/dev/null 2>&1 || true
fi
[ -x "$BB" ] || { echo "RED: no BusyBox build ($BB): user/ports/busybox/build.sh"; exit 1; }
command -v python3 >/dev/null || { echo "RED: no python3 on this host"; exit 1; }
rm -rf "$R"; mkdir -p "$R/bin" "$R/xdg" "$R/tmp" "$R/user" "$R/data/home/1000" "$R/bus"
fails=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; echo "     output: $(tr '\n' '|' <"$R/out" | cut -c1-600)"; fi; }
pids=
trap 'for p in $pids; do kill "$p" 2>/dev/null; done' EXIT
sock() { python3 -I -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$1" || { echo "RED: no socket at $1 (a shorter BITSOS_RUN_DIR?)"; exit 1; }; }

for a in $("$BB" --list); do ln -sf "$BB" "$R/bin/$a"; done
rm -f "$R/bin/pidof" "$R/bin/id" "$R/bin/unshare"
printf '#!%s sh\n[ "$1" = bitscomp ] && [ -n "$FAKE_BITSCOMP" ] && echo "$FAKE_BITSCOMP"\nexit 0\n' "$BB" >"$R/bin/pidof"
printf '#!%s sh\n[ "$1" != -G ] || { echo 1000; exit 0; }\n[ "$1" != -un ] || { echo georg; exit 0; }\necho 1000\n' "$BB" >"$R/bin/id"
printf '#!%s sh\nexit 0\n' "$BB" >"$R/bin/unshare"
chmod +x "$R/bin/pidof" "$R/bin/id" "$R/bin/unshare"

# Brave: a fake tree and desktop (as br/20-launcher has them), a fake brave that writes its environment and arguments.
T=$R/mnt/BITSOS2/brave
mkdir -p "$T/lib/dri" "$T/locales" "$T/etc/fonts" "$T/share/glib-2.0/schemas" "$T/fonts" "$T/fontcache" "$T/share/mime" \
  "$T/share/icons/Adwaita" "$T/etc/gdk-pixbuf" "$T/glycin" "$T/share/glycin-loaders/2+/conf.d" "$T/libexec" "$T/share/glvnd/egl_vendor.d"
for f in resources.pak icudtl.dat v8_context_snapshot.bin locales/en-US.pak lib/libgtk-3.so.0 lib/libsoftokn3.so \
    lib/libfreeblpriv3.so etc/fonts/fonts.conf share/glib-2.0/schemas/gschemas.compiled fonts/a.ttf \
    fontcache/x-le64.cache-12 share/mime/mime.cache share/icons/Adwaita/index.theme etc/gdk-pixbuf/loaders.cache \
    glycin/glycin-image-rs share/glycin-loaders/2+/conf.d/glycin-image-rs.conf libexec/bwrap lib/libEGL.so.1 \
    lib/libva.so.2 lib/dri/radeonsi_drv_video.so share/glvnd/egl_vendor.d/50_mesa.json; do : >"$T/$f"; done
printf '#!%s sh\nenv | sort >"%s/env.txt"; echo "$*" >"%s/args.txt"\n' "$BB" "$R" "$R" >"$T/brave"
chmod +x "$T/brave"
echo "/dev/sda1 $R/mnt vfat rw,fmask=0022 0 0" >"$R/mounts"
echo "/dev/nvme0n1p1 $R/data ext4 rw,relatime 0 0" >>"$R/mounts"
sock "$R/xdg/wayland-bits-0"
env -i XDG_RUNTIME_DIR="$R/xdg" "$BB" sleep 120 & desk=$!; pids="$pids $desk"
sleep 0.2
brave() { rm -f "$R/env.txt" "$R/args.txt"; env -i BRAVE_MOUNT="$R/mnt" BRAVE_MOUNTS="$R/mounts" BRAVE_PATH="$R/bin" BRAVE_ALSA_SYS=/nonexistent \
  BRAVE_TMP="$R/tmp" BRAVE_USER_RUN="$R/user" BRAVE_DATA="$R/data" XDG_RUNTIME_DIR="$R/xdg" BRAVE_DATA_STATE="$R/nostate/x" \
  BRAVE_THEME=light FAKE_BITSCOMP="$desk" "$@" LANG=de_DE.UTF-8 PATH="$R/bin" "$BB" sh "$wt/user/ports/brave-launcher/bitsos/brave" >"$R/out" 2>&1; }
envv() { grep -qx -- "$1" "$R/env.txt"; }
BUS=$R/bus/session
sock "$BUS"
brave BRAVE_SESSION_BUS="$BUS"; rc=$?
check "Brave with the session bus: started" '[ $rc = 0 ] && [ -s "$R/env.txt" ]'
check "Brave with the session bus: its address, no system bus, GTK's own portal switch off" \
  'envv "DBUS_SESSION_BUS_ADDRESS=unix:path=$BUS" && envv DBUS_SYSTEM_BUS_ADDRESS=disabled: && envv GTK_USE_PORTAL=0'
grep -v '^DBUS_SESSION_BUS_ADDRESS=' "$R/env.txt" >"$R/brave-on.txt"
cp "$R/args.txt" "$R/brave-on-args.txt"
brave BRAVE_SESSION_BUS="$R/bus/none"; rc=$?
check "Brave without the session bus: disabled: as before" '[ $rc = 0 ] && envv DBUS_SESSION_BUS_ADDRESS=disabled:'
check "Brave: the rest of the environment and the flags do not change" \
  '[ "$(grep -v "^DBUS_SESSION_BUS_ADDRESS=" "$R/env.txt")" = "$(cat "$R/brave-on.txt")" ] && cmp -s "$R/args.txt" "$R/brave-on-args.txt"'
mkdir -p "$R/user/session"; sock "$R/user/session/bus"
brave; rc=$?
check "Brave: the session bus's default place is the user's runtime folder (session/bus)" '[ $rc = 0 ] && envv "DBUS_SESSION_BUS_ADDRESS=unix:path=$R/user/session/bus"'

lo() { env -i PATH="$R/bin" LO_PATH="$R/bin" LO_USER_RUN="$R/user" LO_TMP="$R/tmp" LO_TREE="$R/lo" LO_MOUNTS=/dev/null \
  LO_DATA="$R/nodata" LO_DATA_STATE="$R/nostate/x" "$@" "$BB" sh "$wt/user/ports/libreoffice-launcher/bitsos/libreoffice" --env >"$R/out" 2>&1; }
lov() { grep -qx -- "$1" "$R/out"; }
lo; rc=$?
check "LibreOffice: no session bus while the person's runs (its dialog is no portal client)" '[ $rc = 0 ] && lov DBUS_SESSION_BUS_ADDRESS=disabled: && lov GTK_USE_PORTAL=0'

sb() { env -i PATH="$R/bin" SB_PATH="$R/bin" SB_USER_RUN="$R/user" SB_DATA="$R/data" SB_MOUNTS=/dev/null "$@" \
  "$BB" sh "$wt/user/ports/steam/bitsos/steam" --env >"$R/out" 2>&1; }
sb; rc=$?
check "Steam: its own bus in the runtime folder, never the person's session bus" \
  '[ $rc = 0 ] && grep -qx "DBUS_SESSION_BUS_ADDRESS=unix:path=$R/user/bus" "$R/out" && ! grep -q "session/bus" "$R/out"'

if [ $fails != 0 ]; then echo "RED: $fails check(s) failed"; exit 1; fi
echo "GREEN: the launchers hand the session bus over as each program needs it"
