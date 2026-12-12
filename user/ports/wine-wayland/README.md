# user/ports/wine-wayland: Wine's Wayland driver with server-side decorations (wave 63, WF)

Georg chose on 28.11.2026 ("Wine-Leiste weg", plan/DECISIONS.md): a Windows program shows BitsOS's header only,
not a second, blue Windows caption under it. Wine's Wayland driver always painted the Windows non-client area
(caption and frame) into its surface. `0001-winewayland-Use-server-side-decorations-when-the-com.patch` changes
that the way Wine's X11 driver behaves under a window manager's frame; `0002-winewayland-Apply-the-size-of-an-initial-
configure-a.patch` makes a window take the size of its first configure (a tile's). Both are `git format-patch`
files written for upstream (Wine's style, no BitsOS names), applied in order.

`build.sh` builds the three files of the driver from Wine's source of exactly the version the stage carries;
`user/ports/wine-launcher/scripts/stage-v2.sh` puts them over the package's (it refuses without them, or when they
are for another version). Everything else of the staged Wine stays the signed package's, byte for byte.

## What 0001 changes (dlls/winewayland.drv)

- `xdg-decoration-unstable-v1.xml` (wayland-protocols, MIT, Copyright 2018 Simon Ser) joins the driver's protocol
  files; `wayland.c` binds `zxdg_decoration_manager_v1` (version 1) when the compositor offers it.
- Every xdg_toplevel gets a `zxdg_toplevel_decoration_v1` before its first commit and asks for `server_side` when
  its window style has a caption (`WS_CAPTION`, not `WS_EX_TOOLWINDOW`, not `WS_EX_LAYERED`: the rule of winex11's
  `get_mwm_decorations_for_style`, by which it asks a window manager for a frame), `client_side` otherwise. The request follows style changes at the next
  `WindowPosChanged`.
- `WAYLAND_GetWindowStyleMasks` (the win32u driver hook winex11 and winemac use for the same purpose) reports the
  caption and frame styles for such a window, so win32u's visible rect excludes the non-client area: the surface
  shows the client area with the menu bar (Datei, Bearbeiten, ...), and the window rect Windows programs see still
  includes the caption, as on X11. Until the compositor answers, the window is assumed decorated as asked.
- Configured sizes are sizes of the visible rect: `wayland_configure_window` turns them into the window rect with
  `window_rect_from_visible`, as winemac does.
- When the compositor answers `client_side` (or changes its answer), the window's frame is recomputed
  (`SWP_FRAMECHANGED`) and Wine draws its own caption again, as before the patch.
- Unchanged: windows without a caption (popups, menus, tooltips, borderless and fullscreen games), the title
  (`xdg_toplevel.set_title`), the compositor's close button (`xdg_toplevel.close` -> `SC_CLOSE` -> `WM_CLOSE`, so
  Notepad still asks "Speichern?"), maximise and fullscreen through the xdg states.
- Known difference from winex11: the X11 driver asks for no frame when the user turned decorations off in the
  registry (`Decorated=N`); win32u keeps that setting to itself, so the patch asks for a frame by style alone.

## What 0002 changes (dlls/winewayland.drv)

The driver acknowledges the first configure as soon as the window surface is flushed (for splash screens that
never run the message loop), but dropped that config: its size was never applied. bitscomp's first configure of a
new window is its tile (`tiled` states, which Wine otherwise follows), so Notepad kept its own Windows size
(1088x794 against a 1397x677 tile in wn/50-window) until the next layout change. The config now stays requested
and `wayland_configure_window` applies its size; its serial is not acknowledged a second time.

## The source (download cache `$V2_DOWNLOADS`, SHA256 checked on every build)

| File | Source | SHA256 | Licence |
|---|---|---|---|
| `wine-11.23.tar.xz` (47026792 bytes) | https://dl.winehq.org/wine/source/11.x/wine-11.23.tar.xz | `b3eeee8837383b3eefb65e5b95851a2568d1dc54702cb100207dd0082b1a227f` | LGPL-2.1-or-later |

WineHQ publishes no digest for its tarballs, only a signature (`wine-11.23.tar.xz.sign` beside it). The signature
was checked on 09.12.2026 with Alexandre Julliard's key `DA23579A74D4AD9AF9D3F945CEFAC8EAAF17519D`, taken from
WineHQ's own GitLab (https://gitlab.winehq.org/julliard.gpg) and named valid by Arch's wine PKGBUILD
(`validpgpkeys`); the SHA-256 above is the one of that checked file. The version is pacman's `wine 11.23-1.1`
(CachyOS's x86-64-v3 rebuild of Arch's `wine 11.23-1`, whose PKGBUILD builds upstream's tag `wine-11.23` without
patches), so the tarball is the package's source. The flags are the PKGBUILD's (`--disable-tests
--enable-archs=x86_64,i386 --enable-build-id`, cross `-O2 -pipe`), with `-march=x86-64-v3` for the Unix side as
CachyOS builds it; the files are stripped as the package's.

## Build

`sh user/ports/wine-wayland/build.sh` (about five minutes the first time): refuses unless pacman's `wine` is the
version above, unpacks a fresh tree into `build/`, applies the patches, configures as the package, and makes only
`dlls/winewayland.drv/all` (make builds the tools, import libraries, `ntdll.so` and `win32u.so` the driver links
against). Results in `out/`: `x86_64-unix/winewayland.so`, `x86_64-windows/winewayland.drv`,
`i386-windows/winewayland.drv`, `VERSION`. The compiler's warnings stay in `build/make.log`; the script prints how
many concern the driver's own files (none on 09.12.2026, Wine 11.23).

After a Wine update (pacman -Syu) the build refuses: raise `WINE_VER` and `WINE_SHA` in `build.sh` (the new
tarball's signature checked as above), check the patches still apply, build, then stage.

## Tests

- `host/tests/wn/05-stage.sh`: every staged Wine file but these three is the package's; these three are `out/`'s.
- `host/tests/wn/50-window.sh`: the real staged Wine's Notepad against bitscomp's compositor in-process (no GPU
  needed): the driver asks for server-side decoration and is granted it, its window geometry is the visible rect
  (window rect minus caption and frame, in Wine's own log), the floating frame takes that size, the keyboard is
  bound, xkbregistry read the layouts (`rules/evdev.xml` in the manifest).
- Typing in Notepad and the window's look: Georg on the Mini-PC (plan/guides/wine.md).
