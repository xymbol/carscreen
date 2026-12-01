#!/usr/bin/env bash
# The test clip for car benches: 60 s of 1920x1080 at 60 fps with motion everywhere and a frame
# counter (ffmpeg's testsrc2), plus a 440 Hz beep every second for checking sound later. Made
# locally, once; every car gets the same input. Prints the clip's path.
set -euo pipefail
DIR="${XDG_STATE_HOME:-$HOME/.local/state}/carscreen/bench"
CLIP="$DIR/clip-1080p60.mp4"
if [ ! -s "$CLIP" ]; then
  mkdir -p "$DIR"
  ffmpeg -loglevel error -y \
    -f lavfi -i testsrc2=size=1920x1080:rate=60 \
    -f lavfi -i sine=frequency=440:beep_factor=4:sample_rate=48000 \
    -t 60 -c:v libx264 -preset veryfast -pix_fmt yuv420p -g 60 -c:a aac -shortest "$CLIP.tmp.mp4"
  mv "$CLIP.tmp.mp4" "$CLIP"
fi
echo "$CLIP"
