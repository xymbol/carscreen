# AGENTS.md

carscreen: an Omarchy second monitor on the car's screen. Today over wireless CarPlay (the
computer poses as an iPhone and streams a Hyprland headless output, CARPLAY-1); Android Auto
may follow, so product code stays protocol neutral and protocol code lives in its own crates.
Read PLAN.md (goal, hard rules), PROGRESS.md (where things stand, what's next) and NOTES.md
(how the cars behave and why, by topic) before working.

## Layout

- `libs/<name>/SPEC.md` (plus `tests.yaml` or `replay.yaml`): language-neutral specs for
  `iap2`, `airplay`, `session`, `bluetooth`, plus `events`, the socket apps read, and
  `control`, the socket the bar plugin and apps use to read the daemon's state and send it
  commands. They are the source of truth. The generators in
  `scripts/*-ref/` build the test vectors.
- `crates/`: the Rust implementation of the specs. `iap2` and `airplay` are libraries,
  `carplay-bluetooth` is the Bluetooth and iAP2 side (pairing, Wi-Fi handover), and
  `carplay-sender` is the AirPlay session (screen stream, modes, media audio, events, and the
  iAP2 tunnel, which reuses `carplay-bluetooth`'s link and exchange without its BlueZ feature).
  Its second binary, `carplay-ctrl`, advertises the phone on the car's network and answers the
  car's control invite (libs/session "Before the session").
  `carscreen-daemon` serves libs/control and, for now, runs each session as a `car-test.sh`
  run (its README); installed as the user service `carscreen.service` by
  `scripts/apply-daemon.sh`, with the `carscreen` command (status, connect, pair; a client
  of the socket like the widget).
- `tools/`: Python and shell for capture and tests. `car-test.sh` runs a whole car session,
  `car-video.sh` and `portal_h264.py` handle capture and encode, `car-audio.sh` makes a CarPlay
  PipeWire sink (default output while it runs) and prints its PCM.
  `aa-probe.py <car BT address>` is the Android Auto probe: it plays the phone as far as the
  in-band TLS handshake with a self-signed certificate and prints whether the car accepts it
  (`--selftest` checks the probe against a stub; logs in `~/.local/state/carscreen/aa-probe/`).
- `scripts/`: every system change comes as an `apply-*.sh` and `revert-*.sh` pair. `lib.sh`
  provides `as_root` (`sudo -n` when a rule allows the command, otherwise `run0`) for the
  development scripts. A car session's root steps (Bluetooth class and config, the car's
  firewall rules) go through the root helper, `scripts/root/carscreen-helper`, with pkexec
  and no password; it checks every argument and reads nothing from the user's files.
- `pkgbuild/`: the Arch package, built from a tagged release (for the AUR, temporarily
  closed to new accounts; until then, `makepkg -si` in `pkgbuild/`). It installs a
  root-owned tree in `/usr/lib/carscreen` (binaries in `bin/`, `tools/`, `scripts/`, the root
  helper), the polkit action, the uinput udev rule, the user unit and `carscreen-check`
  (`scripts/check.sh`); `scripts/lib.sh` sets `PACKAGED` when it runs from there, and
  `TRACE` and `PCAP` refuse to run. No setup step: the widget or `systemctl --user enable
  --now carscreen.service` turns it on, the first car session sets the Bluetooth class, and
  the package's `pre_remove` puts Bluetooth and the firewall back. `install.sh` is for
  development from a checkout; `pkgbuild/carscreen.service` and the unit
  `scripts/apply-daemon.sh` writes are kept in step.
- Release: bump the crates' `version`, `pkgver` and the plugin's `manifest.json` together;
  tag `vX.Y.Z` and push the tag; download GitHub's tarball for the tag twice (it must hash the
  same), pin its SHA-256 in `pkgbuild/PKGBUILD` in a commit after the tag (a tag cannot hold
  its own tarball's hash) and check it with `makepkg --verifysource`. Then put that commit's
  full hash in the `git checkout` of the plugin README's install steps, which pin the package
  recipe for the marketplace review; never move a pushed tag. Arch package names:
  `h264parse` comes from `gst-plugins-bad-libs` and `videoconvert` from
  `gst-plugins-base-libs`; check new dependencies with `pacman -T`.
- Changelog: each user-visible change adds a line under "Unreleased" in `CHANGELOG.md`, in
  the same commit, in either repo (a plugin change gets a second commit here). Spec changes go
  there only when they break existing apps. A release renames "Unreleased" to the version and
  date; the GitHub release notes for the tag are that section plus the spec versions it ships.
- Root helper changes: test it as root without touching the system in a user namespace,
  `unshare -r -m`, with copies bind-mounted over `/etc/bluetooth`, `/run` (its lock) and
  `/usr/bin/ufw` (a stub that prints `ufw show added` lines), and `CARSCREEN_HELPER_DRY=1`
  (prints systemctl, btmgmt and ufw calls on stderr). Its main.conf lines follow a marker
  comment; a line it replaced is kept as `#carscreen-was: ` and comes back on revert.
- `browser/`: extension for the Chromium browsers Omarchy offers (Chrome, Chromium, Brave,
  Edge; not Firefox or Zen) that answers `navigator.geolocation` on Google Maps and
  OpenStreetMap with the car's GPS while a fresh fix comes in (the browser's own answer
  otherwise). OpenStreetMap's "Show My Location" follows the car; desktop Google Maps asks
  once per tap and ignores later answers, so it only jumps on a tap; neither shows a heading
  arrow (their arrows need compass events). The page's location calls are logged to
  `~/.local/state/carscreen/browser-location.log`; after editing, reload the extension in
  chrome://extensions and then the page, or the page keeps the old scripts. Chromium may have
  no working location source of its own ("Your precise location could not be determined").
  `tools/browser-location-host.py` is its native messaging host (reads the events socket),
  registered by `scripts/apply-browser-location.sh`; the extension is loaded by hand
  from chrome://extensions (Developer mode, Load unpacked). Its manifest `key` pins the ID
  `effknklbmbfjbpcgmllbmfafhgnigcoe` that the host registration allows; keep them in step.
