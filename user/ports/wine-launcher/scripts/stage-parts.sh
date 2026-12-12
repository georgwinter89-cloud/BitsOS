#!/usr/bin/env bash
# W63 WB: the parts Wine's tree gets beside the wine package (plan/spec/programs.md 7.5), each from a file that
# parts.lock names with its SHA-256 and size:
#   share/wine/mono/wine-mono-<v>/   wine-mono (Arch extra), Wine's .NET: wineboot registers it from here (Wine's
#                                    shared install; its runtime is not copied into the Windows folder)
#   share/wine/gecko/wine-gecko-<v>-x86/, -x86_64/   wine-gecko (Arch extra), Wine's HTML engine, used from here
#   fonts/Carlito-*.ttf, Caladea-*.ttf   metric twins of Calibri and Cambria (Arch extra); the tree's
#                                    30-metric-aliases already maps those names to them
#   dxvk/x64/, dxvk/x32/             DXVK's DLLs (Direct3D 8 to 11 on Vulkan), vkd3d-proton/x64/, vkd3d-proton/x86/
#                                    its DLLs (Direct3D 12 on Vulkan): the launcher copies them into the Windows
#                                    folder as their own instructions say (64-bit to system32, 32-bit to syswow64)
#   LICENSES/<part>/                 each part's licence texts; VERSION.txt gets a line `name version file` per part
# Left out of wine-mono, and nothing else: the three MSBuild portable-library lists whose names hold spaces (a name
# with a space is no word of the stick's package list, host/xtask/src/package/tree.rs), MONO_LEFT_OUT below; MSBuild
# reads them only to build such libraries. wine-mono's links (all inside its own folder) become copies of the files
# they name: FAT has no links. Every other file is the package's byte for byte (host/tests/wn/05-stage.sh).
#   stage-parts.sh --fetch   download what parts.lock names into $WINE_PARTS, each file into its own new empty folder
#   stage-parts.sh --verify  check every file in $WINE_PARTS; prints `name file` per part (05-stage reads it)
#   stage-parts.sh TREE      check, then put the parts into TREE (stage-v2.sh calls it with its new tree)
# Downloads are data: unpacked with bsdtar, no script of theirs is run, nothing is installed.
set -euo pipefail
HERE=$(cd "$(dirname "$0")/.." && pwd)
ROOT=$(cd "$HERE/../../.." && pwd)
LOCK=$HERE/parts.lock
LAUNCHER=$HERE/bitsos/wine
PARTS=${WINE_PARTS:-/var/tmp/claude-v2/wine-parts}
# check() reads a fetch's own folder from IN; one left in the caller's environment must not stand in for $PARTS.
unset IN
KEYRING=${WINE_KEYRING:-/usr/share/pacman/keyrings}
MONO_LEFT_OUT="Windows Universal 10.0.xml|ASP.NET Core 1.0.xml|.NET Framework 4.6.xml"
MONO_LEFT_DIR=lib/mono/xbuild-frameworks/.NETPortable/v5.0/SupportedFrameworks
die() { echo "stage-parts: $*" >&2; exit 1; }
for t in bsdtar sha256sum curl strings pacman-conf cargo; do command -v $t >/dev/null || die "no $t on this host"; done
[ -r "$LOCK" ] || die "no $LOCK"
rows() { grep -v '^#' "$LOCK" | grep .; }
# The launcher's DLL lists (one place: what it copies and overrides is what the stage must bring).
dlls() { sed -n "s/^$1=\"\(.*\)\"$/\1/p" "$LAUNCHER"; }

BITSPKG=
# bitspkg built for this host, as host/tests/wn builds laufwerke: its `pgp verify` is the check bitspkg makes of
# every package it installs.
bitspkg() {
  [ -z "$BITSPKG" ] || return 0
  local t=$ROOT/target/user-host log=$ROOT/target/user-host-bitspkg.log
  mkdir -p "$ROOT/target"
  (cd "$ROOT/user" && env -u CARGO_TARGET_DIR -u RUSTUP_TOOLCHAIN cargo build -q --offline --release -p bitspkg --target-dir "$t") \
    >"$log" 2>&1 || die "bitspkg does not build for this host ($log)"
  BITSPKG=$t/release/bitspkg
}

