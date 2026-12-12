#!/usr/bin/env bash
# WN-1: builds the tree that `cargo xtask image` puts into \BITSOS2\wine\ on the stick (manifest line
# `tree wine host:/var/tmp/claude-v2/stage/wine`), from CachyOS's wine package (pure WoW64 build: 32-bit Windows
# programs run through wow64 without 32-bit Linux libraries): the package file of the installed version in pacman's
# cache, taken as pacman takes it (`pkg_file`: signed by a key pacman's keyring holds valid, its SHA-256 the one the
# repository's sync database names); nothing is downloaded, nothing installed, no root, the package's .INSTALL
# never runs, and every staged Wine file is the signed package's byte for byte but the Wayland driver's three, which
# user/ports/wine-wayland rebuilds from Wine's source of the same version with server-side decorations (wave 63; its
# build.sh runs first). Run it again after an update (pacman -Syu; then wine-wayland's build.sh refuses until its
# version is raised). `stage-v2.sh --verify` only checks the package file and prints its path (host/tests/wn/05-stage.sh).
#   bin/wine, bin/wineserver   the loader and the server (Wine finds lib/wine and share/wine relative to them)
#   lib/wine/x86_64-unix/      the Unix side: ntdll.so, win32u.so, winewayland.so, winealsa.so, ... and wine-preloader
#   lib/wine/x86_64-windows/, lib/wine/i386-windows/   the Windows DLLs and programs (PE files)
#   share/wine/                wine.inf, nls/, fonts/ (Tahoma, Marlett, the bitmap fonts), winmd/
#     left out: the development tools (include/, widl, winebuild, winecpp, winedump, winegcc, wineg++, winemaker, wmc,
#     wrc, function_grep.pl) and every *.a import library (99 MB in the PE folders); man pages, wine.desktop, the
#     icon, binfmt.d; the links of bin/ (notepad, winecfg, ... -> wine: FAT has none; `wine notepad` needs no link);
#     the X11 driver (winex11.so and winex11.drv: Windows programs draw on bitscomp's Wayland through winewayland only,
#     and winex11.so would bring libX11 and libxcb); the Unix parts whose libraries V2 does not carry and that a
#     plain Windows program does not need: winepulse.so (PulseAudio: sound goes through ALSA, winealsa.so),
#     winegstreamer.so (GStreamer) and winedmo.so (FFmpeg, ~100 libraries: Windows media playback), kerberos.so
#     (krb5), gphoto2.so, sane.so (scanners), wineusb.so (libusb), winscard.so (pcsclite), wpcap.so (libpcap),
#     opencl.so (OpenCL). Each one's Windows side stays: Wine says in its log that the Unix side is missing.
#   lib/                       xtask adds every library bin/ and lib/wine/x86_64-unix/*.so link (ldd) beyond the
#                              initramfs set (libwayland-egl, libxkbregistry with libxml2 and ICU, ...)
#   fonts/                     Liberation (metric twins of Arial, Times New Roman, Courier New), DejaVu, Noto Sans
#   etc/fonts/                 fonts.conf (files/fonts.conf: V2 paths) and the conf.d rules, Wine's own
#                              30-win32-aliases among them (MS Sans Serif, Tahoma, ... to the tree's fonts)
#   LICENSES/                  Wine's licence (LGPL-2.1-or-later), the patches and build of the rebuilt driver
#                              (wine/winewayland/), and the texts of every other copied package
#   VERSION.txt                the package versions this tree was made from
#   W63: share/wine/mono, share/wine/gecko, more fonts, dxvk/, vkd3d-proton/: the parts of parts.lock, put in by
#   scripts/stage-parts.sh from $WINE_PARTS (stage-parts.sh --fetch downloads them there first)
# The stage is replaced as a whole (new dir, rename).
set -euo pipefail
PKG=wine
DEST=${WINE_STAGE:-/var/tmp/claude-v2/stage/wine}
CACHE=${WINE_PKG_CACHE:-/var/cache/pacman/pkg}
GNUPG=${WINE_GNUPG:-/etc/pacman.d/gnupg}
SYNC=${WINE_SYNC:-/var/lib/pacman/sync}
V2=/boot/BITSOS2/wine
HERE=$(cd "$(dirname "$0")/.." && pwd)
die() { echo "stage-v2: $*" >&2; exit 1; }
for t in pacman pacman-conf bsdtar gpg gpgv sha256sum ldd; do command -v $t >/dev/null || die "no $t on this host"; done
[ -r "$GNUPG/pubring.kbx" ] && [ -r "$GNUPG/trustdb.gpg" ] || die "pacman's keyring $GNUPG cannot be read"

