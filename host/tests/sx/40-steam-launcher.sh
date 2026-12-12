#!/usr/bin/env bash
# GM-2a: the `steam` launcher (user/ports/steam/bitsos/steam) under BusyBox's sh on the build host: a fake tree (a fake steam.sh
# in a real bootstrap tar, a real zip, a real provider tar), fake mount tables, a fake desktop and a fake /proc. --env (the pure
# environment), --check and what it names, root's hand-over, the first and second start with their stages and exit code,
# --status, one start at a time, the end after a signal, --stop; GM-2b: the stand-in over steamrt64/reaper, on the fake tree (a fake
# stand-in: the real one has its own tests, user/ports/steam/reaper/tests); files/realpath; GM-PROTON: PROTON_USE_WOW64=1 in
# the environment, --check's Proton lines. Wave 62: portald on Steam's own bus for the file dialog's portal.
# GM-6s: a second start with one steam:// URL while the client runs goes to it (a fake steam.sh records it), bounded.
# Host only, a few seconds; nothing of Steam runs (Georg 30.10.), no QEMU, no screen. Red when it cannot do its work.
# proves: the steam launcher's environment, check, hand-over, first and second start, status, stop, reaper stand-in, steam:// forwarding and the portal on Steam's bus work on a fake tree, and its reaper watcher starts no program per /proc entry while Steam runs
# run: gate
# vcpus: 0
# mem: 0
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
wt=${BITSOS_ROOT:-$(cd "$here/../../.." && pwd)}
RUN_DIR=${BITSOS_RUN_DIR:-$wt/target/sx/steam-launcher}
R=$RUN_DIR/fake
L=$wt/user/ports/steam/bitsos/steam
BB=$wt/user/ports/busybox/out/busybox
if [ ! -x "$BB" ]; then
  V2_OFFLINE=1 sh "$wt/user/ports/busybox/build.sh" >/dev/null 2>&1 || true
fi
[ -x "$BB" ] || { echo "RED: no BusyBox build ($BB): user/ports/busybox/build.sh"; exit 1; }
for t in xz python3; do command -v $t >/dev/null || { echo "RED: no $t on this host"; exit 1; }; done
rm -rf "$R"; mkdir -p "$R/bin" "$R/rootbin" "$R/run" "$R/data/home/1000" "$R/proc" "$R/x11" "$R/xdg" "$R/user"
fails=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); echo "     output: $(tr '\n' '|' <"$R/out" | cut -c1-600)"; fi; }

for a in $("$BB" --list); do ln -sf "$BB" "$R/bin/$a"; done
rm -f "$R/bin/pidof" "$R/bin/id" "$R/bin/chpst" "$R/bin/df"
printf '#!%s sh\n[ "$1" = bitscomp ] && [ -n "$FAKE_BITSCOMP" ] && echo "$FAKE_BITSCOMP"\nexit 0\n' "$BB" >"$R/bin/pidof"
printf '#!%s sh\n[ "$1" != -G ] || { echo "${FAKE_GROUPS:-1000}"; exit 0; }\necho "${FAKE_UID:-1000}"\n' "$BB" >"$R/bin/id"
printf '#!%s sh\n[ -z "$FAKE_NO_DROP" ] || exit 111\n[ "$1" = -u ] && shift 2 && FAKE_UID=1000 exec "$@"\nexit 111\n' "$BB" >"$R/bin/chpst"
printf '#!%s sh\necho "Filesystem 1K-blocks Used Available Use%% Mounted"\necho "/dev/x 99999999 1 ${FAKE_FREE:-90000000} 1%% /data"\n' "$BB" >"$R/bin/df"
printf '#!%s sh\ncase "$*" in\n  "ctl xwayland") echo "${FAKE_XW:-xwayland display=:0 state=idle pid=0 starts=0}" ;;\n  "ctl list") echo "toplevel app_id=steam x11=0x1" ;;\n  *) exit 2 ;;\nesac\n' "$BB" >"$R/bin/bitscomp"
printf '#!%s sh\nexec %s sh "$@"\n' "$BB" "$BB" >"$R/bash"
# Wave 62: a fake portald that says how it was started and stays until it is ended.
printf '#!%s sh\necho "$*" >"%s/portald-args"\ntrap "echo ended >%s/portald-ended; exit 0" TERM\nwhile :; do sleep 0.1; done\n' "$BB" "$R" "$R" >"$R/portald"
chmod +x "$R/bin/pidof" "$R/bin/id" "$R/bin/chpst" "$R/bin/df" "$R/bin/bitscomp" "$R/bash" "$R/portald"
# The desktop's X socket and (below) its Wayland socket: real sockets, as the launcher's -S wants.
python3 -I - "$R" <<'PY'
import socket, sys
s = socket.socket(socket.AF_UNIX)
s.bind(sys.argv[1] + "/x11/X0")
PY

