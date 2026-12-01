#!/usr/bin/env bash
# Logs which monitor Hyprland focuses and where windows open, with the pointer's position, to
# find out why apps opened from the menu land on the laptop panel with the pointer on the car
# screen (2026-11-29, not reproduced at the desk). Run it during a car session; Ctrl-C stops.
# Usage: tools/focus-log.sh [log file] (default ~/.local/state/carscreen/focus.log)
set -uo pipefail
LOG="${1:-${XDG_STATE_HOME:-$HOME/.local/state}/carscreen/focus.log}"
SOCKET="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/hypr/${HYPRLAND_INSTANCE_SIGNATURE:?not in a Hyprland session}/.socket2.sock"
mkdir -p "$(dirname "$LOG")"
echo "focus-log: writing to $LOG" >&2
{
  echo "$(date -Is) start: monitors $(hyprctl monitors -j | jq -c '[.[] | {name, focused, x, y, width, height, scale}]')"
  socat -u "UNIX-CONNECT:$SOCKET" - | while IFS= read -r line; do
    case $line in
      focusedmon\>\>*|openwindow\>\>*|monitoradded\>\>*|monitorremoved\>\>*|configreloaded*|openlayer\>\>*|closelayer\>\>*)
        printf '%s %s  [pointer %s, focused %s]\n' "$(date +%H:%M:%S.%3N)" "$line" \
          "$(hyprctl cursorpos | tr -d ' ')" \
          "$(hyprctl monitors -j | jq -r '.[] | select(.focused) | .name')" ;;
    esac
  done
} | tee -a "$LOG"