# check NAME VERSION CHECK SHA256 SIZE LICENCE SOURCE (a row of parts.lock): the part's file in $PARTS (or in $IN,
# a fetch's folder) is the one the row names; prints its path.
check() {
  local f=${IN:-$PARTS/$1-$2}/${7##*/} said
  [ -f "$f" ] || die "$f is missing (stage-parts.sh --fetch)"
  [ "$(stat -c %s "$f")" = "$5" ] || die "$f: size $(stat -c %s "$f"), parts.lock says $5"
  [ "$(sha256sum "$f" | cut -d' ' -f1)" = "$4" ] || die "$f: SHA-256 differs from parts.lock"
  if [ "$3" = arch ]; then
    [ -f "$f.sig" ] || die "$f.sig is missing"
    said=$("$BITSPKG" pgp verify "$f" "$f.sig" --keyring "$KEYRING" 2>/dev/null) || true
    case $said in gut\ *) ;; *) die "$f: bitspkg pgp verify against $KEYRING: ${said:-no answer}" ;; esac
  fi
  echo "$f"
}

# The download goes into a new folder of its own beside the part's and takes the part's name only once checked: a
# failed, cut or wrong download leaves no folder a later --fetch would stop at (the loop runs in this shell, so the
# trap sees FETCH).
FETCH=
trap '[ -z "$FETCH" ] || rm -rf "$FETCH"' EXIT
fetch_one() {
  local name=$1 ver=$2 chk=$3 src=$7 d=$PARTS/$1-$2 url s
  if [ -f "$d/${src##*/}" ] && (check "$@") >/dev/null 2>&1; then echo "stage-parts: $name $ver: already there"; return; fi
  [ ! -e "$d" ] || die "$d exists but does not hold the file parts.lock names: look at it and move it away"
  mkdir -p "$PARTS"
  FETCH=$(mktemp -d "$PARTS/.fetch-$name-XXXXXX")
  if [ "$chk" = arch ]; then
    # The mirrors are this host's pacman's (some speak http); the signature check below is what makes them safe.
    url=
    for s in $(pacman-conf --repo extra Server 2>/dev/null); do
      if curl -fsSL -m 1800 -o "$FETCH/$src" "$s/$src" && curl -fsSL -m 120 -o "$FETCH/$src.sig" "$s/$src.sig"; then url=$s/$src; break; fi
      rm -f "$FETCH/$src" "$FETCH/$src.sig"
    done
    [ -n "$url" ] || die "no Arch mirror of this host has $src"
  else
    url=$src
    curl -fsSL --proto '=https' --proto-redir '=https' -m 1800 -o "$FETCH/${src##*/}" "$src" || die "cannot download $src"
  fi
  IN=$FETCH check "$@" >/dev/null
  chmod 755 "$FETCH" && mv -T "$FETCH" "$d"
  FETCH=
  echo "stage-parts: $name $ver: $url ($5 bytes, SHA-256 as parts.lock says)"
}

case "${1:-}" in
  --fetch|--verify) ;;
  ''|-*) die "usage: stage-parts.sh --fetch | --verify | TREE" ;;
esac
bitspkg
case $1 in
  --fetch) while read -r -u 3 n v c s z l src; do fetch_one "$n" "$v" "$c" "$s" "$z" "$l" "$src"; done 3< <(rows); exit 0 ;;
  --verify) rows | while read -r n v c s z l src; do f=$(check "$n" "$v" "$c" "$s" "$z" "$l" "$src") || exit 1; echo "$n $f"; done; exit 0 ;;
esac

