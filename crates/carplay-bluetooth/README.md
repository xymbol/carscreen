# carplay-bluetooth

The Bluetooth side of a phone-side CarPlay sender. The laptop presents itself to a car as a
CarPlay phone, accepts the car's iAP2 connection over RFCOMM, and runs the iAP2 exchange
(identification, authentication, CarPlay start) until the car hands over its Wi-Fi network
and AirPlay address. Joining that network and the AirPlay session are `libs/session`.

- `link`: the iAP2 link layer without I/O. It answers the detect sequence and the car's SYN
  (echoing its parameters), and handles sequence numbers, acknowledgements (piggybacked or
  bare, within the cumulative ack timeout), retransmission and `max_outstanding`.
- `exchange`: the control session state machine, libs/bluetooth steps 3 to 7, in either
  order: `auth-first` (authentication, identification, CarPlay start) or
  `identification-first`. It produces `WifiDetails` or stops, for example on an empty
  signature.
- `order`: the two orders and the per-car policy: the forced order if any, else the other
  order after the car ignored the first control message, else the order that last reached
  the Wi-Fi details with this car, else `auth-first`.
- `run_link`: both over any `AsyncRead + AsyncWrite` stream. It reports a link that gave up
  on the first control message separately, so the caller can switch orders.
- `cars`: which devices car mode serves, without BlueZ: the chosen cars, the one new
  pairing waiting for the user (60 s answer timeout), one iAP2 link at a time, the car the
  run belongs to once it sent its Wi-Fi details, each car's reconnect prompt timing, the
  control lines and the stdout lines.
- `control`: control lines from a FIFO (opened read and write, so writers can come and go)
  or stdin.
- `bluez`: the iAP2 profile with its SDP record, the CarPlay UUID profile, the adapter's
  alias, pairable and discoverable settings (saved and restored), a pairing agent whose
  requests the main loop answers through `cars` (chosen cars at once, new devices once the
  user accepts), and optional phone-side pairing.

Built on `crates/iap2` for every byte format.

## Clean room

Written clean room from `libs/bluetooth/SPEC.md`, `libs/bluetooth/replay.yaml`,
`libs/iap2/SPEC.md`, `libs/iap2/tests.yaml`, `libs/iap2/README.md` and the clean-room crates
in `crates/`. No other iAP2 or CarPlay implementation was read, and no iAP2 or CarPlay crate
is used.

## Tests

```sh
cd crates/carplay-bluetooth
cargo test
```

`tests/replay.rs` loads `../../libs/bluetooth/replay.yaml` and plays each scenario as the
head unit over an in-memory stream, forcing the scenario's `order`: detect, the SYN, then
every `send` step as a control
message in link packets with correct sequence and acknowledgement numbers. It checks each
`expect` step against the next control message the phone sends, checks the phone
acknowledges within the cumulative ack timeout and keeps its sequence numbers, checks the
reported Wi-Fi details, and checks the phone sends nothing more for one second after the
last step. It also checks every packet is logged and the passphrase never is. It runs on
tokio's paused clock, so it takes milliseconds. Unit tests cover the link timers, the
exchange edge cases in both orders, the order policy (switching after an unacknowledged
first message, remembering after success), a head unit that ignores the first message,
the details file, the SDP record, the decisions in `cars` and the control FIFO.

## CLI

```sh
carplay-bluetooth --print-sdp-record [--channel N]
carplay-bluetooth run [--car AA:BB:CC:DD:EE:FF ...] [--accept-new] [--control FIFO]
    [--adapter hci0] [--name NAME] [--order auth-first|identification-first] [--pair]
    [--state-dir DIR]
```

`--print-sdp-record` prints the iAP2 SDP record as BlueZ XML. It does not talk to D-Bus.

`run` is car mode. It registers the profiles and a default pairing agent, sets the adapter's
alias (the hostname unless `--name`), makes it pairable and discoverable with no timeout,
accepts pairing and RFCOMM only from the chosen cars (`--car`, repeatable) and the devices
the user accepts, and prints a `wifi ...` line on stdout when a car sends its details. One
iAP2 link is up at a time; once a car has sent its details the run is its own, and other
cars are refused. With no `--car`, `--accept-new` is required. Ctrl-C or SIGTERM unregisters
everything and restores the adapter's previous alias, pairable and discoverable settings.
Logs go to stderr (`RUST_LOG` to tune); every iAP2 link packet is logged at info level
(direction, flags, seq, ack, session, and message and parameter ids on the control session),
never parameter data.

- `--pair`: once the profiles are registered and the adapter is discoverable, the laptop
  looks for the chosen cars that are not paired yet, pairs whichever shows up (the agent
  confirms only chosen cars) and trusts it, instead of waiting for the cars to pair. Put
  the car in its "add a phone" mode first.
- `--accept-new`: starts with new pairing on (`new on` turns it on later). A device that
  is not a chosen car may then ask to pair: the run prints a `pairing` line and waits up to
  60 s for `accept <address>` or `reject <address>`. Only one new pairing at a time. An
  accepted device is trusted and served as a chosen car for the rest of the run.
- `--control`: a FIFO to read control lines from: `new on`, `new off`,
  `accept <address>`, `reject <address>`. Without it they come from stdin, and an end of
  file there changes nothing. Unknown lines are logged and ignored.
- `--order`: forces the message order. Without it, the order remembered for this car is
  used, else `auth-first`; when the car never acknowledges the first control message, the
  car's next iAP2 attempt uses the other order; when an exchange reaches the Wi-Fi details,
  its order is remembered for the car in `orders.json` in the state directory.
- `--state-dir`: default `$XDG_STATE_HOME/carscreen/bluetooth`, else
  `~/.local/state/carscreen/bluetooth`.

The `wifi` line looks like

```
wifi ssid="CarWiFi-1234" details="/home/me/.local/state/carscreen/bluetooth/wifi-details.json" channel=149 ipv6=fe80::1234:56ff:fe78:9abc port=7000 homekit_id=6f1e2d3c-... car=AA:BB:CC:DD:EE:FF
```

and the new pairing lines (names quoted and escaped like the SSID, addresses in upper case)

```
pairing device=00:11:22:33:44:55 code=123456 name="Toyota"
paired device=00:11:22:33:44:55 name="Toyota"
pairing-failed device=00:11:22:33:44:55 reason=rejected
```

`code=` is empty for a pairing with nothing to compare; `reason` is `rejected`, `timeout`,
`cancelled` (`new off` while waiting) or `failed` (no bond within 30 s of the answer).

The passphrase is not on it and never in the logs. `details` is a file readable only by
the user (0600), rewritten on each report, holding the details as JSON: `ssid`,
`passphrase`, `channel`, `ipv6`, `port` (7000 when the car names none) and `homekit_id`,
null where the car gave none.

**`run` changes the Bluetooth adapter's state and pairs with a car. Do not run it without the
owner's go-ahead.** The Class of Device is a separate system setting,
`scripts/apply-bluetooth.sh`.
