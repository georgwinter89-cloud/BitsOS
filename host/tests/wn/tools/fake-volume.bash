# Sourced by host/tests/wn/05-stage.sh and host/tests/wt/cachyos.sh: the scratch data volume the launcher runs on, on
# the host (the fake mount table says ext4 rw), BusyBox's sh and tools as on V2, the host build of laufwerke, and the
# launcher's environment for it. The two scripts differ only in the box around it (05-stage: the host writable, so the
# launcher's checks see Wine's own folders; cachyos.sh: read-only but for the run folder, a PID namespace per item).

# fake_volume F LOG: makes F's folders and tools; the laufwerke build's output goes to LOG. Expects BB (BusyBox).
fake_volume() {
  local f=$1 log=$2 lwt=$PWD/target/user-host
  mkdir -p "$f/bb" "$f/data/home/1000" "$f/run"
  chmod 700 "$f/data/home/1000"
  [ -e "$f/bb/sh" ] || "$BB" --install -s "$f/bb" 2>/dev/null || { for a in $("$BB" --list); do ln -sf "$BB" "$f/bb/$a"; done; }
  echo "/dev/x $f/data ext4 rw,relatime 0 0" >"$f/mounts"
  echo "21 1 253:0 / $f/data rw,relatime - ext4 /dev/x rw" >"$f/mountinfo"
  (cd user && env -u CARGO_TARGET_DIR -u RUSTUP_TOOLCHAIN nice -n 19 cargo build -q --offline --release -p laufwerke --target-dir "$lwt") >"$log" 2>&1 \
    || { echo "RED: laufwerke does not build ($log)"; exit 1; }
  ln -sf "$lwt/release/laufwerke" "$f/bb/laufwerke"
}

# fake_env F: FAKE_ENV, the launcher's command on F with the tree S (expects S, L and BB): env -i with the WINE_*
# variables, then BusyBox's sh running the launcher L.
fake_env() {
  local f=$1
  FAKE_ENV=(env -i PATH="$f/bb" WINE_TREE="$S" WINE_DATA="$f/data" WINE_MOUNTS="$f/mounts" WINE_MOUNTINFO="$f/mountinfo"
    WINE_USER_RUN="$f/run" WINE_TMP="$f/run" WINE_PATH="$f/bb" WINE_DATA_STATE="$f/nostate/x" WINE_LANG=en_US.UTF-8
    "$BB" sh "$L")
}