# pacman prints complaints about unrelated repositories on stderr; only stdout is read.
q() { LC_ALL=C pacman "$@" 2>/dev/null; }
# The keys pacman takes a signature from: those its keyring holds valid (full or ultimate: signed by the master keys
# pacman-key populated), never a key that is only in the keyring (revoked, expired, marginal, unknown). Read only.
trusted_keys() {
  local out=$1 fprs
  fprs=$(gpg --homedir "$GNUPG" --no-permission-warning --no-auto-check-trustdb --lock-never --batch --with-colons \
      --list-keys 2>/dev/null | awk -F: '$1 == "pub" { v = $2; next } $1 == "fpr" && v != "" { if (v == "f" || v == "u") print $10; v = "" }')
  [ -n "$fprs" ] || die "pacman's keyring $GNUPG holds no valid key"
  # shellcheck disable=SC2086
  gpg --homedir "$GNUPG" --no-permission-warning --lock-never --batch --export $fprs >"$out" 2>/dev/null && [ -s "$out" ] \
    || die "the valid keys of $GNUPG cannot be exported"
}
# The cached package file of the installed version of $1, as pacman takes it (never downloaded): signed by a valid
# key, and its SHA-256 the one in the sync database of the repository that names this file (that database's own
# signature checked the same way when it has one, as pacman's DatabaseOptional). Temporary files in $2.
pkg_file() {
  local ver arch f base keys repo db desc sum
  ver=$(q -Q "$1" | cut -d' ' -f2) || die "package $1 is not installed here (pacman -S $1)"
  arch=$(q -Qi "$1" | sed -n 's/^Architecture *: //p')
  f=$CACHE/$1-$ver-$arch.pkg.tar.zst base=${f##*/} keys=$2/trusted.gpg
  [ -f "$f" ] && [ -f "$f.sig" ] || die "$f or its .sig is not in pacman's cache (pacman -Sw $1)"
  trusted_keys "$keys"
  gpgv --keyring "$keys" "$f.sig" "$f" >/dev/null 2>&1 || die "$f: no valid signature by a key pacman trusts"
  sum=
  for repo in $(pacman-conf --repo-list 2>/dev/null); do
    db=$SYNC/$repo.db
    desc=$(bsdtar -xOf "$db" "$1-$ver/desc" 2>/dev/null) || continue
    [ "$(printf '%s\n' "$desc" | sed -n '/^%FILENAME%$/{n;p;q}')" = "$base" ] || continue
    [ ! -e "$db.sig" ] || gpgv --keyring "$keys" "$db.sig" "$db" >/dev/null 2>&1 || die "$db: no valid signature by a key pacman trusts"
    sum=$(printf '%s\n' "$desc" | sed -n '/^%SHA256SUM%$/{n;p;q}')
    break
  done
  [ -n "$sum" ] || die "no sync database of pacman names $base with its SHA-256 (pacman -Sy)"
  [ "$(sha256sum "$f" | cut -d' ' -f1)" = "$sum" ] || die "$f is not the file the $repo database names (SHA-256 differs)"
  echo "$f"
}
if [ "${1:-}" = --verify ]; then
  V=$(mktemp -d)
  trap 'rm -rf "$V"' EXIT
  pkg_file $PKG "$V"
  exit 0
fi

NEW=$DEST.new X=$DEST.x TMPD=$DEST.tmp
rm -rf "$NEW" "$X" "$TMPD" "$DEST.old"
mkdir -p "$NEW" "$X" "$TMPD"
trap 'rm -rf "$NEW" "$X" "$TMPD"' EXIT
F=$(pkg_file $PKG "$TMPD")
bsdtar -xf "$F" -C "$X" --include 'usr/bin/wine' --include 'usr/bin/wineserver' --include 'usr/lib/wine/*' \
  --include 'usr/share/wine/*' --include 'usr/share/fontconfig/conf.avail/30-win32-aliases.conf'
echo "$PKG $(q -Q $PKG | cut -d' ' -f2) ${F##*/}" >"$TMPD/versions"
W=$X/usr
for f in bin/wine bin/wineserver lib/wine/x86_64-unix/ntdll.so lib/wine/x86_64-unix/winewayland.so \
    lib/wine/x86_64-windows/notepad.exe lib/wine/i386-windows/ntdll.dll share/wine/wine.inf; do
  [ -f "$W/$f" ] || die "$PKG has no $f"
done
[ ! -e "$W/lib/wine/i386-unix" ] || die "$PKG has an i386-unix folder: not the pure WoW64 build this tree is made for"

# What stays out (see the head of this file); host/tests/wn/05-stage.sh and the ktest ul.pkg.wine check this list.
U=$W/lib/wine/x86_64-unix
find "$W/lib/wine" -name '*.a' -delete
LEFT_OUT="winex11.so winepulse.so winegstreamer.so winedmo.so kerberos.so gphoto2.so sane.so wineusb.so winscard.so wpcap.so
opencl.so"
for f in $LEFT_OUT; do
  [ -f "$U/$f" ] || die "$PKG has no $f (the list of what stays out is out of date)"
  rm "$U/$f"
done
rm "$W"/lib/wine/*-windows/winex11.drv
[ -z "$(find "$W" -type l)" ] || die "links left in the tree: $(find "$W" -type l | head -3)"
# Every program and Unix library left must find its libraries here (x86_64-unix on the path: they link ntdll.so,
# which Wine has loaded before them), as xtask's ldd will on the image.
miss=$(for f in "$W/bin/wine" "$W/bin/wineserver" "$U"/*.so; do
  LD_LIBRARY_PATH=$U ldd "$f" 2>&1 | sed -n "s|^\(.*\) => not found|${f#"$W"/}: \1|p"
done)
[ -z "$miss" ] || die "libraries this host lacks (leave the part out or install the library): $miss"
cp -r --reflink=auto "$W"/bin "$W"/lib "$W"/share "$NEW/"
rm -r "$NEW/share/fontconfig"
# WF (wave 63): Wine's Wayland driver with server-side decorations (user/ports/wine-wayland/README.md) over the
# package's: its build is for one Wine version, which must be the installed one (the driver uses win32u's tables).
WW=$HERE/../wine-wayland
WVER=$(q -Q $PKG | cut -d' ' -f2)
[ "$(cat "$WW/out/VERSION" 2>/dev/null)" = "${WVER%-*}" ] || die "user/ports/wine-wayland/out is not built for wine $WVER (sh user/ports/wine-wayland/build.sh)"
for f in x86_64-unix/winewayland.so x86_64-windows/winewayland.drv i386-windows/winewayland.drv; do
  [ -f "$NEW/lib/wine/$f" ] || die "$PKG has no lib/wine/$f (the driver's place changed)"
  cp "$WW/out/$f" "$NEW/lib/wine/$f"
done
echo "winewayland ${WVER%-*} rebuilt with user/ports/wine-wayland's patches: $(cd "$WW" && ls 0*.patch | tr '\n' ' ')" >>"$TMPD/versions"

PKGS=
mkdir -p "$NEW/fonts" "$NEW/etc/fonts/conf.d"
fonts="liberation/LiberationSans-Regular.ttf liberation/LiberationSans-Bold.ttf liberation/LiberationSans-Italic.ttf
liberation/LiberationSans-BoldItalic.ttf liberation/LiberationSerif-Regular.ttf liberation/LiberationSerif-Bold.ttf
liberation/LiberationSerif-Italic.ttf liberation/LiberationSerif-BoldItalic.ttf liberation/LiberationMono-Regular.ttf
liberation/LiberationMono-Bold.ttf liberation/LiberationMono-Italic.ttf liberation/LiberationMono-BoldItalic.ttf
noto/NotoSans-Regular.ttf noto/NotoSans-Bold.ttf noto/NotoSans-Italic.ttf noto/NotoSans-BoldItalic.ttf
TTF/DejaVuSans.ttf TTF/DejaVuSans-Bold.ttf TTF/DejaVuSansMono.ttf TTF/DejaVuSansMono-Bold.ttf"
for f in $fonts; do
  [ -f "/usr/share/fonts/$f" ] || die "/usr/share/fonts/$f is missing"
  cp "/usr/share/fonts/$f" "$NEW/fonts/"
  PKGS="$PKGS $(q -Qoq "/usr/share/fonts/$f")"
done
sed "s|@TREE@|$V2|g" "$HERE/files/fonts.conf" >"$NEW/etc/fonts/fonts.conf"
cp "$W/share/fontconfig/conf.avail/30-win32-aliases.conf" "$NEW/etc/fonts/conf.d/"
confs="10-hinting-slight 10-scale-bitmap-fonts 10-yes-antialias 11-lcdfilter-default 30-metric-aliases 45-generic
45-latin 49-sansserif 57-dejavu-sans 57-dejavu-sans-mono 60-generic 60-latin 66-noto-sans 90-synthetic"
for c in $confs; do
  f=/usr/share/fontconfig/conf.default/$c.conf
  [ -f "$f" ] || die "$f is missing"
  cp "$f" "$NEW/etc/fonts/conf.d/"
  PKGS="$PKGS $(q -Qoq "$f")"
done

# Licences: Wine's own (LGPL-2.1-or-later, the text pacman names), then per package its /usr/share/licenses/<pkg>/
# files and the SPDX texts pacman names.
mkdir "$NEW/LICENSES"
for p in $PKG $(echo "$PKGS" | tr ' ' '\n' | sort -u); do
  mkdir "$NEW/LICENSES/$p"
  [ ! -d "/usr/share/licenses/$p" ] || cp -L /usr/share/licenses/"$p"/* "$NEW/LICENSES/$p/"
  for id in $(q -Qi "$p" | sed -n 's/^Licenses *: //p' | tr '()' '  '); do
    case $id in AND|OR|WITH|custom|custom:*) continue ;; esac
    [ ! -f "/usr/share/licenses/spdx/$id.txt" ] || cp "/usr/share/licenses/spdx/$id.txt" "$NEW/LICENSES/$p/$id.txt"
  done
  [ -n "$(ls "$NEW/LICENSES/$p")" ] || die "no licence text for package $p"
done
# The rebuilt driver's changed source (LGPL-2.1: the patches on Wine's tarball, whose address and SHA-256 its README names).
mkdir "$NEW/LICENSES/wine/winewayland"
cp "$WW"/0*.patch "$WW/README.md" "$WW/build.sh" "$NEW/LICENSES/wine/winewayland/"
cp "$TMPD/versions" "$NEW/VERSION.txt"
cat >"$NEW/LICENSES/README.txt" <<TXT
Wine $(q -Q $PKG | cut -d' ' -f2) (pacman $PKG from CachyOS, the WoW64 build), packaged for BitsOS V2 by
user/ports/wine-launcher/scripts/stage-v2.sh of the BitsOS V2 tree; started by \\BITSOS2\\bin\\wine.
  wine/       Wine's licence (LGPL-2.1-or-later); Wine's files are the signed package's, unchanged, but
              lib/wine/x86_64-unix/winewayland.so and lib/wine/*-windows/winewayland.drv: rebuilt from Wine's
              source of the same version with the patches in wine/winewayland/ (README.md there: what they change,
              the source's address and SHA-256, build.sh: how they are built)
  <package>/  the licence texts of the CachyOS package each other file comes from (fonts, fontconfig rules). The
              libraries xtask adds to lib/ have their texts in /usr/share/licenses of V2.
TXT
bash "$HERE/scripts/stage-parts.sh" "$NEW"

if [ -e "$DEST" ]; then mv "$DEST" "$DEST.old"; fi
mv "$NEW" "$DEST"
rm -rf "$DEST.old" "$X" "$TMPD"
trap - EXIT
echo "stage-v2: $DEST: $(find "$DEST" -type f | wc -l) files, $(du -sm "$DEST" | cut -f1) MB"