- The Omarchy bar widget (plus popup), a client of the control socket, has its own repo:
  https://github.com/xymbol/carscreen-plugin. `scripts/apply-plugin.sh` adds it with `omarchy
  plugin add`, or links a checkout given in `CARSCREEN_PLUGIN_DIR`. carscreen and the
  plugin share a version number (the crates' `version` and the plugin's `manifest.json`) and
  are released together. The specs in `libs/` keep their own versions: they version the
  contracts, each reaches 1.0 on its own when it is stable, and a release names the ones it
  speaks (the plugin speaks libs/control).
- `captures/` is gitignored apart from its README. Field logs and reviews stay local.
- Sibling repos (all public, MIT): cartop, gauges, carview, carobd and carscreen-plugin
  under https://github.com/xymbol/.

## Commands

- Build: `cd crates/carplay-sender && CARGO_NET_GIT_FETCH_WITH_CLI=true cargo build` (in
  `bash -ic` when Rust comes from mise). The variable makes cargo fetch through git, which
  matters when the git config rewrites GitHub URLs to SSH.
- Python tools run on `/usr/bin/python3`, the interpreter with the GStreamer bindings.
- Car session: `tools/car-test.sh start <car BT address> [seconds]` (default 600). Then
  `stop`, `logs` and `scan`. Several cars: `start A,B` (the run is with whichever sends its
  Wi-Fi details first). `PAIR_NEW=1` (or `start new`) also lets a car that was not given pair,
  once accepted: carplay-bluetooth prints `pairing device=… code=…` in `bluetooth.out` and
  reads `accept <address>` or `reject <address>` from the run's FIFO `bluetooth.in`.
  - Each run undoes itself on exit, apart from the kept settings below.
  - `stop` waits up to 30 s for the run to clean up; if it prints "still cleaning up", wait
    until `pgrep -f '[c]ar-test.sh start'` is empty before the next `start`.
  - A stop takes about 90 s when the usual Wi-Fi network is out of range (`nmcli` times out
    restoring it). An uplink iPhone that knows the car joins the car's Wi-Fi on its own: turn
    its Wi-Fi off during runs (USB Personal Hotspot keeps working).
  - Two roles, never swapped during a run: the car card (the built-in (PCI) Wi-Fi card,
    detected; `CAR_WIFI` overrides) talks only to the car; the internet stays on whatever else
    is up. `start` never moves the internet, because a mid-run handover cuts off the agent
    driving the test (`UPLINK=` was removed for that reason and now fails). Best: Ethernet, for
    example from a travel router (wired routes win, no second radio). Otherwise, parked and
    before the runs, `tools/car-test.sh uplink` puts a second USB Wi-Fi card (a TP-Link Archer
    T2U Nano, `rtw88_8821au`, works) on the car card's current network through its own profile
    `carscreen-uplink` (a clone; saved networks are tied to the built-in card) and disconnects
    the car card; `tools/car-test.sh uplink off` undoes both. NetworkManager may put the car
    card back on a network between runs; `start` prints a note when it has.
  - With `TRACE=1`, `btmon` keeps running until its timeout (run length plus 60 s).
  - `scan` only finds cars that make themselves visible. Cars that search for phones instead
    (the Toyota) need `bluetoothctl discoverable on`; read their address from
    `bluetoothctl devices` after they connect.
  - Each run serves an empty phonebook (PBAP) and message store (MAP) through its own `obexd`
    (from `bluez-obex`), with folders in `~/.local/state/carscreen/obex/` and its log in
    `obexd.log`. If another `obexd` is already running it is left alone and none is served.
  - Environment switches: `TRACE=1` (btmon), `PCAP=1` (tcpdump on the Wi-Fi card to
    `wifi.pcap`: mDNS, DHCP, ARP, ICMP and TCP opens and closes; one polkit prompt at the
    start), `TAKE_SCREEN=1` (default), `CTRL=1` (default, the CarPlay control invite),
    `CAR_IPV4=1`, `TOUCH=1` (touch from the car through the uinput device `carscreen-touch`,
    mapped to CARPLAY-1), `AUDIO=1` (default, media audio through
    `tools/car-audio.sh`), `TUNNEL=1` (default, the iAP2 tunnel and `disableBluetooth`) and
    `FRAME_TS=1` (default, config flags 0x0116; 0 sends 0x0114), `PHONEBOOK=1` and
    `MESSAGES=1` (default, the empty PBAP and MAP servers), `STAY_AWAKE=1` (default, Omarchy's
    Stay Awake for the run, so the screensaver and lock never cover the car screen; a Stay
    Awake set by hand is left alone). Set one to 0 (or `TAKE_SCREEN=` empty) to test a single
    change.
- Sender options for those switches: `--take-screen`, `--audio-cmd <command>` (raw PCM S16LE
  48 kHz stereo on stdout; no audio stream without it), `--no-tunnel`, `--tunnel-order`
  (default `auth-first`) and `--no-frame-timestamps` (or `CARPLAY_CONFIG_FLAGS_0114=1`).
- `tools/car-test.sh finish` also reverts the kept setting, the Bluetooth class (the car's
  firewall rules last only for a run; `finish` also clears any an older run left). An older
  `/etc/sudoers.d/carscreen-testing` is removed with `scripts/revert-test-sudoers.sh`.
- Logs live in `~/.local/state/carscreen/car-test/<timestamp>/`: `sender.log`,
  `bluetooth.log`, `steps.log`, `bonjour.txt` and `ctrl.log`, plus per-second stats as JSON
  lines: `sender-stats.jsonl` (frames, bytes, write waits, TCP counters; `--stats-file`),
  `capture-stats.jsonl` (effective frame rate, encoded bytes; `CARSCREEN_STATS`) and
  `metrics.jsonl` (Wi-Fi link, CPU, GPU; `tools/car-metrics.py`). `run.json` holds the car,
  commit and settings. `status.json` next to the run folders feeds the bar widget.
- Car bench: `tools/car-bench.sh <car BT address> [label]` runs a session with fixed steps
  (idle, test clip, terminal scroll, browser scroll, theme switch, reconnect), marks them in
  `markers.jsonl` and prints the report. `tools/car-report.py <run dir>...` summarizes and
  compares runs (`--all` for every run); it writes `summary.json` per run.
- Without a car: `CARSCREEN_CAPTURE_SOURCE=test` makes `tools/portal_h264.py` use a moving
  test pattern instead of the portal.

## Conventions

- Specs in `libs/` describe the protocols; change the spec with the code, in the same commit.
  Third-party code is read for behaviour and never copied without credit and a license check:
  carjack (MIT or Apache-2.0) with credit, nothing from catplay (no license) or LIVI (GPL-3.0).
- No Apple key material of any kind (see PLAN.md, Hard rules).
- Facts in `libs/` and NOTES.md come from our own runs and recordings, standards, or
  open-source code whose license allows it; mark guesses as hypotheses.
- The scripts never touch existing Wi-Fi profiles; the car gets its own NetworkManager
  profile, `carscreen-car`.
- App names are one lowercase word (`carscreen`, `cartop`, `gauges`, `carview`, `carobd`).
  They take a capital only where the position needs one: `#` headings, app launchers and
  window titles (the plugin manifest too), and the start of a sentence. The capital is title
  case, first letter only: `Cartop`. "The car screen" is the car's display, not the app.
