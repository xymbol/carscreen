#!/usr/bin/env bash
# Create a Hyprland headless output for the car screen. Runtime only: nothing is written to the
# Hyprland config, and a Hyprland restart removes it. Usage: [SCALE=s] apply-headless.sh [WxH] [fps]
# SCALE (default 1) makes everything on the car screen bigger; the car still gets WxH pixels.
# Hyprland rounds it to a scale that divides WxH evenly (1.5 on 1060x480 became 1.67). On the
# Peugeot's 1060x480, 1.25 was the easiest to touch (2026-11-23); 1.6 suits 1280x720.
source "$(dirname "$0")/lib.sh"
MODE="${1:-800x480}"; FPS="${2:-60}"; NAME=CARPLAY-1
SCALE="${SCALE:-1}"
if ! hyprctl monitors all -j | jq -e --arg n "$NAME" '.[] | select(.name == $n)' >/dev/null; then
  hyprctl output create headless "$NAME" >/dev/null
fi
# The car screen sits just above the laptop panel, centered on it (logical size: scale applied).
read -r PX PY PW < <(hyprctl monitors -j | jq -r --arg n "$NAME" \
  '[.[] | select(.name != $n)] | min_by(.y) | "\(.x) \(.y) \((.width / .scale) | floor)"')
read -r LW LH < <(awk -v w="${MODE%x*}" -v h="${MODE#*x}" -v s="$SCALE" 'BEGIN { printf "%d %d\n", w / s, h / s }')
X=$(( PX + (PW - LW) / 2 )); Y=$(( PY - LH ))
# Hyprland's Lua config rejects `hyprctl keyword`; rules go through eval. A config reload drops it.
hyprctl eval "hl.monitor({ output = \"$NAME\", mode = \"${MODE}@${FPS}\", position = \"${X}x${Y}\", scale = $SCALE })" >/dev/null
# Bind only our virtual touchscreen (tools/touch_rx.py) to this output.
hyprctl eval "hl.device({ name = \"carscreen-touch\", output = \"$NAME\" })" >/dev/null
for _ in $(seq 20); do
  hyprctl monitors -j | jq -e --arg n "$NAME" --arg m "$MODE" '.[] | select(.name == $n and "\(.width)x\(.height)" == $m)' >/dev/null && break
  sleep 0.1
done
# For the theme-set hook (scripts/hooks/theme-set), which puts this size back after a reload.
printf '%s %s %s\n' "$MODE" "$FPS" "$SCALE" >"$STATE_DIR/headless"
log "headless output $NAME at ${MODE}@${FPS}, x=$X"
hyprctl monitors -j | jq -r --arg n "$NAME" '.[] | select(.name == $n) | "\(.name) \(.width)x\(.height)@\(.refreshRate) at \(.x),\(.y)"'