T=$1
[ -f "$T/lib/wine/x86_64-windows/mscoree.dll" ] || die "$T is not a Wine tree"
for d in share/wine/mono share/wine/gecko dxvk vkd3d-proton; do [ ! -e "$T/$d" ] || die "$T/$d is there already"; done
X=$T.parts
rm -rf "$X"; mkdir "$X"
trap 'rm -rf "$X"' EXIT
declare -A FILE VER
while read -r n v c s z l src; do FILE[$n]=$(check "$n" "$v" "$c" "$s" "$z" "$l" "$src"); VER[$n]=$v; done < <(rows)
for n in wine-mono wine-gecko ttf-carlito ttf-caladea dxvk dxvk-license vkd3d-proton vkd3d-proton-license vkd3d-proton-copying; do
  [ -n "${FILE[$n]:-}" ] || die "parts.lock names no $n"
done
mono=${VER[wine-mono]%-*} gecko=${VER[wine-gecko]%-*}
# Wine looks for exactly the versions it was built for (else it offers a download): its mscoree.dll and appwiz.cpl
# name them.
strings -el "$T/lib/wine/x86_64-windows/mscoree.dll" | grep -xF "\\wine-mono-$mono" >/dev/null || die "Wine's mscoree.dll does not ask for wine-mono $mono"
strings -el "$T/lib/wine/x86_64-windows/appwiz.cpl" | grep -xF "wine-gecko-$gecko-x86_64.msi" >/dev/null || die "Wine's appwiz.cpl does not ask for wine-gecko $gecko"

# wine-mono and wine-gecko: their share/wine folders.
mkdir -p "$X/mono" "$X/gecko"
bsdtar -xf "${FILE[wine-mono]}" -C "$X/mono" usr/share/wine/mono
bsdtar -xf "${FILE[wine-gecko]}" -C "$X/gecko" usr/share/wine/gecko
M=$X/mono/usr/share/wine/mono/wine-mono-$mono
[ -f "$M/support/winemono-support.msi" ] || die "wine-mono has no wine-mono-$mono/support/winemono-support.msi"
for g in x86 x86_64; do [ -d "$X/gecko/usr/share/wine/gecko/wine-gecko-$gecko-$g" ] || die "wine-gecko has no wine-gecko-$gecko-$g"; done
IFS='|' read -ra left <<<"$MONO_LEFT_OUT"
for f in "${left[@]}"; do [ -f "$M/$MONO_LEFT_DIR/$f" ] || die "wine-mono has no $MONO_LEFT_DIR/$f (MONO_LEFT_OUT is out of date)"; rm "$M/$MONO_LEFT_DIR/$f"; done
[ -z "$(find "$X/mono" -name '*[[:space:]]*' -print -quit)" ] || die "wine-mono has more names with spaces: $(find "$X/mono" -name '*[[:space:]]*' | head -3)"
[ -z "$(find "$X/mono" -type l -lname '/*' -print -quit)" ] || die "wine-mono has a link to an absolute path"
cp -rL "$X/mono/usr/share/wine/mono" "$X/gecko/usr/share/wine/gecko" "$T/share/wine/"

# The fonts.
mkdir -p "$X/fonts"
bsdtar -xf "${FILE[ttf-carlito]}" -C "$X/fonts" usr/share/fonts/carlito usr/share/licenses/ttf-carlito
bsdtar -xf "${FILE[ttf-caladea]}" -C "$X/fonts" usr/share/fonts/caladea usr/share/licenses/ttf-caladea
for f in Carlito Caladea; do for s in Regular Bold Italic BoldItalic; do
  p=$X/fonts/usr/share/fonts/${f,,}/$f-$s.ttf
  [ -f "$p" ] || die "${f,,} has no $f-$s.ttf"
  cp "$p" "$T/fonts/"
done; done

