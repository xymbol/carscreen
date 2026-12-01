# carscreen-daemon

carscreen's daemon, a systemd user service: it serves the control socket
(`libs/control/SPEC.md`) that the bar plugin and apps use, and runs the car sessions behind
it. Protocol neutral; the CarPlay work stays in `carplay-bluetooth` and `carplay-sender`.

## First version: sessions through car-test.sh

A session is one `tools/car-test.sh start <address>` run. The daemon follows it through the
`status.json` that car-test.sh writes, carplay-bluetooth's lines in the run folder's
`bluetooth.out` (pairings, and which car sent its Wi-Fi details) and the sender's log (the car
borrowing its screen and giving it back), and stops it with the same SIGINT as
`car-test.sh stop`. The features become car-test.sh's switches (`AUDIO`, `TOUCH`,
`CARPLAY_LOCATION`, `CARSCREEN_EVENTS`), plus each car's own switches from `daemon.json`
(new cars get the set that works on the Peugeot and the Toyota). Runs get `NO_UPLINK=1` (the
car needs no internet) and `STAY_AWAKE=0` (the daemon keeps the computer awake itself, only
while a session is under way).

- **Auto-connect** keeps one run waiting for all the cars (`start A,B`); the session stays
  `off` until a car hands over its Wi-Fi, and is then with that car. The run gets the most
  recently seen car's switches.
- **Pairing** (`pair_start`) turns on new pairing in the waiting run, or starts a run for a
  new car alone (`start new`), by writing `new on` to the run's control FIFO `bluetooth.in`
  (libs/bluetooth "Several cars and new pairings"). The car's code comes back from
  `bluetooth.out`, and the answer goes out as `accept <address>` or `reject <address>`. The
  same run then goes on with the new car, auto-connect or not, for 2 minutes, as some cars
  offer CarPlay only right after a first pairing.
- **Disconnect** leaves the car alone until its Bluetooth link drops (`bluetoothctl info`,
  every 10 s) or auto-connect is turned off and on.
- **Night sync** runs `tools/night-sync.sh` with the day and night themes while the feature is
  on.
- **Uplink**: the default route, leaving out the car card while it is on `carscreen-car`.
- **Cars** are kept in `~/.local/state/carscreen/daemon.json` with settings and themes. Cars
  `carplay-bluetooth` has reached the Wi-Fi details with (`bluetooth/orders.json`) are added at
  start, named after their Bluetooth alias.

Not yet: `take_screen` answers `failed`; taking the screen back on demand needs a way to ask
`carplay-sender`. Location is asked of the car whenever its setting is not `off`, since a run
cannot start it later.

## The carscreen command

`carscreen` talks to the daemon from a terminal, as the widget does: `status` (the default),
`watch`, `connect [car]`, `disconnect`, `take-screen`, `auto [on|off]`, `pair` (shows the
code and asks to accept it; Ctrl-C cancels), `cars`, `rename`, `forget`, `set <feature>
<value>` and `themes <day> <night>`. Cars go by name, the start of a name, or id. `status
--json` and `watch --json` give the daemon's state as is. Exit codes: 0 done, 1 refused or
failed, 2 the daemon cannot be reached. `scripts/apply-daemon.sh` links it into
`~/.local/bin`.

`carscreen report [run folder] [--json]` summarizes a car-test.sh run (default the newest in
`~/.local/state/carscreen/car-test/`) for testers to paste into a public issue: carscreen
version, this laptop and its car Wi-Fi card, the head unit's model, srcvers and screen, the
session's milestones with times, performance medians, and up to 10 warnings. It needs no
daemon. It prints only values it computes or checks against a pattern; warning lines go
through a scrubber (`src/report.rs`) that replaces addresses, network names, UUIDs, paths,
NMEA, long hex and numbers, and quoted text. The folder it read goes to stderr.
`tests/report.rs` runs it on `tests/fixtures/report-run/`, which is full of planted fake
secrets, and fails if any comes out.

## Run

```sh
cargo build --release
target/release/carscreen-daemon                  # the real thing, on the default socket
target/release/carscreen-daemon --simulate       # no car: `daemon` steps as JSON on stdin
../../scripts/apply-daemon.sh                    # install as carscreen.service (revert-daemon.sh)
journalctl --user -u carscreen -f
```

## Tests

```sh
cargo test                                                     # units, fake sessions, the command
../../tools/control-test.py --server "target/debug/carscreen-daemon --simulate"
```

`tests/fake_session.rs` runs the real backend against `tests/fake-repo/tools/car-test.sh`,
which writes car-test.sh's steps and sender log lines at its own pace, in a temporary HOME:
connect, borrow and back, disconnect, a failed run, auto-connect waiting and connecting,
auto-connect turned off, waiting for two cars, and pairing a new car (alone, and in a waiting
run, cancelled).