# The fake tree: real archive formats, fake contents.
T=$R/mnt/BITSOS2/steam
X=$R/src
mkdir -p "$T/package" "$T/bin" "$X/boot/ubuntu12_32" "$X/zip/steamrt64" "$X/gfx/gfx/usr/lib"
# A fake dbus-daemon behind a fake Mesa ld.so: it makes the socket it is told to and stays.
mkdir -p "$R/mesa/lib" "$T/dbus"
cat >"$R/mesa/lib/ld-linux-x86-64.so.2" <<'FAKE'
#!/usr/bin/python3 -I
import signal, socket, sys
a = [x for x in sys.argv if x.startswith("--address=unix:path=")][0].split("=", 2)[2]
socket.socket(socket.AF_UNIX).bind(a)
signal.pause()
FAKE
chmod 755 "$R/mesa/lib/ld-linux-x86-64.so.2"
echo fake >"$T/dbus/dbus-daemon"
echo fake >"$T/dbus/session.conf"
cat >"$X/boot/steam.sh" <<'S'
# GM-6s: the client's forward of a steam:// URL to a running Steam: records what it got, where (beside the tree), and ends.
case "$*" in steam://*)
  F=$PWD/..
  echo "$*" >>"$F/fake-forwarded"
  env | sort >"$F/fake-forward-env"
  [ ! -e /proc/self/fd/9 ] || echo open >"$F/fake-forward-fd9"
  # Hangs with a child of its own: the deadline must reach both (the forward's process group).
  if [ -e "$F/fake-forward-hang" ]; then sleep 30 & echo $! >"$F/fake-forward-child"; wait; fi
  exit "$(cat "$F/fake-forward-rc" 2>/dev/null || echo 0)" ;;
esac
if [ -e "$PWD/fake-hold" ]; then
  # A Steam that takes a moment to end, and says when it has.
  trap 'sleep 1; touch "$PWD/term-done"; exit 9' TERM
  echo $$ >"$PWD/up.new"; mv "$PWD/up.new" "$PWD/up"
  n=0; while [ $n -lt 300 ]; do sleep 0.1; n=$((n + 1)); done
  exit 3
fi
# A client whose web helper comes up: the launcher's moment for the stand-in.
if [ -e "$PWD/fake-proc" ]; then
  P=$(cat "$PWD/fake-proc")
  mkdir -p "$P/7777"; echo steamwebhelper >"$P/7777/comm"
  sleep 1
  rm -rf "$P/7777"
fi
echo "fake steam.sh args: $*"
env | sort > "$PWD/env-steam-saw"
touch "$PWD/ran-$$"
exit "$(cat "$PWD/fake-rc" 2>/dev/null || echo 0)"
S
echo fake >"$X/boot/ubuntu12_32/steam"
tar -C "$X/boot" -cJf "$T/bootstraplinux_ubuntu12_32.tar.xz" .
printf 'fake elf\n' >"$X/zip/steamrt64/steam"
python3 -I -c 'import sys, zipfile; z = zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED); z.write(sys.argv[2], "steamrt64/steam"); z.close()' "$T/package/steam_steamrt_ubuntu12.zip.abc" "$X/zip/steamrt64/steam"
echo other >"$T/package/bins_steamrt_ubuntu12.zip.def"
echo manifest >"$T/package/steam_client_publicbeta_ubuntu12.manifest"
echo libc >"$X/gfx/gfx/usr/lib/libc.so.6"
tar -C "$X/gfx" -czf "$T/gfx.tar.gz" gfx
cp "$wt/user/ports/steam/files/realpath" "$T/bin/realpath"
printf 'steam-launcher d 1\nclient publicbeta 123 abc\nruntime steamrt3c 3c\ngfx user/ports/steamrt sum1\n' >"$T/VERSION.txt"

# The stand-in's source, as /bin/reaper on the image; what Valve's and another 64-bit file begin with.
printf '\177ELF\002 the stand-in\n' >"$R/standin"; chmod 644 "$R/standin"
printf '\177ELF\001 valve reaper\n' >"$R/original"
printf '\177ELF\002 older stand-in\n' >"$R/older"
M_EXT4=$R/mounts.ext4 M_VFAT=$R/mounts.vfat M_NONE=$R/mounts.none M_RO=$R/mounts.ro
echo "/dev/x $R/data ext4 rw,relatime 0 0" >"$M_EXT4"
echo "/dev/x $R/data vfat rw,relatime 0 0" >"$M_VFAT"
echo "rootfs / tmpfs rw 0 0" >"$M_NONE"
echo "/dev/x $R/data ext4 ro,relatime 0 0" >"$M_RO"
python3 -I - "$R/xdg/wayland-bits-0" <<'PY'
import socket, sys
s = socket.socket(socket.AF_UNIX)
s.bind(sys.argv[1])
PY
launch() {
  exec env -i PATH="$R/bin" SB_TREE="$T" SB_DATA="$R/data" SB_MOUNTS="${MOUNTS:-$M_EXT4}" SB_DATA_STATE="$R/run/data-state" SB_USER_RUN="$R/user" \
    SB_BASH="$R/bash" SB_X11_DIR="$R/x11" SB_PATH="$R/bin" SB_PROC="$R/proc" SB_REAPER="$R/standin" SB_REAPER_WAIT=0.1 STEAM_SILENT=1 SB_MESA="$R/mesa" XDG_RUNTIME_DIR="$R/xdg" WAYLAND_DISPLAY=wayland-bits-0 SB_PORTALD="${PORTALD:-$R/portald}" \
    "$@" "$BB" sh "$L" $ARGS
}
run() { # FAKE_* and SB_* in the environment; output in $R/out, code in $rc
  (launch "$@") >"$R/out" 2>&1
  rc=$?
}
e() { grep -q "^$1\$" "$R/out"; }