# DXVK and vkd3d-proton: exactly the DLLs the launcher copies and overrides, from the folders their instructions
# name (DXVK's README: x64, x32; vkd3d-proton's setup_vkd3d_proton.sh, read, never run: x64, x86).
dll_dir() { # ARCHIVE TOP DIR LIST DEST
  local got want
  mkdir -p "$X/$2" "$T/$5"
  bsdtar -xf "$1" -C "$X/$2"
  got=$(cd "$X/$2/$2/$3" 2>/dev/null && ls) || die "${1##*/} has no $2/$3"
  want=$(for d in $4; do echo "$d.dll"; done | sort)
  [ "$(echo "$got" | sort)" = "$want" ] || die "${1##*/} $3 holds $(echo $got), the launcher names $(echo $want)"
  cp "$X/$2/$2/$3"/*.dll "$T/$5/"
}
DX=$(dlls DXVK_DLLS) VK=$(dlls VKD3D_DLLS)
[ -n "$DX" ] && [ -n "$VK" ] || die "no DXVK_DLLS or VKD3D_DLLS in $LAUNCHER"
dll_dir "${FILE[dxvk]}" "dxvk-${VER[dxvk]}" x64 "$DX" dxvk/x64
dll_dir "${FILE[dxvk]}" "dxvk-${VER[dxvk]}" x32 "$DX" dxvk/x32
dll_dir "${FILE[vkd3d-proton]}" "vkd3d-proton-${VER[vkd3d-proton]}" x64 "$VK" vkd3d-proton/x64
dll_dir "${FILE[vkd3d-proton]}" "vkd3d-proton-${VER[vkd3d-proton]}" x86 "$VK" vkd3d-proton/x86

# Licences: a package's own texts and the SPDX texts its .PKGINFO names (as stage-v2.sh does for Wine); DXVK's and
# vkd3d-proton's from their repositories (parts.lock).
for p in wine-mono wine-gecko ttf-carlito ttf-caladea; do
  mkdir "$T/LICENSES/$p"
  [ ! -d "$X/fonts/usr/share/licenses/$p" ] || cp "$X/fonts/usr/share/licenses/$p"/* "$T/LICENSES/$p/"
  for id in $(bsdtar -xOf "${FILE[$p]}" .PKGINFO | sed -n 's/^license = //p'); do
    [ ! -f "/usr/share/licenses/spdx/$id.txt" ] || cp "/usr/share/licenses/spdx/$id.txt" "$T/LICENSES/$p/"
  done
  [ -n "$(ls "$T/LICENSES/$p")" ] || die "no licence text for $p"
done
mkdir "$T/LICENSES/dxvk" "$T/LICENSES/vkd3d-proton"
cp "${FILE[dxvk-license]}" "$T/LICENSES/dxvk/LICENSE"
cp "${FILE[vkd3d-proton-license]}" "$T/LICENSES/vkd3d-proton/LICENSE"
cp "${FILE[vkd3d-proton-copying]}" "$T/LICENSES/vkd3d-proton/COPYING"

# FAT: no link, no two names one folder holds as one, no name FAT or the package list refuses.
[ -z "$(find "$T" -type l -print -quit)" ] || die "links in the tree: $(find "$T" -type l | head -3)"
dup=$(find "$T" | tr '[:upper:]' '[:lower:]' | sort | uniq -d | head -3)
[ -z "$dup" ] || die "names FAT takes as one: $dup"
[ -z "$(find "$T" -name '*[":*?<>|\\[:space:]]*' -print -quit)" ] || die "a name FAT or the package list refuses: $(find "$T" -name '*[":*?<>|\\[:space:]]*' | head -3)"
for n in wine-mono wine-gecko ttf-carlito ttf-caladea dxvk vkd3d-proton; do echo "$n ${VER[$n]} ${FILE[$n]##*/}" >>"$T/VERSION.txt"; done
cat >>"$T/LICENSES/README.txt" <<TXT
  wine-mono/, wine-gecko/, ttf-carlito/, ttf-caladea/   Arch Linux's packages (extra), signature checked; their
              files in share/wine/mono, share/wine/gecko and fonts/ are the packages' (wine-mono's links as copies)
  dxvk/       DXVK ${VER[dxvk]} (zlib licence), dxvk/x64 and dxvk/x32 as released on github.com/doitsujin/dxvk
  vkd3d-proton/  vkd3d-proton ${VER[vkd3d-proton]} (LGPL-2.1-or-later), vkd3d-proton/x64 and x86 as released on
              github.com/HansKristian-Work/vkd3d-proton; its source is the release's tag there
TXT
echo "stage-parts: wine-mono $mono, wine-gecko $gecko, Carlito, Caladea, DXVK ${VER[dxvk]}, vkd3d-proton ${VER[vkd3d-proton]}"
