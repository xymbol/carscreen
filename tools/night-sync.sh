#!/usr/bin/env bash
# Follow the car's night mode with the Omarchy theme while a car session runs: the night theme
# when the car says night, the day theme when it says day, and the theme from before the
# session once it ends. Reads carscreen's events socket (libs/events); waits for it between
# sessions. Started by the bar plugin, or by hand. Usage: tools/night-sync.sh
#
# One copy runs at a time (a lock in the state folder): the bar plugin starts one per bar, and
# with CARPLAY-1 up there are two bars. Stopping a copy leaves the theme alone, because a theme
# switch reloads the shell and stops every copy mid-session; the theme goes back when the
# session ends, or at the next start when no session is running.
#
# DAY_THEME and NIGHT_THEME (default flexoki-light and tokyo-night) take Omarchy theme names.
# NIGHT_SYNC_DRY=1 logs the switches instead of making them, and with THEME_NAME_FILE set
# reads and writes that file as the current theme (for tests).
set -uo pipefail
DAY_THEME=$(tr '[:upper:] ' '[:lower:]-' <<<"${DAY_THEME:-flexoki-light}")
NIGHT_THEME=$(tr '[:upper:] ' '[:lower:]-' <<<"${NIGHT_THEME:-tokyo-night}")
SOCKET="${CARSCREEN_EVENTS_SOCKET:-${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/carscreen/events.sock}"
STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen"
# "<theme before the session> <theme this script set>", kept until the theme is put back, so a
# crash or a reboot mid-session still restores it on the next start.
SAVED="$STATE_DIR/night-sync.saved"
LOCK="$STATE_DIR/night-sync.lock"
THEME_NAME_FILE="${THEME_NAME_FILE:-$HOME/.local/state/omarchy/current/theme.name}"
mkdir -p "$STATE_DIR"

log() { printf '%s night-sync: %s\n' "$(date -Is)" "$*" >&2; }
current() { cat "$THEME_NAME_FILE" 2>/dev/null; }

set_theme() {
  if [ "${NIGHT_SYNC_DRY:-}" = 1 ]; then
    printf '%s\n' "$1" >"$THEME_NAME_FILE"
  else
    omarchy-theme-set "$1" </dev/null >/dev/null 2>&1 || log "omarchy-theme-set $1 failed"
  fi
}

follow() {
  local target cur prev mine
  if [ "$1" = true ]; then target=$NIGHT_THEME; else target=$DAY_THEME; fi
  cur=$(current)
  if [ -f "$SAVED" ]; then
    read -r prev mine <"$SAVED"
    [ "$mine" = "-" ] && return
    # Someone picked another theme during the session: leave their choice alone.
    if [ "$cur" != "$mine" ]; then
      log "theme changed by hand to $cur; not following the car this session"
      printf '%s %s\n' "$cur" "-" >"$SAVED"
      return
    fi
  else
    prev=$cur
  fi
  printf '%s %s\n' "$prev" "$target" >"$SAVED"
  if [ "$cur" != "$target" ]; then
    log "night mode $1: $cur -> $target"
    set_theme "$target"
  fi
}

restore() {
  local prev mine cur
  [ -f "$SAVED" ] || return 0
  read -r prev mine <"$SAVED"
  cur=$(current)
  if [ "$mine" != "-" ] && [ "$cur" = "$mine" ] && [ -n "$prev" ] && [ "$prev" != "$cur" ]; then
    log "session over: $cur -> $prev"
    set_theme "$prev"
  fi
  rm -f "$SAVED"
}

MAIN=$$

listen() {
  socat -u "UNIX-CONNECT:$SOCKET" - 2>/dev/null | while IFS= read -r line; do
    # Killed outright, the main copy leaves this loop behind; it must not act on its own.
    kill -0 "$MAIN" 2>/dev/null || exit 0
    case $(jq -r '.event // empty' <<<"$line" 2>/dev/null) in
      night_mode) follow "$(jq -r '.on' <<<"$line")" ;;
      session) [ "$(jq -r '.state' <<<"$line")" = stopped ] && restore ;;
    esac
  done
  # The sender removes the socket when the session ends. A dropped connection with the socket
  # still there is this copy being stopped, not the end of the session.
  [ -S "$SOCKET" ] || restore
}

kill_tree() {
  local child
  for child in $(pgrep -P "$1"); do kill_tree "$child"; done
  kill "$1" 2>/dev/null
}

stop() {
  trap - TERM INT HUP
  local child
  for child in $(pgrep -P $$); do kill_tree "$child"; done
  exit 0
}
trap stop TERM INT HUP

exec 9>"$LOCK"
if ! flock -n 9; then
  log "another copy is running; waiting"
  # In the background so a signal is handled at once.
  flock 9 &
  wait $! || exit 0
fi

[ -S "$SOCKET" ] || restore
log "watching $SOCKET (day $DAY_THEME, night $NIGHT_THEME)"
while :; do
  if [ -S "$SOCKET" ]; then
    # In the background so a signal is handled at once, not after the session.
    listen 9>&- &
    wait $!
  fi
  sleep 2 9>&- &
  wait $!
done
