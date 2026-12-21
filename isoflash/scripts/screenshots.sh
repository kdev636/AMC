#!/usr/bin/env bash
# Renders every screen of isoflash on a virtual X display and saves PNGs to screenshots/.
# Needs: Xvfb, ImageMagick (import), and a Rust toolchain. Uses --demo, so no USB drive is touched.
set -euo pipefail

cd "$(dirname "$0")/.."
OUT_DIR="screenshots"
DISPLAY_NUM="${DISPLAY_NUM:-:99}"
WIDTH=1040
HEIGHT=680

cargo build --release --quiet
BIN="target/release/isoflash"
mkdir -p "$OUT_DIR"

Xvfb "$DISPLAY_NUM" -screen 0 1200x800x24 -nolisten tcp >/dev/null 2>&1 &
XVFB_PID=$!
trap 'kill "$XVFB_PID" 2>/dev/null || true' EXIT
sleep 1

shot() {
    local name="$1"; shift
    DISPLAY="$DISPLAY_NUM" "$BIN" --demo "$@" >/dev/null 2>&1 &
    local pid=$!
    sleep 3
    DISPLAY="$DISPLAY_NUM" import -window root -crop "${WIDTH}x${HEIGHT}+0+0" +repage "$OUT_DIR/$name.png"
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    echo "wrote $OUT_DIR/$name.png"
}

shot 01-idle            --screen idle
shot 02-ready           --screen ready
shot 03-confirm         --screen confirm
shot 04-writing         --screen writing --progress 0.62
shot 05-verify          --screen verify
shot 06-done            --screen done
shot 07-failed          --screen failed
shot 08-light-ready     --light --screen ready
shot 09-light-writing   --light --screen writing --progress 0.62
shot 10-targets         --screen targets
shot 11-settings        --screen settings
shot 12-shortcuts       --screen help
