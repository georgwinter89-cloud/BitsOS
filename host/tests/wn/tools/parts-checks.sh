# W63 WB: the parts of Wine's tree in the Windows folder the launcher prepared, with the real Wine. Sourced by
# host/tests/wn/05-stage.sh after its first console starts (its check, run, BOX, L, S, F, RUN_DIR); Wine runs without
# a network here. Gecko draws only into a window, which needs a desktop: that look is the Mini-PC's
# (host/tests/minipc/wine-parts.sh); here Gecko is found, its version read and xul.dll loaded.
# A gap, named: no C# compiler is on the build host (no mono, mcs, csc or dotnet), so no .NET program is built from
# source; the .NET check runs monop.exe, a .NET console program wine-mono itself carries.
PFXW=$F/data/windows
WIN=$PFXW/drive_c/windows
# A part's version without the package's release, read as the launcher's pv() reads it (the launcher runs when
# sourced, so it is not sourced here).
pv() { local v; v=$(sed -n "s/^$1 \([^ ]*\) .*/\1/p" "$S/VERSION.txt"); echo "${v%-*}"; }
MV=$(pv wine-mono) GV=$(pv wine-gecko)
# The DLL lists are the launcher's (stage-parts.sh reads them the same way); its literal WINEDLLOVERRIDES is pinned
# in host/tests/wn/10-launcher.sh.
DXVK=$(sed -n 's/^DXVK_DLLS="\(.*\)"$/\1/p' "$L") VKD3D=$(sed -n 's/^VKD3D_DLLS="\(.*\)"$/\1/p' "$L")
[ -n "$DXVK" ] && [ -n "$VKD3D" ] || { echo "RED: no DXVK_DLLS or VKD3D_DLLS in $L"; exit 1; }
P64=$PFXW/drive_c/probe64.exe P32=$PFXW/drive_c/probe32.exe
x86_64-w64-mingw32-gcc -O2 -Wall -Wextra -Werror -o "$P64" host/tests/wn/tools/parts-probe.c -lole32 -loleaut32 -luuid \
  >"$RUN_DIR/probe-build.log" 2>&1 && i686-w64-mingw32-gcc -O2 -Wall -Wextra -Werror -o "$P32" host/tests/wn/tools/parts-probe.c \
  -lole32 -loleaut32 -luuid >>"$RUN_DIR/probe-build.log" 2>&1 || { echo "RED: the probe programs do not build ($RUN_DIR/probe-build.log)"; exit 1; }

ENV=$(run --env 2>&1)
check "--env: DXVK's and vkd3d-proton's DLLs instead of Wine's own (native only), nothing switched off for Mono or Gecko" \
  '[ "$(grep "^WINEDLLOVERRIDES=" <<<"$ENV")" = "WINEDLLOVERRIDES=$(echo $DXVK $VKD3D | tr " " ,)=n" ]'
mapfile -t WENV <<<"$ENV"
# Wine as the launcher runs it (its --env), with Wine's own trace channels, without a network.
traced() { local ch=$1; shift; "${BOX[@]}" --unshare-net env -i "${WENV[@]}" WINEDEBUG="$ch" "$S/bin/wine" "$@" 2>&1; }
same_dlls() {
  for d in $DXVK; do cmp -s "$S/dxvk/x64/$d.dll" "$WIN/system32/$d.dll" && cmp -s "$S/dxvk/x32/$d.dll" "$WIN/syswow64/$d.dll" || return 1; done
  for d in $VKD3D; do cmp -s "$S/vkd3d-proton/x64/$d.dll" "$WIN/system32/$d.dll" && cmp -s "$S/vkd3d-proton/x86/$d.dll" "$WIN/syswow64/$d.dll" || return 1; done
}
check "C: holds DXVK's and vkd3d-proton's 64-bit DLLs in system32 and their 32-bit ones in syswow64" 'same_dlls'
out=$(traced +loaddll "C:\\probe64.exe" dll $DXVK $VKD3D); echo "$out" >"$RUN_DIR/loaddll64.txt"
out32=$(traced +loaddll "C:\\windows\\syswow64\\cmd.exe" /c "C:\\probe32.exe" dll $DXVK $VKD3D); echo "$out32" >"$RUN_DIR/loaddll32.txt"
# Wine's loaddll line: Loaded L"C:\\windows\\system32\\d3d11.dll" at ...: native
native() { # OUTPUT FOLDER
  for d in $DXVK $VKD3D; do grep -q "Loaded L\"C:\\\\\\\\windows\\\\\\\\$2\\\\\\\\$d.dll\" at [0-9A-Fa-f]*: native" <<<"$1" || return 1; done
}
check "a 64-bit program loads DXVK's and vkd3d-proton's DLLs from system32 as native (Wine's own not)" 'native "$out" system32'
# A 32-bit program sees syswow64 under the name system32 (Windows' file system redirection); a 64-bit DLL could not
# load into it, so "native" there is the 32-bit copy.
check "a 32-bit program loads them as native (syswow64, which it sees as system32)" 'native "$out32" system32'

