# Progress: carscreen

Where the project stands, what is next, and the known problems. PLAN.md holds the goal and the
rules; NOTES.md holds the evidence behind everything here, by topic.

## Resume here

Read AGENTS.md (commands, layout, gotchas), PLAN.md, this file, then NOTES.md.
Spec-side generators run through `uv run --no-project --with ...`.

## What works

**Peugeot 208 GT (2025): everything.** Picture, sound, touch, going to the car's menus and
back, and the reversing camera with CarPlay back on its own afterwards. GPS and night mode
come through the events socket. A 30 min soak ran clean (NOTES.md "Peugeot 208 GT"). Car speed
reads 0 in P, and stale data zeroes the apps.

**Toyota Corolla Cross (2024, TAS600): everything after a fresh pairing.** The car invites the
laptop, opens the iAP2 tunnel, and gives picture, touch, sound, the volume knob and switching
to its menus and back. Only right after its first-time CarPlay dialog: on a reconnect it never
invites, so there is no tunnel and no sound (NOTES.md "Toyota Corolla Cross").

Working switch sets for both cars are in AGENTS.md ("Peugeot facts", "Toyota facts"). The
daemon gives new cars the set that works on both.

**Around the session:**
- `install.sh` and `uninstall.sh` over the apply/revert scripts; the `carscreen` command
  (status, connect, pair, watch, report).
- `carscreen report`: a summary of a session that testers can paste into a public issue, with
  addresses, network names and positions left out (tested on a fixture full of fake secrets).
  The "Car report" issue form and TESTING.md's checklist go with it.
- The daemon (`crates/carscreen-daemon`) behind the bar widget: auto-connect, several cars,
  pairing a new car from the widget, uplink, night sync, Stay Awake. It runs each session as a
  `car-test.sh` run. Tested against a fake car-test.sh and its spec's tests; not yet in a car.
- The events socket (libs/events) for the companion apps: cartop, gauges, carview, and carobd
  for engine data (PLAN.md "Apps").