ARGS=--env; run
check "--env: HOME on the data volume, no start" 'e "HOME=$R/data/home/1000" && [ ! -e "$R/data/home/1000/.local" ]'
check "--env: DISPLAY=:0, X11 only, no Wayland" 'e "DISPLAY=:0" && e "XDG_SESSION_TYPE=x11" && ! grep -q "^WAYLAND_DISPLAY=" "$R/out"'
check "--env: the provider on the data volume, x86_64 only" 'e "PRESSURE_VESSEL_GRAPHICS_PROVIDER=$R/data/home/1000/.local/share/bitsos-steam/gfx" && e "PRESSURE_VESSEL_ARCHITECTURES=x86_64-linux-gnu"'
check "--env: Proton's 64-bit-only Wine for every game" 'e "PROTON_USE_WOW64=1"'
check "--env: the tree's realpath first on PATH" 'e "PATH=$T/bin:/bin:/sbin:/usr/bin"'
check "--env: no sound, the session bus, no system bus" '! e "LIBGL_ALWAYS_SOFTWARE=1" && e "SDL_AUDIODRIVER=dummy" && e "ALSA_CONFIG_PATH=$R/data/home/1000/.local/share/bitsos-steam/asound.conf" && e "DBUS_SESSION_BUS_ADDRESS=unix:path=$R/xdg/bus" && e "DBUS_SYSTEM_BUS_ADDRESS=disabled:"'
check "--env: nothing else from outside, no credential, no library path" '! grep -qiE "^(LD_LIBRARY_PATH|.*(PASSWORD|TOKEN|SECRET|CREDENTIAL).*)=" "$R/out" && [ "$(wc -l <"$R/out")" -le 20 ]'
check "--env: not verbose unless asked" '! grep -q VERBOSE "$R/out"'
run SB_VERBOSE=1
check "--env: verbose when asked" 'e "PRESSURE_VESSEL_VERBOSE=1"'

ARGS=--check; run
check "--check green with everything there" '[ $rc = 0 ] && grep -q "tree $T: ok, publicbeta 123" "$R/out" && grep -q "bash: $R/bash" "$R/out" && grep -q "display=:0" "$R/out" && grep -q "on ext4" "$R/out" && grep -q "installed: not yet" "$R/out" && grep -q "reaper: none yet at .*steamrt64/reaper: no game can start" "$R/out"'
check "--check writes nothing" '[ ! -e "$R/data/home/1000/.local" ] && [ ! -e "$R/user/steam" ]'
check "--check: no Proton yet, said, stays green" '[ $rc = 0 ] && grep -q "proton: none in .*/steamapps/common yet" "$R/out"'
run SB_BASH=/nonexistent/bash
check "--check names a missing /bin/bash and the manifest line" '[ $rc = 1 ] && grep -q "initrd bash host:/usr/bin/bash" "$R/out"'
mv "$T/gfx.tar.gz" "$T/gfx.moved"; run; mv "$T/gfx.moved" "$T/gfx.tar.gz"
check "--check names a missing file of the tree" '[ $rc = 1 ] && grep -q "gfx.tar.gz is missing" "$R/out"'
mv "$T/package/steam_steamrt_ubuntu12.zip.abc" "$R/moved.zip"; run; mv "$R/moved.zip" "$T/package/steam_steamrt_ubuntu12.zip.abc"
check "--check names a missing 64-bit client" '[ $rc = 1 ] && grep -q "the 64-bit client" "$R/out"'
run FAKE_XW="xwayland off"
check "--check: no display on the desktop" '[ $rc = 1 ] && grep -q "holds no display :0" "$R/out"'
run SB_X11_DIR=/nonexistent
check "--check: no X socket" '[ $rc = 1 ] && grep -q "X0 is not there" "$R/out"'
MOUNTS=$M_VFAT run
check "--check: /data on FAT is refused with the reason" '[ $rc = 1 ] && grep -q "is vfat" "$R/out"'
MOUNTS=$M_NONE run
check "--check: no data volume is refused with the reason" '[ $rc = 1 ] && grep -q "no data volume" "$R/out"'
MOUNTS=$M_RO run
check "--check: a read-only volume is refused" '[ $rc = 1 ] && grep -q "no data volume" "$R/out"'
run FAKE_FREE=100
check "--check: too little room is refused with the numbers" '[ $rc = 1 ] && grep -q "has 100 KiB free" "$R/out"'
run FAKE_UID=0
check "root hands over to uid 1000" '[ $rc = 0 ] && grep -q "runs as uid 1000" "$R/out"'
run FAKE_UID=0 FAKE_NO_DROP=1
check "root that cannot hand over refuses" '[ $rc = 1 ] && grep -q "does not run as root" "$R/out"'
run
check "--check names the groups" 'grep -q "runs as uid 1000, groups 1000" "$R/out"'
run FAKE_GROUPS="1000 0"
check "--check: root's group left over is refused" '[ $rc = 1 ] && grep -q "still has group 0 (1000 0)" "$R/out"'

