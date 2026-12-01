#!/usr/bin/env bash
# Open tools/clock.html fullscreen on the CARPLAY-1 headless output, in its own Chromium
# profile. Chromium names app windows after the URL and ignores --class for that; --class
# only tags the process for "stop". Usage: clock-window.sh [log-port | --native]   (stop it with: clock-window.sh stop)
set -euo pipefail
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen"
CLASS=carplay-clock
if [ "${1:-}" = stop ]; then
  pkill -f -- "--class=$CLASS" || true
  exit 0
fi
if [ "${1:-}" = --native ]; then
  WS=$(hyprctl monitors -j | jq -r '.[] | select(.name == "CARPLAY-1") | .activeWorkspace.id')
  SIZE=$(hyprctl monitors -j | jq -r '.[] | select(.name == "CARPLAY-1") | "\(.width)x\(.height)"')
  hyprctl eval "hl.exec_cmd(\"/usr/bin/python3 $(cd "$(dirname "$0")" && pwd)/clock_client.py $SIZE --class=$CLASS\", { workspace = \"$WS silent\", fullscreen = true })" >/dev/null
  sleep 2
  hyprctl clients -j | jq -r '.[] | select(.workspace.id == '"$WS"') | "\(.class) at \(.at) size \(.size) fullscreen \(.fullscreen)"'
  exit 0
fi
PORT="${1:-8765}"
PAGE="file://$(cd "$(dirname "$0")" && pwd)/clock.html?log=$PORT"
WS=$(hyprctl monitors -j | jq -r '.[] | select(.name == "CARPLAY-1") | .activeWorkspace.id')
[ -n "$WS" ] || { echo "CARPLAY-1 not found; run scripts/apply-headless.sh" >&2; exit 1; }
mkdir -p "$STATE/chromium"
hyprctl eval "hl.exec_cmd(\"chromium --class=$CLASS --user-data-dir=$STATE/chromium --no-first-run --touch-events=enabled --app=$PAGE\", { workspace = \"$WS silent\", fullscreen = true })" >/dev/null
for _ in $(seq 50); do
  hyprctl clients -j | jq -e --arg c "$CLASS" '.[] | select(.class | test("clock.html"))' >/dev/null && break
  sleep 0.2
done
hyprctl clients -j | jq -r --arg c "$CLASS" '.[] | select(.class | test("clock.html")) | "\(.class) on monitor \(.monitor) ws \(.workspace.name) at \(.at) size \(.size) fullscreen \(.fullscreen)"'