q=$(run --console reg query 'HKCU\Software\Wine\Mono' 2>&1)
check "Mono: RuntimePath names the tree's wine-mono $MV" 'grep -q "RuntimePath *REG_SZ *\\\\\\\\?\\\\unix$S/share/wine/mono/wine-mono-$MV" <<<"$q"'
check "Mono: Wine's support package of wine-mono $MV is installed (system.reg)" \
  'grep -A1 "^\"DisplayName\"=\"Wine Mono Windows Support\"" "$PFXW/system.reg" | grep -qx "\"DisplayVersion\"=\"$MV\""'
cp "$S/share/wine/mono/wine-mono-$MV/lib/mono/4.5/monop.exe" "$PFXW/drive_c/monop.exe"
out=$(run --console 'C:\monop.exe' System.Version 2>&1); rc=$?
echo "$out" >"$RUN_DIR/dotnet.txt"
check "a .NET program runs on wine-mono (monop.exe System.Version prints the class)" '[ $rc = 0 ] && grep -q "public sealed class Version" <<<"$out"'
out=$(traced +mscoree "C:\\monop.exe" System.Guid); echo "$out" >"$RUN_DIR/dotnet-trace.txt"
check "Mono: Wine finds the runtime, no download offer (no appwiz install_mono)" \
  'grep -q "public struct Guid" <<<"$out" && ! grep -q "invoke_appwiz\|mono runtime not found" <<<"$out"'

for a in "system32 64 x86_64 C:\\probe64.exe" "syswow64 32 x86 C:\\probe32.exe"; do
  read -r dir bits arch prog <<<"$a"
  q=$(run --console reg query "HKLM\\Software\\Wine\\MSHTML\\$GV" /reg:$bits 2>&1)
  check "Gecko $bits-bit: GeckoPath names C:\\windows\\$dir\\gecko\\$GV\\wine_gecko" \
    'grep -q "GeckoPath *REG_SZ *C:\\\\windows\\\\$dir\\\\gecko\\\\$GV\\\\wine_gecko$" <<<"$(tr -d "\r" <<<"$q")"'
  if [ "$bits" = 32 ]; then out=$(traced +mshtml "C:\\windows\\syswow64\\cmd.exe" /c "$prog" html); else out=$(traced +mshtml "$prog" html); fi
  echo "$out" >"$RUN_DIR/gecko$bits.txt"
  check "Gecko $bits-bit: Wine finds wine-gecko $GV through C: and loads its xul.dll, no download offer" \
    'grep -q "check_version L\"C:\\\\\\\\windows\\\\\\\\$dir\\\\\\\\gecko\\\\\\\\$GV\\\\\\\\wine_gecko\": \"Wine Gecko $GV\"" <<<"$out" && grep -q "load_xul" <<<"$out" && ! grep -q "install_wine_gecko\|Could not find Wine Gecko" <<<"$out"'
done

# A folder prepared with a tree before W63 (its ready mark names Wine only): set up again, the parts come in.
# Its d3d11.dll and dxgi.dll are Wine's own (as such a folder has them): the launcher tells them by Wine's mark and
# keeps no copy of them.
echo "$(head -n 1 "$S/VERSION.txt")" >"$PFXW/.bitsos-ready"
rm -f "$WIN/syswow64/gecko/$GV/wine_gecko"
cp "$S/lib/wine/x86_64-windows/d3d11.dll" "$WIN/system32/d3d11.dll"; cp "$S/lib/wine/i386-windows/dxgi.dll" "$WIN/syswow64/dxgi.dll"
out=$(run --console cmd /c ver 2>&1); rc=$?
echo "$out" >"$RUN_DIR/parts-again.txt"
check "a folder of a tree without the parts: set up again without a window, the DLLs and Gecko's link back, marked with the tree's parts" \
  '[ $rc = 0 ] && grep -q "tree changed: wineboot --init again (without a window)" <<<"$out" && same_dlls && [ -L "$WIN/syswow64/gecko/$GV/wine_gecko" ] && cmp -s "$S/VERSION.txt" "$PFXW/.bitsos-ready"'
check "Wine's own d3d11.dll and dxgi.dll are known by Wine's mark: replaced, no copy kept" \
  '! grep -q "not Wine.s own" <<<"$out" && [ -z "$(find "$WIN/system32" "$WIN/syswow64" -maxdepth 1 -name "*.bitsos-old" -print -quit)" ]'
