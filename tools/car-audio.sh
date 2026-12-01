#!/usr/bin/env bash
# Audio source for carplay-sender --audio-cmd: raw PCM, S16LE 48 kHz stereo, on stdout.
#
# Creates a PipeWire null sink for the car (user level, through pactl), makes it the default
# output while running so every app plays to the car, and records its monitor. On exit the
# previous default output comes back and the sink is removed.
set -euo pipefail
SINK=carscreen-audio

# A sink left over from a run that did not clean up.
for m in $(pactl list short modules | awk -v s="sink_name=$SINK" 'index($0, s) {print $1}'); do
  pactl unload-module "$m" || true
done

PREV=$(pactl get-default-sink 2>/dev/null || true)
MODULE=""
REC=""
cleanup() {
  set +e
  [ -n "$REC" ] && kill "$REC" 2>/dev/null
  # A newer run replaces our sink with its own (see the leftover check above). Then the
  # default output is its business: leave it alone, or we would undo it mid-session. Module
  # numbers are reused, so ownership is the carscreen.owner property, not the number.
  if [ -n "$MODULE" ] && pactl list short modules | awk -v m="$MODULE" -v o="carscreen.owner=$$ " \
      '$1 == m && index($0, o) {f=1} END {exit !f}'; then
    [ -n "$PREV" ] && [ "$PREV" != "$SINK" ] && pactl set-default-sink "$PREV"
    pactl unload-module "$MODULE"
    echo "car-audio: sink removed, default output back to ${PREV:-unset}" >&2
  else
    echo "car-audio: a newer run owns the sink; default output left alone" >&2
  fi
}
trap cleanup EXIT
trap 'exit 0' INT TERM HUP

MODULE=$(pactl load-module module-null-sink sink_name="$SINK" \
  "sink_properties=device.description=CarPlay carscreen.owner=$$" rate=48000 channels=2 format=s16le)
pactl set-default-sink "$SINK"
echo "car-audio: default output is $SINK (was ${PREV:-unset})" >&2
# Streams already playing keep their sink when the default changes; bring them along.
for i in $(pactl list short sink-inputs | cut -f1); do pactl move-sink-input "$i" "$SINK" 2>/dev/null || true; done

# In the background so a TERM runs the trap at once. node.dont-move pins the recorder to our
# sink: without it WirePlumber moves it to the new default's monitor when the user picks the
# laptop speaker, and the car echoes the speaker (2026-11-25).
parec --raw --format=s16le --rate=48000 --channels=2 --latency-msec=10 -d "$SINK.monitor" \
  --property=node.dont-move=true &
REC=$!
wait "$REC"