RT=$R/data/home/1000/.local/share/Steam
BITS=$R/data/home/1000/.local/share/bitsos-steam
ST=$R/user/steam/stages
ARGS="-cef-disable-sandbox"; run
check "first start: Steam's code comes back" '[ $rc = 0 ]'
check "first start: the stages, in order" '[ "$(sed -E "s/^[0-9]+ stage=([a-z-]+).*/\1/" "$ST" | tr "\n" " ")" = "start xwayland data install provider bus portal steam ended " ]'
check "first start: portald on Steam's own bus with the desktop's dialog socket, ended with the bus" '[ "$(cat "$R/portald-args")" = "serve --on unix:path=$R/xdg/bus --desk $R/xdg/wayland-bits-0.dialog" ] && grep -q "stage=portal on $R/xdg/bus, pid " "$ST" && [ "$(cat "$R/portald-ended" 2>/dev/null)" = ended ]'
check "first start: the bootstrap and ~/.steam links" '[ -f "$RT/steam.sh" ] && [ "$(readlink "$R/data/home/1000/.steam/steam")" = "$RT" ] && [ "$(readlink "$R/data/home/1000/.steam/root")" = "$RT" ]'
check "first start: package/ seeded, beta and 64-bit opt-in" '[ -f "$RT/package/steam_steamrt_ubuntu12.zip.abc" ] && [ -f "$RT/package/steam_client_publicbeta_ubuntu12.manifest" ] && [ "$(cat "$RT/package/beta")" = publicbeta ] && [ -e "$RT/.steam-enable-steamrt64-client" ]'
check "first start: steamrt64/steam out of its zip, executable" '[ -x "$RT/steamrt64/steam" ] && grep -q "fake elf" "$RT/steamrt64/steam"'
check "first start: no copy left half-done" '[ -z "$(find "$RT/package" -name "*.part")" ]'
check "first start: the provider unpacked, the null sound device" '[ -f "$BITS/gfx/usr/lib/libc.so.6" ] && [ "$(cat "$BITS/gfx/.bitsos-version")" = sum1 ] && grep -q "type null" "$BITS/asound.conf"'
check "steam.sh got the arguments, no software flags" 'grep -q "fake steam.sh args: -cef-disable-sandbox$" "$R/user/steam/steam.log"'
check "steam.sh ran in Steam's root with the clean environment" 'grep -q "^HOME=$R/data/home/1000$" "$RT/env-steam-saw" && grep -q "^DISPLAY=:0$" "$RT/env-steam-saw" && ! grep -q "^WAYLAND_DISPLAY" "$RT/env-steam-saw"'
check "the log holds stages and Steam's output" 'grep -q "stage=steam" "$R/user/steam/steam.log" && grep -q "stage=ended code 0" "$R/user/steam/steam.log"'
rm -f "$R/portald-args"
PORTALD=$R/no-portald run
check "without portald Steam starts all the same, with its own dialog, said" '[ $rc = 0 ] && grep -q "stage=portal no $R/no-portald: Steam shows its own file dialog" "$ST" && [ ! -e "$R/portald-args" ]'
echo steam-updated-it >"$RT/steamrt64/steam"
touch "$BITS/gfx/stays"
echo 7 >"$RT/fake-rc"
run
rm -f "$RT/fake-rc"
check "second start: Steam's exit code comes back" '[ $rc = 7 ] && grep -q "stage=ended code 7" "$ST"'
check "second start: installs nothing again" 'grep -q "stage=install already, publicbeta 123" "$ST" && grep -q "stage=provider already" "$ST" && [ -e "$BITS/gfx/stays" ] && grep -q steam-updated-it "$RT/steamrt64/steam"'
sed -i 's/client publicbeta 123 abc/client publicbeta 124 abd/; s/ sum1/ sum2/' "$T/VERSION.txt"
run
check "a new tree seeds again, keeps what Steam updated, replaces the provider" '[ $rc = 0 ] && grep -q "stage=install seeding" "$ST" && grep -q steam-updated-it "$RT/steamrt64/steam" && [ ! -e "$BITS/gfx/stays" ] && [ "$(cat "$BITS/gfx/.bitsos-version")" = sum2 ]'
# GM-2b: the stand-in over steamrt64/reaper, once Steam's file check is over (the web helper runs).
echo "$R/proc" >"$RT/fake-proc"
RP_=$RT/steamrt64/reaper
reaper_stage() { grep "stage=reaper" "$ST" | tail -n 1 | grep -q "stage=reaper $1"; }
no_part() { [ -z "$(find "$RT/steamrt64" -name "*.part")" ]; }
ARGS=
rm -f "$RP_"; run
check "reaper: none there, the stand-in is put, says so" '[ $rc = 0 ] && cmp -s "$R/standin" "$RP_" && reaper_stage "stand-in, over: none yet" && no_part'
check "reaper: a real executable file, not a link" '[ -f "$RP_" ] && [ ! -L "$RP_" ] && [ -x "$RP_" ] && [ -w "$RP_" ]'
run
check "reaper: already there, no new stage" '[ $rc = 0 ] && cmp -s "$R/standin" "$RP_" && ! grep -q "stage=reaper" "$ST"'
check "reaper: nothing before Steam's file check" '[ "$(sed -E "s/^[0-9]+ stage=([a-z-]+).*/\1/" "$ST" | grep -c "^reaper$")" = 0 ]'
ARGS=--check; run
check "reaper: --check says stand-in" '[ $rc = 0 ] && grep -q "reaper: stand-in at $RP_" "$R/out"'
cp "$R/original" "$RP_"
run
check "reaper: --check says original, changes nothing, stays green" '[ $rc = 0 ] && grep -q "reaper: original (i386) at $RP_: no game can start through it until the next steam start" "$R/out" && cmp -s "$R/original" "$RP_"'
ARGS=; run
check "reaper: Steam restored the original, the next start replaces it and says so" '[ $rc = 0 ] && cmp -s "$R/standin" "$RP_" && [ -x "$RP_" ] && reaper_stage "stand-in, over: original (i386)" && no_part'
cp "$R/older" "$RP_"
ARGS=--check; run
check "reaper: --check tells another file from the original" '[ $rc = 0 ] && grep -q "reaper: another file at $RP_" "$R/out"'
ARGS=; run
check "reaper: an older stand-in is replaced too" '[ $rc = 0 ] && cmp -s "$R/standin" "$RP_" && reaper_stage "stand-in, over: another file"'
mv "$RT/steamrt64" "$RT/steamrt64.moved"
rm -f "$RT/steamrt64.moved/reaper"
run
check "reaper: makes the folder when Steam's tree has none" '[ $rc = 0 ] && cmp -s "$R/standin" "$RP_"'
rm -rf "$RT/steamrt64"; mv "$RT/steamrt64.moved" "$RT/steamrt64"
cp "$R/original" "$RP_"
mv "$R/standin" "$R/standin.moved"
ARGS=--check; run
check "reaper: --check is red without the stand-in on the image" '[ $rc = 1 ] && grep -q "the stand-in $R/standin is missing" "$R/out"'
ARGS=; run
check "reaper: Steam runs on without the stand-in, its stage says why" 'grep -q "stage=reaper-failed the stand-in $R/standin is missing" "$ST" && cmp -s "$R/original" "$RP_"'
mv "$R/standin.moved" "$R/standin"
mv "$R/bin/cp" "$R/cp.real"
printf '#!%s sh\necho "cp: No space left on device" >&2\nexit 1\n' "$BB" >"$R/bin/cp"; chmod +x "$R/bin/cp"
run
rm "$R/bin/cp"; mv "$R/cp.real" "$R/bin/cp"
check "reaper: a copy that fails says so at its stage, leaves what was there, no half file" 'grep -q "stage=reaper-failed cannot put the stand-in .*there is still: original (i386)" "$ST" && cmp -s "$R/original" "$RP_" && no_part'
run
check "reaper: the start after that is whole" '[ $rc = 0 ] && cmp -s "$R/standin" "$RP_" && reaper_stage "stand-in, over: original (i386)"'
check "Steam itself gets PROTON_USE_WOW64=1" 'grep -q "^PROTON_USE_WOW64=1$" "$RT/env-steam-saw"'
PC=$RT/steamapps/common
mkdir -p "$PC/Proton 10.0/files/bin-wow64" "$PC/Proton 9.0 (Beta)/files/bin" "$PC/Proton - Experimental/files/bin-wow64" "$PC/Proton Hotfix"
for p_ in "Proton 10.0" "Proton 9.0 (Beta)" "Proton - Experimental"; do echo fake >"$PC/$p_/proton"; done
echo fake >"$PC/Proton 10.0/files/bin-wow64/wine"; echo fake >"$PC/Proton - Experimental/files/bin-wow64/wine"; echo fake >"$PC/Proton 9.0 (Beta)/files/bin/wine"
ARGS=--check; run
check "--check: each Proton with its WoW64 Wine, green" '[ $rc = 0 ] && grep -q "proton: Proton 10.0: files/bin-wow64/wine there (WoW64, runs on V2)" "$R/out" && grep -q "proton: Proton - Experimental: files/bin-wow64/wine there" "$R/out"'
check "--check: a Proton without it is named, still green" '[ $rc = 0 ] && grep -q "proton: Proton 9.0 (Beta): no files/bin-wow64/wine: its classic Wine is 32-bit" "$R/out"'
check "--check: a folder without the proton script is no Proton" '! grep -q "Proton Hotfix" "$R/out" && ! grep -q "proton: none" "$R/out"'
rm -rf "$PC"
ARGS=