- Commit titles are 50 characters at most, with no em or en dashes in prose. Trailers read
  `Co-authored-by:`.
- This repo is public. Nothing personal goes in: no real Bluetooth addresses (use the
  `02:…` placeholders listed at the top of NOTES.md), Wi-Fi names, IP or tailnet addresses,
  host or user names, home paths, positions, VINs, or Apple confidential or leaked sources.
  Car reports come in as `carscreen report` output in the "Car report" issue form; raw run
  folders hold the car's address and Wi-Fi name (and, before 2026-12-01, GPS positions) and
  are never posted. Check new tests, fixtures and docs for these before committing.
- Pictures in READMEs: strip all metadata (`magick … -strip`; phone photos carry GPS) and
  check nothing personal shows: no feeds, accounts, desktop or paths.

## Gotchas

- `hyprctl reload`, which every theme switch runs, resets CARPLAY-1 to 1920x1080. The
  theme-set hook puts the size back at once after a theme switch; `car-video.sh` still checks
  every 2 s for other reloads, and the capture restarts by itself after 3 s without frames.
- Omarchy's Hyprland uses a Lua config: set monitors with `hyprctl eval 'hl.monitor({...})'`,
  not `hyprctl keyword`. `hyprctl dispatch` fails too: start an app with `hyprctl eval
  'hl.dispatch(hl.dsp.exec_cmd("<cmd>"))'` and move it to the car screen with
  `hl.dsp.window.move({ workspace = "<id>", follow = false, window = "address:<addr>" })`.
