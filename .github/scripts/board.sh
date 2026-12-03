#!/usr/bin/env bash
# Draws every view of the board from the demo list, headless, so a view that
# cannot draw fails the build. Takes the waybill-board to run.
set -euo pipefail
board="$1"
out="$(mktemp -d)"
export GDK_BACKEND=broadway BROADWAY_DISPLAY=:19 WAYBILL_CONFIG_DIR="$out" WAYBILL_RUNTIME_DIR="$out"
gtk4-broadwayd :19 >/dev/null 2>&1 &
daemon=$!
trap 'kill $daemon; rm -rf "$out"' EXIT
sleep 2
draw() {
  local name="$1"
  shift
  timeout 60 "$board" --demo --shot "$out/$name.png" "$@"
  [[ -s $out/$name.png ]] || { echo "error: $name drew nothing" >&2; exit 1; }
}
for tab in board lanes desk lines log pulse; do draw "$tab" --tab "$tab"; done
draw card --open "Playtest the lantern" --press x
draw odd --do "ẞ é"
draw drawer --drawer