- The browser extension (`browser/`) that gives map pages the car's GPS position.
- `SCALE=` enlarges CARPLAY-1 for small car screens (1.25 suits the Peugeot's 1060x480).

## Next

What 0.1 needs now:

1. **A car run of the daemon with both cars**, through the widget and with a new pairing
   (delete the laptop's old pairing in the car, then "Pair a car"). The daemon path and the
   phone identity renamed to `carscreen` have not been tried in a car yet.
2. **Outside testers** on other cars and laptops, reporting with `carscreen report` and the
   "Car report" issue form (TESTING.md).

Then:

3. **Make the working switches the default in the crates and specs.** The daemon already
   gives new cars `CARPLAY_SCREEN_SUSPEND=1`, `CARPLAY_IAP2_ANSWERS=stopped`,
   `CARPLAY_CTRL_IPHONE=1` and `CARPLAY_EARLY_UPDATES=1` (`default_car_env` in
   crates/carscreen-daemon/src/core.rs), and sets `CARPLAY_LOCATION` and `CARSCREEN_EVENTS`
   from its settings. In `carplay-bluetooth` and `carplay-sender` they are still off unless
   set, and libs/ describes them as field switches. Also an album name in `5001` (group 0
   parameter 6), which neither the spec nor the crate sends yet.
4. **Fold the rest of the field fixes into the specs and crates**: the certificate request
   without the serial (libs/bluetooth still asks for the serial first, and `carplay-bluetooth`
   sends the plain request only with `CARPLAY_IAP2_PLAIN_CERT_REQUEST`, which car-test.sh
   sets); taking the screen after RECORD by default (in libs/session, but `carplay-sender`
   needs `--take-screen`); the IPv6 scope on link-local addresses (in the code, not yet in a
   spec). Done: Bonjour plus the control invite (libs/session 0.3.0, `carplay-ctrl`) and
   slice-only key frames.
5. **Take the screen back on demand** from the widget (`take_screen` answers `failed` today;
   the daemon needs a way to ask `carplay-sender`).
6. **libs/session**: `modesChanged` as a full snapshot after the car's `changeModes`, and the
   phone's own `requestUI` to give the screen back to the car. Both are hypotheses to test in a
   car first. libs/iap2: the `4e0c`, `4e0e` and `4300` layouts, marked unverified until a
   capture confirms them.
7. **Car buttons as Linux input.** Both cars list a buttons HID device in `/info` (Peugeot
   `Buttons`, Toyota `ButtonInput`, plus telephone keys). Pass each descriptor and its raw
   reports to `/dev/uhid`, so media keys reach playerctl like any keyboard's, and publish them
   as `input` events. Needs a udev rule for `/dev/uhid` (an apply/revert pair). The Toyota's
   iAP2 HID (`6800`) is a second source.
8. **More laptops**: only a MediaTek MT7925 has been tried in a car.
9. **Later**: packaging, wired cars through a USB device board, Android Auto, compatibility
   reports sent from the widget (PLAN.md "Direction").

## To check in a car

- The daemon's own work: auto-connect, pairing from the widget, the uplink, Stay Awake (item 1
  of "Next").
- `carscreen report` on a fresh car session, read line by line for anything identifying.
- Night sync with a theme switch mid-session, now run by the daemon (fixed after it looped
  with a bar on CARPLAY-1; dry runs only since).
- A stale event live: leave CarPlay for the car's menus for 5 s; `link` should go to fps 0
  with `"stale": true`.
- `setNightMode` and its parameter name: cross dusk or drive into a garage.
- `PASCD` speed and gear while driving (the layout in libs/iap2 is a guess).
- How long the picture stays black on a theme switch with the theme-set hook.
- Switching the ignition back on after a switch-off.

## Known problems

- **Toyota reconnects.** Without the first-time dialog the car answers `5702` at once, never
  invites, never opens the tunnel, and drops Bluetooth every 60 s; picture and touch come up
  but no sound. Tried without change: identification first, joining Wi-Fi before Bluetooth
  (`WIFI_FIRST=1`). Next: record a real iPhone reconnecting to the car cold, then try a second
  `5702` after the car's `5703`, the iPhone's longer `4e0e` after `5703`, and the `4e0x` set
  again over the tunnel. Compare our SETUP and RECORD bodies with an iPhone's.
- **Switching the car off** borrows the screen (`uiNotification`) and takes main audio;
  tapping CarPlay then sends nothing, so the picture stays away until the ignition comes back
  (not tried yet).
- **Bluetooth audio on the car** takes the screen back from CarPlay, and tapping CarPlay
  afterwards sends nothing. Sound must stay inside the session.
- **TEARDOWN at the end of a session** goes unanswered by both cars; they go quiet anyway.
- With `TRACE=1`, `btmon` outlives the run until its timeout.
- Apps opened from the Omarchy menu were once seen opening on the laptop panel while the
  pointer was on the car screen. Not reproduced since; `tools/focus-log.sh` logs focus
  changes during a session to `~/.local/state/carscreen/focus.log`.

## Checklist for every car

Record results in NOTES.md, with a photo or video. `tools/car-bench.sh <car address> <label>`
automates 1 to 5 and prints the numbers; film the car screen during its video step for 2, and
note what the car draws for 1.

1. The size the car reports in `/info`, and whether the stream fills the whole CarPlay area
   (no bars, nothing of the car's own drawn over it).
2. Video playback: the same 1080p clip fullscreen in mpv on CARPLAY-1 for 2 minutes, filmed
   with a phone; note stutter, dropped frames and smearing in fast motion.
3. Text: scroll a long file in a terminal and a long page in the browser.
4. A theme switch during playback (the picture must come back by itself).
5. Stop, then start again: time until the picture is back.
6. Sound with the video, and lip sync.

## Design decisions

- Wireless cars first; wired-only cars later, through a small USB device board.
- The car link uses the built-in Wi-Fi card, switched to the car's network for the session;
  internet comes from a separate uplink. Two connections on one card time-share the radio and
  both collapse (NOTES.md "One Wi-Fi card, one network").
- The bar icon is a generic car glyph, not Apple's CarPlay logo; "CarPlay" appears only in
  descriptive text. Plugin id `io.github.xymbol.carscreen`.
- Product code stays protocol neutral, so Android Auto can join later; protocol code lives in
  its own crates.
- Rust for the product, Python for tools.
- Specs in `libs/` change with the code. Until 2026-12-01 the crates were written clean room
  from `libs/` alone; that rule is dropped, and the license rules stay (README.md "Credit").
