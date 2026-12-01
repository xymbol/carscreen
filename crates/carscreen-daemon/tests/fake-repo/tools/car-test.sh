#!/usr/bin/env bash
# A stand-in for tools/car-test.sh in the daemon's tests: writes the same status.json steps,
# carplay-bluetooth's stdout lines (bluetooth.out) and sender.log lines, and reads the control
# FIFO (bluetooth.in), at a pace set by FAKE_* variables (the car's env in daemon.json, or the
# daemon's own environment).
#   FAKE_WAIT=<s>    how long the car takes to show up (default 1)
#   FAKE_CAR=<addr>  which of the given cars sends its Wi-Fi details (default the first)
#   FAKE_PAIR=<addr> with new pairing on, this car asks to pair (code 482913, "New car") and,
#                    once accepted, is the car of the run
#   FAKE_FAIL=1      stop with an error while joining the car's Wi-Fi
#   FAKE_BORROW=1    the car borrows its screen once on screen, and gives it back
# Control lines received go to control.log in the run folder.
trap 'exit 0' INT TERM
S="${XDG_STATE_HOME:?}/carscreen"
RUN="$S/car-test/$(date +%Y%m%d-%H%M%S%N)"
mkdir -p "$RUN"
echo "$*" > "$RUN/args"
env | grep -E '^(AUDIO|TOUCH|CARPLAY_|CARSCREEN_|NO_UPLINK|STAY_AWAKE|PAIR_NEW)' | sort > "$RUN/env"
st() { printf '{"state":"%s","detail":"%s"}\n' "$1" "$2" > "$S/status.json.tmp" && mv "$S/status.json.tmp" "$S/status.json"; }
trap 'trap "" INT TERM; st off "last run: $RUN"; exit 0' INT TERM
# Background sleeps, so a stop is handled at once, as car-test.sh does within a second.
pause() { sleep "$1" & wait $!; }
OUT="$RUN/bluetooth.out"
: > "$OUT"
mkfifo -m 600 "$RUN/bluetooth.in"
exec 3<>"$RUN/bluetooth.in"

CAR=""
[ "$2" = new ] || CAR=${FAKE_CAR:-${2%%,*}}
NEW=${PAIR_NEW:-0}
PENDING=""; PAIRED=""
st connecting "setting up Bluetooth"; pause 0.5
st found "waiting for the car to pair"
START=$SECONDS
while :; do
  if read -r -t 0.2 -u 3 line; then
    echo "$line" >> "$RUN/control.log"
    case "$line" in
      "new on") NEW=1 ;;
      "new off")
        NEW=0
        [ -n "$PENDING" ] && echo "pairing-failed device=$PENDING reason=cancelled" >> "$OUT"
        PENDING="" ;;
      "accept "*)
        if [ -n "$PENDING" ] && [ "${line#accept }" = "$PENDING" ]; then
          echo "paired device=$PENDING name=\"New car\"" >> "$OUT"
          PAIRED=$PENDING; CAR=$PENDING; PENDING=""; START=$((SECONDS - ${FAKE_WAIT:-1}))
        fi ;;
      "reject "*)
        if [ -n "$PENDING" ]; then
          echo "pairing-failed device=$PENDING reason=rejected" >> "$OUT"; PENDING=""; FAKE_PAIR=""
        fi ;;
    esac
  fi
  if [ "$NEW" = 1 ] && [ -n "${FAKE_PAIR:-}" ] && [ -z "$PENDING$PAIRED" ]; then
    echo "pairing device=$FAKE_PAIR code=482913 name=\"New car\"" >> "$OUT"
    PENDING=$FAKE_PAIR
  fi
  # Without a pairing to make, the car shows up after FAKE_WAIT.
  if [ -n "$CAR" ] && { [ -z "${FAKE_PAIR:-}" ] || [ -n "$PAIRED" ]; } \
     && [ $((SECONDS - START)) -ge "${FAKE_WAIT:-1}" ]; then
    break
  fi
done
echo "wifi ssid=\"Car-1234\" details=\"$RUN/wifi-details.json\" channel=36 ipv6=fe80::1 port=7000 homekit_id= car=$CAR" >> "$OUT"
pause 0.3
st connecting "joining Car-1234"; pause 1
if [ "${FAKE_FAIL:-0}" = 1 ]; then st off "last run: $RUN"; exit 1; fi
st connecting "AirPlay session with the car"; pause 0.5
st streaming "on the car screen, 1060x480"
if [ "${FAKE_BORROW:-0}" = 1 ]; then
  pause 1.5; echo $'\e[32m INFO\e[0m screen: suspended (head unit took the screen)' >> "$RUN/sender.log"
  pause 1.5; echo $'\e[32m INFO\e[0m screen: resuming (head unit gave the screen back)' >> "$RUN/sender.log"
fi
while true; do pause 0.2; done