- The ScreenCast portal uses the restore token from `tools/stream_tx.py`. Never script an
  answer to the picker.
- Never edit `tools/car-test.sh` while a run is going: bash reads the script as it runs, and
  the run dies with a syntax error (it still cleans up).
- `pkill -f` patterns match the shell running them. Use bracket patterns, and keep the
  pattern text out of the rest of the command. A "wait until no run, then `car-test.sh
  start`" one-liner never starts: its own command line matches the wait. Start in a separate
  command.
- With `set -o pipefail`, `head`, `grep -m1` or an early `exit` in a pipe kill the script
  with SIGPIPE (141). Use awk, or add `|| true`.
- Peugeot facts (srcvers 320.17.6), all needed:
  - authentication before identification, with a plain `aa00` certificate request;
  - Wi-Fi details through 5702/5703 with no AirPlay address, so the receiver is found by
    Bonjour after the `_carplay-ctrl._tcp` invite;
  - IPv6 link-local with its scope kept;
  - key frames that open on the IDR slice, with SPS and PPS only in the config frame;
  - a `modesChanged` claiming the screen after RECORD, without which the screen stays black.
  Audio (claimed after the screen) and touch (`TOUCH=1`) work. Going to the car's menus and
  back needs `CARPLAY_SCREEN_SUSPEND=1` (with the iAP2 answers). Reversing borrows the screen
  (`backupCamera`); the car shows CarPlay again only after the phone takes the screen back,
  which the sender does when a borrow ends (2026-11-29). Switching the car off borrows the
  screen for `uiNotification` and takes main audio; tapping CarPlay then sends nothing, so the
  picture stays away until the ignition comes back (not tried yet).
  Working switch set: `CARPLAY_SCREEN_SUSPEND=1 CARPLAY_IAP2_ANSWERS=stopped
  CARPLAY_CTRL_IPHONE=1 CARPLAY_EARLY_UPDATES=1 TOUCH=1`, plus `CARPLAY_LOCATION=1
  CARSCREEN_EVENTS=1` for the apps. The tunnel messages it sends (`5000`, `4154`,
  `4157`, `5200`, `5203`) are update subscriptions, not screen requests.
- Toyota facts (TAS600 Brazil, srcvers 320.17.8), see NOTES.md "Toyota Corolla Cross":
  - it searches for phones instead of being discoverable: make the computer discoverable and
    read the car's address from `bluetoothctl devices` once it has connected;
  - it hangs on "Loading content..." without a phonebook server (`PHONEBOOK=1`);
  - it answers `5702` only after `4e0b`, `4e0a` and `4e0d`: `CARPLAY_EARLY_UPDATES=1`;
  - after a failed attempt it opens iAP2 again only when the computer is reconnected from the
    car;
  - with `CARPLAY_CTRL_IPHONE=1` it invites the computer, opens the iAP2 tunnel and keeps the
    session (no 60 s drop), but only right after its first-time CarPlay dialog: delete the
    computer in the car and pair again before each test. Without the dialog it answers `5702`
    at once, never invites, and drops Bluetooth every 60 s (NOTES.md "Toyota Corolla
    Cross");
  - it trusts the computer and joins it over Bluetooth on its own at start-up, before it is
    ready;
  - after a fresh pairing, `CARPLAY_IAP2_ANSWERS=stopped CARPLAY_SCREEN_SUSPEND=1` gives
    sound, the volume knob and switching to the car's menus and back (2026-11-25). Without
    the answers there is no sound, and suspend made it drop the phone.
- Field switches for the Bluetooth and tunnel experiments: `CARPLAY_EARLY_UPDATES=1` (also
  sends `4e0c` and `4e0e`, a UUID and the computer's Bluetooth address, when accepted),
  `CARPLAY_LINK_KEEPALIVE=<seconds>` (bare acknowledgements after sync),
  `CARPLAY_DISABLE_BT_AFTER=<seconds>` (when `disableBluetooth` goes out after RECORD without a
  finished tunnel exchange; default 15, 0 at once), `CARPLAY_DISABLE_BT_LOWER=1` (its address
  in lower case) and
  `CARPLAY_CTRL_NAME=<name>`, `CARPLAY_CTRL_SRCVERS=<version>` and `CARPLAY_CTRL_DEVICE_INFO=0`
  (the control advert's instance name and `srcvers`, default `iPhone` and `566.25.21`, and
  dropping the `_device-info._tcp` advert), `INVITE_WAIT=<seconds>` (default 15, how long
  `car-test.sh` waits for the invite before connecting anyway) and
  `CARPLAY_DEVICE_HEADERS=1` (`X-Apple-Device-ID` and `X-Apple-Client-Name` on every control
  request, libs/session "RTSP framing"), `CARPLAY_CTRL_IPHONE=1` (the control adverts as the
  invited iPhone sent them: `id` first in lower case, `srcvers=1005.13.1`, model `V53AP`;
  `CARPLAY_CTRL_MODEL=` sets the model alone), `CARPLAY_CTRL_REANNOUNCE=<seconds>` (withdraw and
  republish the control adverts at that interval for the first minute),
  `CARPLAY_SCREEN_SUSPEND=1` (as a real iPhone does with the Peugeot: when the car takes the
  screen, `modesChanged`, close the screen stream and TEARDOWN it; on `requestUI`, a new SETUP
  and stream; libs/session "Answering changeModes"), `CARPLAY_MODES_NOTIFY=1` (after an
  accepted `changeModes` from the car, send a `modesChanged` with the current modes; off by
  default, against `libs/session`),
  `CARPLAY_IAP2_ANSWERS=stopped|playing` (over the tunnel: the device updates and answers to
  the car's subscriptions, now playing included, libs/bluetooth "After the tunnel exchange") and
  `CARPLAY_TUNNEL_DETECT=0` (on by default: the sender sends the detect sequence itself when
  the car has sent no `iAPSendMessage` 3 s into the session), `CARPLAY_LOCATION=1` (ask the
  car for its GPS over the tunnel, libs/bluetooth "Location over the tunnel").
- Apps: `CARSCREEN_EVENTS=1` (or the sender's `--events-socket <path>`) serves session, night
  mode, location, vehicle speed and link events on `$XDG_RUNTIME_DIR/carscreen/events.sock`,
  one JSON object per line (libs/events). Off by default; `cartop`
  (https://github.com/xymbol/cartop, TUI) and `gauges` (https://github.com/xymbol/gauges, Qt
  instruments) read it. Gauges also reads `engine` events from an
  OBD source on `$XDG_RUNTIME_DIR/carscreen/obd.sock` (format in its README, provisional).
  Anything every app would otherwise have to work out (stale data, held car speed) belongs in
  the sender and libs/events, not in the apps: after 3 s without a
  `location`, `vehicle` or `link` sample the sender sends one `"stale": true` event with speeds
  and fps at 0, and car speed reads 0 in `P` (the car repeats its last measured sample once
  it stops measuring).
  Watch it with `socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/carscreen/events.sock`.
- Night sync: `tools/night-sync.sh`, run by the daemon while its night sync setting is on
  (default), switches to the night or day theme (default Tokyo Night and Flexoki Light) on
  the socket's `night_mode` and puts the usual theme back when the session ends, or when it is
  stopped. A theme picked by hand mid-session wins. Log:
  `~/.local/state/carscreen/night-sync.log`. `NIGHT_SYNC_DRY=1 THEME_NAME_FILE=<file>` tests
  it without touching the real theme. One copy runs at a time (`night-sync.lock`), stopping a
  copy never restores the theme (only the session's end, or a start with no socket), and a
  listener left behind by a hard kill exits on its next line. Without those, copies started
  by every bar and stopped by each theme switch's shell reload flipped the theme every second
  (2026-11-29).
- `carscreen.service` runs `scripts/apply-theme-hook.sh` as it starts, which links
  `scripts/hooks/theme-set` into Omarchy's theme-set hooks
  (`~/.config/omarchy/hooks/theme-set.d/50-carscreen`): after any theme switch it puts
  CARPLAY-1 back at the car's size within about a second, from the size
  `apply-headless.sh` saves in `~/.local/state/carscreen/headless`. `revert-theme-hook.sh`
  removes it as the service stops.
- CARPLAY-1 is placed centered above the built-in panel by `scripts/apply-headless.sh`, at scale
  1 by default. `SCALE=1.25` (Peugeot) or `1.6` (Toyota) makes everything bigger; the car still
  gets its full pixel size, and touch follows the scale.
- Choosing Bluetooth audio on the car takes the screen back from CarPlay, and tapping CarPlay
  afterwards sends the sender nothing. Picture and sound together need audio inside the
  session.
- Making a capture at the car screen's size without a car: `scripts/apply-headless.sh
  1060x480 30` creates CARPLAY-1 (its own workspace, usually 11); start the app with `hyprctl
  eval 'hl.dispatch(hl.dsp.exec_cmd("…"))'`, move it there with `hl.dsp.window.move({
  workspace = "<id>", follow = false, window = "address:<addr>" })`, wait, `grim -o
  CARPLAY-1 out.png`, then `scripts/revert-headless.sh`. For the bar widget's popup, run
  `tools/control-stub.py --auto --given '…'`, switch to an empty workspace, `omarchy-shell
  shell toggle io.github.xymbol.carscreen`, `grim -o eDP-1`, crop, toggle it closed and
  switch back.
