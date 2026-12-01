#!/usr/bin/env bash
# Video source for carplay-sender in a car: CARPLAY-1 at the car's size, captured through the
# portal as H.264 on stdout. Usage: tools/car-video.sh <WxH>
set -euo pipefail
cd "$(dirname "$0")/.."
SIZE="${1:?WxH}"
scripts/apply-headless.sh "$SIZE" >&2
# hyprctl reload (a theme switch runs it) resets CARPLAY-1 to its default mode; put the car's
# size back once it has been wrong on two checks in a row.
(
  wrong=0
  while sleep 2; do
    if hyprctl monitors -j | jq -e --arg m "$SIZE" '.[] | select(.name == "CARPLAY-1" and "\(.width)x\(.height)" == $m)' >/dev/null; then
      wrong=0
    elif (( ++wrong >= 2 )); then
      echo "car-video: CARPLAY-1 lost its size, restoring" >&2
      scripts/apply-headless.sh "$SIZE" >&2 || true
      wrong=0
    fi
  done
) &
WATCH=$!
PY=""
trap 'kill $WATCH $PY 2>/dev/null; exit 0' TERM INT HUP
trap 'kill $WATCH $PY 2>/dev/null' EXIT
# The capture exits when it stalls (the monitor was reconfigured); start a new one on the same
# stdout. The sender sees a fresh SPS, PPS and key frame.
while :; do
  /usr/bin/python3 tools/portal_h264.py "$SIZE" &
  PY=$!
  wait $PY || true
  sleep 0.5
done
