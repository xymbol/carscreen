#!/usr/bin/env bash
# The checklist for every car, automated. Starts a car session (tools/car-test.sh), runs fixed
# steps on CARPLAY-1 while the session records its stats, then reports.
#
#   tools/car-bench.sh <CAR-ADDR> [label]
#
# Steps, each marked in the run's markers.jsonl:
#   idle      20 s, nothing on CARPLAY-1
#   video     60 s, the test clip (tools/bench/make-clip.sh) fullscreen in mpv
#   terminal  30 s, a terminal printing 60 lines a second
#   browser   30 s, a page scrolling itself at 240 px/s (separate Chromium profile)
#   theme     30 s, the clip again with a theme switch at 10 s and back at 20 s (THEME=0 skips)
#   reconnect stop the session, start it again, time until the picture is back (RECONNECT=0 skips)
#
# The bench windows close after their step. The report (tools/car-report.py) is printed at the
# end and saved as summary.json in the run's log folder. Settings for car-test.sh (AUDIO=...,
# TUNNEL=...) pass through.
set -euo pipefail
cd "$(dirname "$0")/.."
CAR="${1:?car Bluetooth address, from: tools/car-test.sh scan}"
export RUN_LABEL="${2:-}"
REPO="$PWD"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen"
STATUS="$STATE/status.json"
BENCH_PROFILE="$STATE/bench/chromium"
CLIP=$(tools/bench/make-clip.sh)
CT_PID=""; RUN=""; ORIG_THEME=""

state() { jq -r '.state // empty' "$STATUS" 2>/dev/null || true; }
mark() {  # mark <step> <event> [extra JSON fields]
  local extra="${3:-}"
  printf '{"t":%s,"step":"%s","event":"%s"%s}\n' "$(date +%s.%3N)" "$1" "$2" "${extra:+,$extra}" \
    >>"$RUN/markers.jsonl"
}
close_bench_windows() {
  pkill -f -- '[c]arscreen-bench' 2>/dev/null || true
  pkill -f -- "[c]arscreen/bench/chromium" 2>/dev/null || true
}
on_car() {  # on_car <command without double quotes>: start it on CARPLAY-1's workspace
  local ws
  ws=$(hyprctl monitors -j | jq -r '.[] | select(.name == "CARPLAY-1") | .activeWorkspace.id')
  [ -n "$ws" ] || { echo "CARPLAY-1 is not there" >&2; return 1; }
  hyprctl eval "hl.exec_cmd(\"$1\", { workspace = \"$ws silent\" })" >/dev/null
}
start_session() {  # start_session <log name>: car-test.sh in the background
  tools/car-test.sh start "$CAR" 1800 >"$STATE/bench/$1.out" 2>&1 &
  CT_PID=$!
}
wait_streaming() {  # wait_streaming <seconds>
  local deadline=$((SECONDS + $1))
  until [ "$(state)" = streaming ]; do
    kill -0 "$CT_PID" 2>/dev/null || { echo "car-test.sh exited; see $STATE/bench/*.out" >&2; return 1; }
    [ "$SECONDS" -lt "$deadline" ] || { echo "not streaming after $1 s" >&2; return 1; }
    sleep 1
  done
}
stop_session() {
  [ -n "$CT_PID" ] && kill -0 "$CT_PID" 2>/dev/null || return 0
  tools/car-test.sh stop >/dev/null
  wait "$CT_PID" 2>/dev/null || true
  CT_PID=""
}
cleanup() {
  set +e
  close_bench_windows
  [ -n "$ORIG_THEME" ] && [ "$(omarchy-theme-current)" != "$ORIG_THEME" ] && omarchy-theme-set "$ORIG_THEME" >/dev/null 2>&1
  stop_session
  if [ -n "$RUN" ]; then
    echo
    /usr/bin/python3 tools/car-report.py "$RUN"
  fi
}
trap cleanup EXIT INT TERM

mkdir -p "$STATE/bench"
BEFORE=$(date +%s)
echo "Starting the car session (pair or reconnect as usual)..."
start_session session-1
wait_streaming 600
RUN=$(ls -d "$STATE"/car-test/*/ | tail -1); RUN=${RUN%/}
[ "$(stat -c %Y "$RUN")" -ge "$BEFORE" ] || { echo "no new run folder" >&2; exit 1; }
echo "Streaming. Run folder: $RUN"
sleep 5

step() {  # step <name> <seconds> [command for CARPLAY-1]
  echo "step $1 ($2 s)"
  mark "$1" start
  [ -n "${3:-}" ] && on_car "$3"
  sleep "$2"
  mark "$1" end
  close_bench_windows
  sleep 3
}

step idle 20
step video 60 "mpv --fs --loop-file=inf --really-quiet --wayland-app-id=carscreen-bench $CLIP"
step terminal 30 "foot --app-id=carscreen-bench-term $REPO/tools/bench/scroll-text.sh"
step browser 30 "chromium --app=file://$REPO/tools/bench/scroll.html --user-data-dir=$BENCH_PROFILE --no-first-run"

if [ "${THEME:-1}" = 1 ]; then
  ORIG_THEME=$(omarchy-theme-current)
  OTHER=$(omarchy-theme-list | grep -vxF "$ORIG_THEME" | head -1)
  echo "step theme (30 s): $ORIG_THEME -> $OTHER -> back"
  mark theme start
  on_car "mpv --fs --loop-file=inf --really-quiet --wayland-app-id=carscreen-bench $CLIP"
  sleep 10; omarchy-theme-set "$OTHER" >/dev/null 2>&1 || true
  sleep 10; omarchy-theme-set "$ORIG_THEME" >/dev/null 2>&1 || true
  sleep 10
  mark theme end
  close_bench_windows
  sleep 3
fi

if [ "${RECONNECT:-1}" = 1 ]; then
  echo "step reconnect: stopping, then starting again"
  stop_session
  T0=$(date +%s.%3N)
  start_session session-2
  if wait_streaming 300; then
    SECS=$(awk -v a="$T0" -v b="$(date +%s.%3N)" 'BEGIN { printf "%.1f", b - a }')
    mark reconnect result "\"seconds\":$SECS"
    echo "   picture back after $SECS s"
  else
    mark reconnect result '"seconds":null'
  fi
  sleep 10
fi
