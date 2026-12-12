#!/bin/sh
# WF (wave 63): Wine's Wayland driver with server-side decorations (README.md) for the staged Wine tree. The Wine
# source of exactly the staged version (pacman's wine: CachyOS's rebuild of Arch's wine, upstream's tag without
# patches), this folder's patches in order, configured with the package's flags (Arch's PKGBUILD), and only winewayland.drv
# built: out/x86_64-unix/winewayland.so, out/x86_64-windows/winewayland.drv, out/i386-windows/winewayland.drv,
# stripped as the package's, and out/VERSION (the Wine version they belong to). stage-v2.sh of wine-launcher puts
# them over the package's three files. The compiler's warnings stay in build/make.log (the count is printed).
# Idempotent: rebuilds only when out/ is older than this script or a patch. V2_DOWNLOADS overrides the download
# cache, V2_OFFLINE=1 refuses to download, V2_JOBS caps the jobs.
set -eu
WINE_VER=11.23
# WineHQ publishes no digest, only a signature (wine-11.23.tar.xz.sign): checked once with Alexandre Julliard's key
# DA23579A74D4AD9AF9D3F945CEFAC8EAAF17519D (Arch's PKGBUILD names it valid; gitlab.winehq.org/julliard.gpg), then
# this digest pinned (README.md).
WINE_SHA=b3eeee8837383b3eefb65e5b95851a2568d1dc54702cb100207dd0082b1a227f
WINE_URL=https://dl.winehq.org/wine/source/11.x/wine-$WINE_VER.tar.xz

here=$(cd "$(dirname "$0")" && pwd)
cache=${V2_DOWNLOADS:-$HOME/.cache/bitsos-v2/downloads}
out=$here/out
work=$here/build
jobs=${V2_JOBS:-8}
die() { echo "wine-wayland: $*" >&2; exit 1; }

# The driver talks to the staged win32u.so and ntdll.so through their internal tables: only the same version fits.
staged=$(LC_ALL=C pacman -Q wine 2>/dev/null | cut -d' ' -f2) || die "pacman's wine is not installed here (the stage is made from it)"
[ "${staged%-*}" = "$WINE_VER" ] || die "pacman's wine is $staged, this driver is for $WINE_VER: set WINE_VER and WINE_SHA to that version's source and check the patch applies"
for t in curl sha256sum tar patch make gcc x86_64-w64-mingw32-gcc i686-w64-mingw32-gcc x86_64-w64-mingw32-strip \
    i686-w64-mingw32-strip strip wayland-scanner pkg-config; do
  command -v $t >/dev/null || die "no $t on this host"
done

newest=$(ls -t "$0" "$here"/0*.patch | head -1)
if [ -f "$out/VERSION" ] && [ "$(cat "$out/VERSION")" = "$WINE_VER" ] && [ "$out/VERSION" -nt "$newest" ]; then
  echo "wine-wayland: up to date ($out)"
  exit 0
fi

mkdir -p "$cache"
f=$cache/wine-$WINE_VER.tar.xz
if [ ! -f "$f" ]; then
  [ "${V2_OFFLINE:-0}" = 1 ] && die "$f missing and V2_OFFLINE=1"
  echo "wine-wayland: downloading $WINE_URL"
  curl -fsSL --max-time 600 -o "$f.part" "$WINE_URL"
  mv "$f.part" "$f"
fi
echo "$WINE_SHA  $f" | sha256sum -c --quiet - || die "SHA256 mismatch for $f (expected $WINE_SHA)"

# A fresh tree every time: the tarball's contents only ever run through configure and make.
rm -rf "$work" "$out"
mkdir -p "$work/b" "$out/x86_64-unix" "$out/x86_64-windows" "$out/i386-windows"
tar -xf "$f" -C "$work" --no-same-owner --no-same-permissions
src=$work/wine-$WINE_VER
for p in "$here"/0*.patch; do
  patch -d "$src" -p1 --quiet <"$p" || die "$p does not apply to wine-$WINE_VER"
done
# Arch's PKGBUILD flags (CachyOS adds x86-64-v3, as V2 runs it); the PE side as the package's (-O2, stripped).
(cd "$work/b" && "$src/configure" --prefix=/usr --libdir=/usr/lib --disable-tests --enable-archs=x86_64,i386 \
  --enable-build-id CFLAGS="-O2 -pipe -march=x86-64-v3" CROSSCFLAGS="-O2 -pipe" CROSSLDFLAGS="-Wl,-O1" \
  >"$work/configure.log" 2>&1) || die "configure failed ($work/configure.log)"
# The driver's targets only; make builds the tools, import libraries, ntdll.so and win32u.so it links against.
nice -n 19 make -C "$work/b" -j"$jobs" dlls/winewayland.drv/all >"$work/make.log" 2>&1 || die "make failed ($work/make.log)"
d=$work/b/dlls/winewayland.drv
install -m755 "$d/winewayland.so" "$out/x86_64-unix/"
install -m644 "$d/x86_64-windows/winewayland.drv" "$out/x86_64-windows/"
install -m644 "$d/i386-windows/winewayland.drv" "$out/i386-windows/"
strip --strip-unneeded "$out/x86_64-unix/winewayland.so"
x86_64-w64-mingw32-strip --strip-unneeded "$out/x86_64-windows/winewayland.drv"
i686-w64-mingw32-strip --strip-unneeded "$out/i386-windows/winewayland.drv"
echo "$WINE_VER" >"$out/VERSION"
echo "wine-wayland: $out for Wine $WINE_VER; compiler warnings in the driver's files: $(grep -c 'winewayland.drv/.*warning:' "$work/make.log" || true) (make.log)"