rm -f "$RT/fake-proc"
MOUNTS=$M_VFAT run
check "a refused start says the stage" '[ $rc = 1 ] && tail -n 1 "$ST" | grep -q "stage=data-failed data: .* is vfat"'
run FAKE_XW="xwayland off"
check "a start without X says the stage" '[ $rc = 1 ] && tail -n 1 "$ST" | grep -q "stage=xwayland-failed"'

mkdir -p "$R/proc/4242" "$R/proc/4343"
ln -s "$RT/steamrt64/steam" "$R/proc/4242/exe"
echo steamwebhelper >"$R/proc/4343/comm"
ARGS=--status; run
check "--status: last stage, programs by exe and by comm, windows, logs" 'grep -q "last stage: .*stage=xwayland-failed" "$R/out" && grep -q "process steam: 4242" "$R/out" && grep -q "process steamwebhelper: 4343" "$R/out" && grep -q "window: toplevel app_id=steam x11=0x1" "$R/out" && grep -q "log: $R/user/steam/steam.log" "$R/out"'

# One start at a time, and the end after a signal. A launcher left alone runs on: every path below ends it, this is the safety net.
rm -rf "$R/proc/4242" "$R/proc/4343"
BG= HELPER=
cleanup() { for p in $BG $HELPER ${STRANGER:-} $(cat "$RT/up" 2>/dev/null); do kill -KILL "$p" 2>/dev/null; done; }
trap cleanup EXIT
upto() { n=0; while [ $n -lt 100 ]; do eval "$1" && return 0; sleep 0.1; n=$((n + 1)); done; return 1; }
start_held() { # a launcher in the background whose Steam stays up; sets BG
  rm -f "$RT/up" "$RT/term-done"; touch "$RT/fake-hold"
  ARGS= launch >"$R/bg.out" 2>&1 &
  BG=$!
  upto '[ -e "$RT/up" ]' || echo "FAIL the held Steam does not come up: $(cat "$R/bg.out")"
  mkdir -p "$R/proc/$BG"; printf 'sh\0%s\0' "$L" >"$R/proc/$BG/cmdline"
}
# A program of Steam's (steamwebhelper unless named) that the fake /proc shows and that TERM really ends; sets HELPER.
start_helper() {
  "$BB" sh -c 'mkdir -p "$1/proc/$$"; echo "$2" >"$1/proc/$$/comm"; trap "rm -rf \"\$1/proc/\$\$\"; exit 0" TERM; n=0; while [ $n -lt 300 ]; do sleep 0.1; n=$((n + 1)); done' x "$R" "${1:-steamwebhelper}" &
  HELPER=$!
  upto '[ -e "$R/proc/$HELPER/comm" ]' || echo "FAIL the fake helper does not come up"
}
start_held
check "the lock names the launcher" '[ "$(cat "$R/user/steam/lock")" = "$BG" ]'
cp "$ST" "$R/stages.before"; cp "$R/user/steam/steam.log" "$R/log.before"; ls -lR "$RT" >"$R/tree.before"
ARGS=; run
check "a second start is refused and says who runs" '[ $rc = 1 ] && grep -q "already running (launcher $BG, .*stage=steam" "$R/out"'
check "a second start changes nothing: stages, log, tree" 'cmp -s "$ST" "$R/stages.before" && cmp -s "$R/user/steam/steam.log" "$R/log.before" && { ls -lR "$RT" | cmp -s - "$R/tree.before"; } && [ "$(cat "$R/user/steam/lock")" = "$BG" ]'
# GM-6s: one steam:// URL while Steam's client runs goes to it; anything else stays refused.
U=steam://rungameid/32360
FW=$RT/..
SD=$R/data/home/1000/.steam
# Steam's client as the forward sees it: a steam process, the FIFO ~/.steam/steam.pipe, a live pid in ~/.steam/steam.pid.
client_up() { mkdir -p "$R/proc/4242" "$SD"; ln -sfn "$RT/steamrt64/steam" "$R/proc/4242/exe"; [ -p "$SD/steam.pipe" ] || "$BB" mkfifo "$SD/steam.pipe"; echo 4242 >"$SD/steam.pid"; }
client_down() { rm -rf "$R/proc/4242" "$SD/steam.pipe" "$SD/steam.pid"; }
unchanged() { [ ! -e "$FW/fake-forwarded" ] && cmp -s "$ST" "$R/stages.before" && cmp -s "$R/user/steam/steam.log" "$R/log.before"; }
ARGS=$U; run SB_FORWARD_READY=1
check "a URL before Steam's client runs waits (bounded), is not handed over, changes nothing" '[ $rc = 1 ] && grep -q "client does not run (yet): $U not handed over (waited 1 s)" "$R/out" && unchanged'
mkdir -p "$R/proc/4242" "$SD"; ln -s "$RT/steamrt64/steam" "$R/proc/4242/exe"
ARGS=$U; run SB_FORWARD_READY=0
check "a steam process without its pipe (starting or ending) is not handed a URL" '[ $rc = 1 ] && grep -q "no pipe $SD/steam.pipe" "$R/out" && unchanged'
"$BB" mkfifo "$SD/steam.pipe"; echo 999999 >"$SD/steam.pid"
ARGS=$U; run SB_FORWARD_READY=0
check "a stale pipe whose client has ended is not handed a URL" '[ $rc = 1 ] && grep -q "client 999999 of $SD/steam.pid has ended" "$R/out" && unchanged'
rm -f "$SD/steam.pid"
( sleep 0.6; echo 4242 >"$SD/steam.pid" ) &
ARGS=$U; run SB_FORWARD_READY=10
check "forward: a URL goes to the running client (its steam.sh), code 0" '[ $rc = 0 ] && [ "$(cat "$FW/fake-forwarded")" = "$U" ] && grep -q "stage forward $U to the running client" "$R/out"'
check "forward: one stage line in the log, stages, lock and tree untouched" '[ "$(diff "$R/log.before" "$R/user/steam/steam.log" | grep -c "^> .*stage=forward $U to the running client (steam.sh)")" = 1 ] && [ "$(($(wc -l <"$R/user/steam/steam.log") - $(wc -l <"$R/log.before")))" = 1 ] && cmp -s "$ST" "$R/stages.before" && { ls -lR "$RT" | cmp -s - "$R/tree.before"; } && [ "$(cat "$R/user/steam/lock")" = "$BG" ]'
check "forward: the launcher's environment, the desktop's bus, no lock fd" 'grep -qx "DISPLAY=:0" "$FW/fake-forward-env" && grep -qx "PROTON_USE_WOW64=1" "$FW/fake-forward-env" && grep -qx "DBUS_SESSION_BUS_ADDRESS=unix:path=$R/xdg/bus" "$FW/fake-forward-env" && grep -qx "HOME=$R/data/home/1000" "$FW/fake-forward-env" && [ ! -e "$FW/fake-forward-fd9" ]'
cp "$R/user/steam/steam.log" "$R/log.before"; rm -f "$FW/fake-forwarded"
for a in "-foo" "$U -foo" "steam://run/1;x"; do
  ARGS=$a; run
  check "still refused while Steam runs: '$a'" '[ $rc = 1 ] && grep -q "already running (launcher $BG\|not a plain steam:// URL" "$R/out" && [ ! -e "$FW/fake-forwarded" ] && cmp -s "$R/user/steam/steam.log" "$R/log.before" && cmp -s "$ST" "$R/stages.before"'
