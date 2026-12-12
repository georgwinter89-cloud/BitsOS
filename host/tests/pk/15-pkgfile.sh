#!/bin/bash
# PK-F: a package file made by `cargo xtask pkgfile` is what bitspkg reads and installs. The tool runs twice on the
# same inputs (a command, a .desktop with X-BitsOS-Window, a PNG icon, a data file) and must write the same bytes;
# bitspkg (the host build of the static musl binary V2 ships) then installs the file into a scratch root, lists it,
# says it is no Arch package, runs its command through the program's tree, finds the data file under the program's
# usr/share/<name>/, refuses the same file again, and removes it.
# No QEMU, no network, no root; seconds once built.
# proves: xtask pkgfile writes the same package file for the same inputs, and bitspkg's reader installs, lists and removes it; a data file given with --file reaches the installed tree at usr/share/<name>/DEST with its bytes
# run: gate
# vcpus: 0
# mem: 0
set -euo pipefail
ROOT="${BITSOS_ROOT:-$(cd "$(dirname "$0")/../../.." && pwd)}"
RUN="${BITSOS_RUN_DIR:-$ROOT/target/xtask/runs/pk-15-pkgfile}"
red() { echo "RED: $*"; exit 1; }
[ "$(id -u)" != 0 ] || red "runs as a normal user, never as root"
chmod -R u+w "$RUN" 2>/dev/null || true
rm -rf "$RUN" && mkdir -p "$RUN/in" "$RUN/a" "$RUN/b"
RUN="$(realpath "$RUN")"
cat > "$RUN/in/pfdemo" <<'SH'
#!/bin/sh
echo "pfdemo 1.2"
SH
chmod 755 "$RUN/in/pfdemo"
printf '[Desktop Entry]\nType=Application\nName=Pfdemo\nComment=Ein Testprogramm\nExec=pfdemo\nTryExec=/usr/bin/pfdemo\nIcon=pfdemo\nX-BitsOS-Window=pfdemo\n' > "$RUN/in/pfdemo.desktop"
# The smallest PNG (1x1): the icon's size comes from its IHDR.
printf '\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\rIDATx\x9cc\xf8\x0f\x00\x00\x01\x01\x00\x05\x18\xd8N\x00\x00\x00\x00IEND\xaeB`\x82' > "$RUN/in/pfdemo.png"
printf 'Zeile eins\nZeile zwei\n' > "$RUN/in/liste.txt"
cd "$ROOT"
for d in a b; do
    cargo xtask pkgfile --name pfdemo --version 1.2 --bin "$RUN/in/pfdemo" --desktop "$RUN/in/pfdemo.desktop" --icon "$RUN/in/pfdemo.png" --file "$RUN/in/liste.txt=teil/liste.txt" --out "$RUN/$d" > "$RUN/$d.log" 2>&1 \
        || { cat "$RUN/$d.log"; red "xtask pkgfile ($d)"; }
done
F="$RUN/a/pfdemo-1.2-1-x86_64.pkg.tar.zst"
[ -f "$F" ] || red "no $F"
cmp "$F" "$RUN/b/pfdemo-1.2-1-x86_64.pkg.tar.zst" || red "two runs on the same inputs wrote different files"
T="$ROOT/target/user-scenario"
(cd user && env -u RUSTUP_TOOLCHAIN cargo build -q --offline --release --target x86_64-unknown-linux-musl --target-dir "$T" -p bitspkg)
BIN="$T/x86_64-unknown-linux-musl/release/bitspkg"
R="$RUN/root"
mkdir -p "$R"
printf 'cpu_level = "v3"\n\n[[source]]\nname = "fixture"\nservers = ["http://127.0.0.1:9/$repo"]\nsig_db = "optional"\n' > "$RUN/sources.toml"
pkg() { "$BIN" --root "$R" --settings none "$@"; }
pkg install "$F" --sources "$RUN/sources.toml" > "$RUN/install.log" 2>&1 || { cat "$RUN/install.log"; red "bitspkg install of the file"; }
grep -q "nicht aus den Arch-Quellen" "$RUN/install.log" || red "the install does not say the file is no Arch package"
grep -q "Installiert: pfdemo 1.2-1+1" "$RUN/install.log" || { cat "$RUN/install.log"; red "not installed as pfdemo 1.2-1+1"; }
grep -q "Starter: Pfdemo" "$RUN/install.log" || red "the starter is missing"
pkg list | grep -q "^pfdemo current 1.2-1+1 " || red "not listed"
[ "$(sh "$R/apps/pfdemo/current/root/usr/bin/pfdemo")" = "pfdemo 1.2" ] || red "the command does not run from the tree"
[ -f "$R/apps/pfdemo/current/root/usr/share/icons/hicolor/1x1/apps/pfdemo.png" ] || red "the icon is not in the tree"
grep -q "X-BitsOS-Window=pfdemo" "$R/apps/pfdemo/current/root/usr/share/applications/pfdemo.desktop" || red "the window key is not in the tree"
cmp "$RUN/in/liste.txt" "$R/apps/pfdemo/current/root/usr/share/pfdemo/teil/liste.txt" || red "the data file is not in the tree with its bytes"
if pkg install "$F" --sources "$RUN/sources.toml" > "$RUN/again.log" 2>&1; then red "the same file installed twice"; fi
grep -q "dieselbe Fassung" "$RUN/again.log" || { cat "$RUN/again.log"; red "the same version is not said"; }
pkg remove pfdemo > "$RUN/remove.log" 2>&1 || { cat "$RUN/remove.log"; red "remove"; }
[ ! -e "$R/apps/pfdemo" ] || red "pfdemo is still there after the removal"
echo "PASS: xtask pkgfile is reproducible and bitspkg installs, lists and removes its file with its data file"
