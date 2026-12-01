# Plan: carscreen

What carscreen is for, what exists, where it is going, and the rules every contributor
follows. PROGRESS.md says where things stand day to day; NOTES.md holds the evidence.

## Goal

A car's CarPlay screen becomes a second Hyprland monitor for an Omarchy laptop, with touch
from the car screen. First uses:

- a terminal;
- a browser;
- a video, with sound;
- music, with sound.

## What exists

- **The daemon** (`crates/carscreen-daemon`), a systemd user service, owns the sessions and
  pairing. It remembers each paired car, starts a session when any of them connects over
  Bluetooth while "connect to my cars" is on, and pairs a new car like a phone: the laptop
  becomes discoverable, the driver adds a phone on the car, and the code is compared and
  accepted on the laptop. It serves the control socket (libs/control).
- **The `carscreen` command**, a client of that socket: status, connect, pair, watch and the
  rest.
- **The Omarchy bar widget**
  ([carscreen-plugin](https://github.com/xymbol/carscreen-plugin)), optional, another client
  of the socket: state, the switch, known cars, "Pair a car", and where the internet comes
  from.
- **`./install.sh`** checks the computer, installs what is missing, applies the system
  settings through the `scripts/apply-*.sh` pairs, and adds a small root helper with a polkit
  rule, so sessions set the Bluetooth class and the car's firewall rule without a password.
  `./uninstall.sh` undoes it.
- **The events socket** (libs/events) gives companion apps the session, night mode, location,
  vehicle speed and link (see "Apps").
- **The browser extension** (`browser/`) gives map pages the car's GPS position.

## Apps

Companion apps live in their own repos and run on the car screen. None of them speaks CarPlay:
they read carscreen's events socket (libs/events), and gauges and cartop also read the engine
data that carobd publishes on its own socket (`$XDG_RUNTIME_DIR/carscreen/obd.sock`).

- [cartop](https://github.com/xymbol/cartop): a terminal dashboard in the style of btop. Speed,
  the car's GPS, the trip, engine data, the video link and the laptop.
- [gauges](https://github.com/xymbol/gauges): a Qt instrument cluster. Speed, rpm,
  temperatures, fuel, a 0 to 100 km/h timer, a G-meter and more, laid out by what the car
  reports.
- [carview](https://github.com/xymbol/carview): a Qt Quick 3D view of the car from behind on
  the road, with the path driven so far, speed, gear and heading. Day and night follow the car.
- [carobd](https://github.com/xymbol/carobd): reads engine data from an ELM327-compatible
  OBD-II adapter (Bluetooth, USB or Wi-Fi) and publishes it as `engine` events for gauges and
  cartop. It has a simulator for testing at a desk.

## Architecture

1. **Bluetooth and iAP2.** The laptop pairs as a phone and runs iAP2 with the car; the car
   hands over its Wi-Fi name and password (libs/bluetooth, libs/iap2).
2. **The car's Wi-Fi.** The built-in card leaves its usual network for the car's, through its
   own profile, and goes back after. The car's network carries CarPlay only.
3. **Control invite.** The laptop advertises itself on the car's network, and the car invites
   it (libs/session "Before the session").
4. **AirPlay session.** Pairing, an encrypted session, the screen stream from CARPLAY-1 (a
   Hyprland headless output at the car's size, captured through the ScreenCast portal and
   encoded as H.264), media audio, touch, and the iAP2 tunnel (libs/session, libs/airplay).

Internet comes from a separate uplink (Ethernet, a phone over USB, or a second Wi-Fi card),
never from the car link. Product code is protocol neutral; each protocol has its own crates.

## Scope and limits

- Wireless CarPlay only.
- Two cars tested: a 2025 Peugeot 208 GT and a 2024 Toyota Corolla Cross (TAS600). The Toyota
  works only right after a fresh pairing.
- One laptop Wi-Fi card tested in a car: a MediaTek MT7925.
- The daemon runs each session as a `tools/car-test.sh` run for now.

## Direction

1. **0.1 with outside testers** on other cars and laptops: they paste `carscreen report`
   into the "Car report" issue form (TESTING.md, CONTRIBUTING.md).
2. **Packaging**: an Arch package for the backend (daemon, sender, scripts). The bar widget
   already has its own repo, carscreen-plugin, for plugins.omarchy.org.
3. **Compatibility reports.** Today a tester runs `carscreen report` and files it by hand.
   Later the daemon keeps a profile per known car (pairing, what worked, what failed, bench
   numbers). Never during a session: when the laptop is online, the widget offers to share a
   car's report, shows the exact data, and queues the upload until it succeeds. Reports carry
   no identifiers (no VIN, MAC addresses, network name or passphrase, head unit serial or
   certificate, receiver id, location); the user adds make, model and year. A small service
   collects them, to publish which cars work and to reproduce bugs, which needs an optional
   log bundle with identifiers removed.
4. **Android Auto** as a second protocol beside CarPlay. Not a global switch: each car records
   which protocols it offers (seen at pairing), the daemon uses the one it offers, and a
   preference picks when a car offers both, with a per-car override. Capture, encode, the
   headless output and the Wi-Fi switch are shared. The phone certificate is the open question
   (NOTES.md "Android Auto").
5. **Wired cars**, later, through a small USB device board between the car and the laptop
   (README.md "Why wired is not supported yet").

## How the work is done

- **Specs.** `libs/` holds the protocols' behaviour and test vectors, changed with the code in
  the same commit.
- **Licenses.** Other projects are read for behaviour. carjack (MIT or Apache-2.0) parts may
  be brought in with credit; nothing is copied from catplay (no license) or LIVI (GPL-3.0).
- **Standalone.** The product depends on no other CarPlay project; THIRD_PARTY.md lists what
  came from carjack.
- **Evidence.** Every claim that something works comes with a log, a decoded capture, a
  screenshot or a passing test. Hypotheses are labelled.
- **Rust** for the product, Python for tools.

## Hard rules

1. No Apple key material: no MFi identities, certificates, keys or binaries from firmware or
   apps.
2. Every system change (BlueZ, PipeWire or WirePlumber, networking, Hyprland config, udev,
   kernel modules) goes through `scripts/apply-*.sh` with a matching `scripts/revert-*.sh`
   that backs up first.
3. Ask the user before sudo, package installs, or anything that affects networking beyond the
   scripts. The car's Wi-Fi gets its own connection profile; never edit or delete the user's
   own network profiles, and restore the usual connection afterwards.
4. Never claim something works without evidence.
5. Don't open upstream issues or PRs on third-party projects without asking the maintainers
   of this one.
6. No em or en dashes in prose.

`captures/` stays out of every remote: recordings hold device identifiers.