done
echo 5 >"$FW/fake-forward-rc"
ARGS=$U; run
check "forward: the client's own code when it fails, said in the log" '[ $rc = 5 ] && tail -n 1 "$R/user/steam/steam.log" | grep -q "stage=forward-failed $U: code 5" && cmp -s "$ST" "$R/stages.before"'
rm -f "$FW/fake-forward-rc"; touch "$FW/fake-forward-hang"
ARGS=$U; run SB_FORWARD_WAIT=1
check "forward: a client that does not answer gets TERM after the deadline" '[ $rc = 1 ] && grep -q "did not answer in 1 s" "$R/out" && tail -n 1 "$R/user/steam/steam.log" | grep -q "stage=forward-failed $U: the client did not answer" && [ ! -e "$R/user/steam/forward-late."* ] && cmp -s "$ST" "$R/stages.before"'
check "forward: the deadline reaches what the client started too (its process group)" 'c=$(cat "$FW/fake-forward-child") && upto "! kill -0 $c 2>/dev/null"'
rm -rf "$FW/fake-forward-hang" "$FW/fake-forwarded" "$FW/fake-forward-child"; client_down
ARGS=--check; run
check "--check says a launcher runs, and stays green" '[ $rc = 0 ] && grep -q "running: launcher $BG, .*stage=steam" "$R/out"'
ARGS=--status; run
check "--status names the launcher" 'grep -q "launcher: $BG" "$R/out"'
start_helper
kill -TERM $BG
wait $BG
bgrc=$?
check "TERM: the launcher ends only after Steam has, with Steam's own code" '[ $bgrc = 9 ] && [ -e "$RT/term-done" ] && tail -n 1 "$ST" | grep -q "stage=ended code 9"'
check "TERM: what is left of Steam goes too" '! kill -0 $HELPER 2>/dev/null && [ ! -e "$R/proc/$HELPER" ]'
ARGS=--status; run
check "--status after the end: no launcher" 'grep -q "launcher: none" "$R/out"'
start_helper
ARGS=; run
check "a start with Steam's programs left and no launcher is refused" '[ $rc = 1 ] && grep -q "still running without a launcher: $HELPER" "$R/out" && tail -n 1 "$ST" | grep -q "stage=ended code 9"'
client_up
ARGS=$U; run
check "forward: a URL goes to a client left without a launcher too" '[ $rc = 0 ] && [ "$(cat "$FW/fake-forwarded")" = "$U" ] && tail -n 1 "$ST" | grep -q "stage=ended code 9"'
rm -f "$FW/fake-forwarded"
# Without the client's steam.sh the forward goes to steamrt64/steam itself.
mv "$RT/steam.sh" "$R/steam.sh.away"; mv "$RT/steamrt64/steam" "$R/steamrt64.away"
printf '#!%s sh\necho "$*" >>"$PWD/../fake-forwarded"\n' "$BB" >"$RT/steamrt64/steam"; chmod +x "$RT/steamrt64/steam"
ARGS=$U; run
check "forward: without steam.sh the URL goes to steamrt64/steam, the log says so" '[ $rc = 0 ] && [ "$(cat "$FW/fake-forwarded")" = "$U" ] && tail -n 1 "$R/user/steam/steam.log" | grep -q "stage=forward $U to the running client (steamrt64/steam)"'
mv "$R/steam.sh.away" "$RT/steam.sh"; mv -f "$R/steamrt64.away" "$RT/steamrt64/steam"
rm -f "$FW/fake-forwarded"; client_down
ARGS=--check; run
check "--check names them too" '[ $rc = 1 ] && grep -q "still running without a launcher: $HELPER" "$R/out"'
kill -TERM $HELPER; wait $HELPER 2>/dev/null
start_held
start_helper reaper
ARGS=--status; run
check "--status names a running reaper" 'grep -q "process reaper: $HELPER" "$R/out"'
kill -TERM $BG
wait $BG 2>/dev/null
check "TERM: a game's reaper gets it too (it hands it to the game)" '! kill -0 $HELPER 2>/dev/null && [ ! -e "$R/proc/$HELPER" ]'
# W67-4: while Steam runs, the watcher puts the stand-in once the web helper runs and again after an update put Valve's back, and
# starts no program per /proc entry for it (in the jam of 03.12. it started one readlink per entry every 5 s). Counted on 200 more
# fake processes by wrappers for the two programs the old look started per entry.
n_=2000; while [ $n_ -lt 2200 ]; do mkdir -p "$R/proc/$n_"; echo other >"$R/proc/$n_/comm"; n_=$((n_ + 1)); done
for a in readlink cat; do rm -f "$R/bin/$a"; printf '#!%s sh\necho "$*" >>"%s/per-proc"\nexec %s %s "$@"\n' "$BB" "$R" "$BB" "$a" >"$R/bin/$a"; chmod +x "$R/bin/$a"; done
: >"$R/per-proc"
cp "$R/original" "$RP_"
start_held
# Five ticks with Steam up and no web helper yet (its file check): a stand-in now would mean a repair and a new start.
sleep 0.5
check "watcher: no stand-in while Steam runs and no web helper does (its file check)" 'cmp -s "$R/original" "$RP_"'
start_helper
check "watcher: the stand-in lands while Steam runs, once the web helper runs" 'upto "cmp -s \"$R/standin\" \"$RP_\""'
per_proc() { grep -c "$R/proc/" "$R/per-proc"; }
c1_=$(per_proc)
sleep 1
cp "$R/original" "$RP_"
check "watcher: an update that puts Valve's reaper back gets the stand-in again while Steam runs" 'upto "cmp -s \"$R/standin\" \"$RP_\""'
sleep 0.5
c2_=$(per_proc)
check "watcher: no program per /proc entry over 15 ticks (was $c1_, now $c2_)" '[ "$c2_" = "$c1_" ]'
n_=2000; while [ $n_ -lt 2200 ]; do rm -rf "$R/proc/$n_"; n_=$((n_ + 1)); done
for a in readlink cat; do rm -f "$R/bin/$a"; ln -sf "$BB" "$R/bin/$a"; done
kill -TERM $HELPER; wait $HELPER 2>/dev/null
kill -TERM $BG
wait $BG 2>/dev/null
rm -rf "$R/proc/$BG"
start_held
kill -KILL $BG
wait $BG 2>/dev/null
orphan=$(cat "$RT/up")
old_portal=$(cat "$R/user/steam/portal.pid")
old_bus=$(cat "$R/user/steam/bus.pid")
# The fake /proc shows them as the real one does: their command lines name the bus.
for p in $old_portal $old_bus; do mkdir -p "$R/proc/$p"; cp "/proc/$p/cmdline" "$R/proc/$p/cmdline"; done
rm -f "$RT/fake-hold"
ARGS=; run
check "a killed launcher leaves no lock, though its Steam lives on" '[ $rc = 0 ] && kill -0 "$orphan" 2>/dev/null && tail -n 1 "$ST" | grep -q "stage=ended code 0"'
check "a killed launcher's portald goes with the next start" '[ -n "$old_portal" ] && upto "! kill -0 $old_portal 2>/dev/null" && [ ! -e "$R/user/steam/portal.pid" ]'
check "a killed launcher's dbus-daemon goes with the next start" '[ -n "$old_bus" ] && upto "! kill -0 $old_bus 2>/dev/null" && [ ! -e "$R/user/steam/bus.pid" ]'
rm -rf "$R/proc/$old_portal" "$R/proc/$old_bus"
kill -KILL "$orphan" 2>/dev/null
# A left pid that is another program's by now (its command line names no bus) stays alive.
"$BB" sleep 60 &
STRANGER=$!
mkdir -p "$R/proc/$STRANGER"; printf '%s\0' sleep 60 >"$R/proc/$STRANGER/cmdline"
echo $STRANGER >"$R/user/steam/portal.pid"; echo $STRANGER >"$R/user/steam/bus.pid"
ARGS=; run
check "a left pid of another program is not ended" '[ $rc = 0 ] && kill -0 $STRANGER 2>/dev/null && [ ! -e "$R/user/steam/portal.pid" ] && [ ! -e "$R/user/steam/bus.pid" ]'
kill -KILL $STRANGER 2>/dev/null; wait $STRANGER 2>/dev/null
rm -rf "$R/proc/$STRANGER"
start_held
ARGS=--stop; run
wait $BG 2>/dev/null
check "--stop before Steam answers ends the launcher, says stopped only then" '[ $rc = 0 ] && grep -q "steam: stopped" "$R/out" && ! kill -0 $BG 2>/dev/null'
rm -f "$RT/fake-hold"
mv "$R/bin/flock" "$R/flock.real"
printf '#!%s sh\necho "flock: Function not implemented" >&2\nexit 1\n' "$BB" >"$R/bin/flock"; chmod +x "$R/bin/flock"
ARGS=; run
rm "$R/bin/flock"; mv "$R/flock.real" "$R/bin/flock"
check "a lock that cannot be taken says why, starts nothing" '[ $rc = 1 ] && grep -q "cannot take .*lock: flock: Function not implemented" "$R/out"'
run FAKE_GROUPS="0 1000"
check "a start with group 0 says the stage" '[ $rc = 1 ] && tail -n 1 "$ST" | grep -q "stage=user-failed"'
trap - EXIT
cleanup

# files/realpath: lexical with --no-symlinks, as GNU's.
ln -s /nonexistent "$R/link"
RP() { (cd "$R" && env PATH="$R/bin" "$BB" sh "$wt/user/ports/steam/files/realpath" "$@"); }
check "realpath --no-symlinks: dots and .. go, the link stays" '[ "$(RP --no-symlinks /a/./b/../c//d/)" = /a/c/d ] && [ "$(RP --no-symlinks "$R/link")" = "$R/link" ]'
check "realpath --no-symlinks: a relative name from the cwd; the root" '[ "$(RP --no-symlinks link)" = "$R/link" ] && [ "$(RP -s /..)" = / ]'
check "realpath: two names" '[ "$(RP --no-symlinks /a /b | tr "\n" " ")" = "/a /b " ]'

[ $fails = 0 ] || { echo "RED: $fails"; exit 1; }
echo "GREEN: the steam launcher"
