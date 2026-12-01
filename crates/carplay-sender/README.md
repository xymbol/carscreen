# carplay-sender

The phone side of a CarPlay screen session over IP: it pairs with a head unit's AirPlay
receiver, sets up the session, streams H.264 from any encoder command and turns the head
unit's touch reports into touches on the laptop.

Implements `libs/session/SPEC.md`, `libs/session/tests.yaml` and the byte formats in
`libs/airplay` (through the `airplay` crate).

## What it does

1. Connects to the receiver's AirPlay port (the control channel).
2. Runs pair-setup with setup code 3939 the first time, then pair-verify every session. The
   sender's identity and the receivers it has paired with live in the state directory. If
   verify fails with a known receiver, it forgets it and pairs again.
3. Encrypts the control channel, answers timing requests on a UDP port, sends the initial
   `SETUP`, reads `/info` (display size, HID devices, initial modes).
4. Opens the events channel and answers the head unit's commands: `changeModes` (who owns
   the screen and audio), `hidSendReport` (touches), `forceKeyFrame`, and the rest with 200.
5. Sends UDP keep-alives every 10 seconds, sets up the screen stream, sends `RECORD`, streams
   video (a config frame whenever SPS or PPS change, then one encrypted frame per access
   unit, keep-alive frames when idle) and `POST /feedback` every second.
6. Logs each touch as down, move or up in display pixels, and with `--uinput` also drives a
   uinput multitouch device named `carscreen-touch` sized to the display.

## Build and test

```sh
cd crates/carplay-sender
cargo build
cargo test
```

`tests/conformance.rs` runs the 69 cases in `libs/session/tests.yaml` (`srp_client`,
`timing_response`, `ntp_from_nanos`, `media_times`, `choose_audio_format`, `audio_setup` and
the `modes_*` functions) and fails if the case count changes. Unit tests cover
RTSP parsing, the modes policy, touch tracking and scaling, access unit splitting and frame
packing.

## Usage

```sh
carplay-sender --receiver HOST:PORT --video-cmd "<command>" [--uinput] [--take-screen] \
  [--state-dir DIR]
```

- `--receiver`: the head unit's AirPlay receiver, for example `127.0.0.1:7000`.
- `--video-cmd`: a shell command that prints Annex B H.264 to stdout at the display's size,
  with an access unit delimiter before each access unit. It runs in its own process group and
  is stopped with the sender.
- `--uinput`: deliver touches through `/dev/uinput` as well as logging them.
- `--take-screen`: claim the screen with `modesChanged` right after `RECORD` instead of waiting
  for the head unit to hand it over.
- `--state-dir`: where the identity and paired receivers are kept. Default
  `~/.local/state/carscreen/sender` (under `$XDG_STATE_HOME` when set).

`RUST_LOG=debug` shows every timing reply, keep-alive, feedback and raw HID report.

## Where it differs from the spec

- SPS and PPS go only into the config frame, as the spec says. With `CARPLAY_KEEP_PARAMS`
  set they also stay in the video frame of their access unit, so a test head unit that
  records only video frame NAL units can still decode its recording.
- `hidSendReport` fields are read from `params` and, when there is no `params`, from the
  command dictionary itself: some head units send `uuid` and `hidReport` next to `type`.
