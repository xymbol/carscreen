# Video and touch prototypes

Prototypes for the video and touch path, in Python with the system interpreter
(`/usr/bin/python3`, which has GStreamer bindings; mise's Python does not). Results and
findings: NOTES.md, "Latency".

| Tool | Runs on | Does |
| --- | --- | --- |
| `stream_tx.py` | laptop | portal or generated source, H.264 encode, RTP to the receiver, clock pings |
| `latency_rx.py` | receiver | decode, read timestamp stripes, report latency; sends scripted taps |
| `touch_rx.py` | laptop | uinput touchscreen `carscreen-touch`, fed by the receiver |
| `clock-window.sh` | laptop | clock window fullscreen on CARPLAY-1 (Chromium page, or `--native`) |
| `clock_client.py` | laptop | minimal Wayland clock, for latency without a browser |
| `clock.html` | laptop | clock page that also logs touches to `touch_log.py` |
| `stripes.py` | both | timestamp stripe pattern |
| `control-stub.py` | laptop | stands in for the daemon on the control socket (libs/control); `--auto` plays the car's side for working on the bar plugin |
| `control-test.py` | laptop | runs libs/control/tests.yaml against the stub, or a server given with `--server` |

## Latency run

The receiver is a second Linux machine on the same network, reached over SSH as `receiver`.

```sh
scripts/apply-headless.sh 1920x720
tools/clock-window.sh --native
scp tools/latency_rx.py tools/stripes.py receiver:carscreen-bench/
ssh receiver 'cd carscreen-bench && /usr/bin/python3 latency_rx.py --seconds 66'   # one terminal
/usr/bin/python3 tools/stream_tx.py --host receiver --source portal --encoder va --seconds 60   # another
tools/clock-window.sh stop; scripts/revert-headless.sh
```

The first portal run shows the share picker; pick CARPLAY-1. The restore token is kept in
`~/.local/state/carscreen/portal-restore-token`.

## Touch run

```sh
scripts/apply-headless.sh 1920x720 && tools/clock-window.sh 8765
/usr/bin/python3 tools/touch_log.py 8765 &
ssh receiver 'cd carscreen-bench && /usr/bin/python3 latency_rx.py --seconds 12 --taps "0.25,0.5;0.75,0.5"' &
/usr/bin/python3 tools/touch_rx.py --size 1920x720 --seconds 10
```

# Car bench

Measurements for comparing cars and builds. Every `tools/car-test.sh` run now writes, next to
its logs:

| File | Written by | Per second |
| --- | --- | --- |
| `sender-stats.jsonl` | `carplay-sender --stats-file` | frames, key frames, bytes, time spent waiting in writes, TCP round trip, retransmits, queued bytes, key frame requests |
| `capture-stats.jsonl` | `portal_h264.py` (`CARSCREEN_STATS`) | source buffers, frames to the encoder, frames whose picture changed (effective frame rate), encoded bytes, key frames, stalls |
| `metrics.jsonl` | `car-metrics.py` | Wi-Fi signal, transmit rate, retries and failures to the car, CPU (machine, sender, capture), GPU busy |
| `run.json` | `bench/run-info.py` | car address and name, commit, settings, label |

`car-bench.sh <car address> [label]` runs a whole session with fixed steps and marks them in
`markers.jsonl`; `car-report.py` turns a run into `summary.json` and a table, and compares runs.
The test clip is made locally by `bench/make-clip.sh` (ffmpeg `testsrc2`, 1080p60, a beep every
second).

The effective frame rate counts frames whose luma differs from the previous one, after the
capture's fixed 30 fps. It is what the laptop sends, not what the car shows; filming the car
screen is still the check for that.
