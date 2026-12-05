# Carscreen

![A browser and btop from an Omarchy laptop on the screen of a 2025 Peugeot 208](docs/car-screen.jpg)

Use a car's screen as a second monitor for an Omarchy system, over wireless CarPlay (Android
Auto later). The computer connects to the car as a phone would, over Bluetooth and Wi-Fi, and
the car shows whatever Hyprland puts on a virtual output. The output takes the size the car
reports. It has been tried in two cars so far (see "Tested vehicles"); other cars may differ.

![What the car receives: gauges and a YouTube video side by side, at 1060x480](docs/car-screen-capture.png)

In progress: it works in two cars, and testers are welcome (TESTING.md). Reports from other
cars and laptops help most; CONTRIBUTING.md says how to send one.

## How it works

1. **Bluetooth.** The computer shows up to the car as a phone with CarPlay. After pairing, the
   car and the computer run iAP2, Apple's accessory protocol, over Bluetooth: the computer
   asks for the car's certificate and a signature, without verifying either, and the car hands
   over its Wi-Fi name and password.
2. **Wi-Fi.** The computer joins the car's Wi-Fi network for the session and goes back to its
   usual network after. Internet, if needed, comes from a second link (Ethernet, a USB tether
   or a second adapter).
3. **AirPlay session.** The car invites the computer over Wi-Fi. They pair, switch to an
   encrypted connection, and agree on a screen stream at the size the car reports.
4. **Screen.** Hyprland gets a virtual output, CARPLAY-1, at the car's size. Its picture is
   captured through the ScreenCast portal, encoded as H.264 on the GPU, and sent to the car.
   The computer then tells the car it owns the screen, and the car switches to CarPlay.
5. **Stop.** The computer ends the session, and the car goes back to its own screen. The
   computer goes back to its usual network. The car's Wi-Fi profile (`carscreen-car`) stays
   for next time, as do the phone Bluetooth class and the firewall rule for the car's network.

## Why wired is not supported yet

Over a cable, the car is the USB host and the phone is a USB device. A phone's USB port can
take either role; the USB controllers in laptops and desktops almost always run as host only
under Linux, even on USB-C ports that could switch roles in hardware. So a computer cannot
appear to the car as an iPhone on a cable.

The way around it is a small board that can act as a USB device, such as a Raspberry Pi Zero
2 W, plugged into the car and linked to the computer. Some cars may also ask the phone to
swap roles partway through and become the host, which the board would need to handle too.
Wired Android Auto has the same host and device split, without the swap: the car switches the
phone into Android Open Accessory mode and the phone stays the USB device, so the same board
would cover it.

A wireless CarPlay adapter, the kind sold to add wireless CarPlay to a wired-only car, is
that board off the shelf. It acts as the iPhone on the car's cable and as a wireless CarPlay
car toward the phone, so carscreen should connect to it like any other car. This is untested.

## Status

| Piece | State | Notes |
| --- | --- | --- |
| Virtual car screen (Hyprland headless output) | works | |
| Screen capture and H.264 encode | works | ScreenCast portal, VA-API |
| Bluetooth identity and iAP2 exchange | works | how a car hands over its Wi-Fi |
| Joining the car's Wi-Fi | works | built-in card; internet from USB tether, Ethernet or a second adapter |
| AirPlay session and screen stream | works | pairing, encrypted setup |
| Touch from the car | works | on by default under the daemon |
| Audio | works | inside CarPlay, together with the picture |
| Daemon, `carscreen` command and bar widget | not tried in a car yet | auto-connect, several cars, pairing from the widget |

See PROGRESS.md for where things stand and what is next.

## Tested vehicles

| Vehicle | Year | CarPlay | Screen | Works | Not yet |
| --- | --- | --- | --- | --- | --- |
| Peugeot 208 GT (Argentina market) | 2025 | wireless | 1060x480 | picture, sound, touch, menus and back, reversing camera | ignition off and on |
| Toyota Corolla Cross (Brazil market, TAS600 head unit) | 2024 | wireless | 1280x720 | picture, sound, touch, menus and back, after a fresh pairing | sound on reconnects, reversing camera not tried |

## Try it

Build and install the `carscreen` package, add the bar widget, then click the car icon on the
bar and turn carscreen on:

```sh
git clone https://github.com/xymbol/carscreen
cd carscreen/pkgbuild && makepkg -si
omarchy plugin add https://github.com/xymbol/carscreen-plugin --enable
```

makepkg builds from the tagged release, checked against the checksum in the PKGBUILD; nothing
else from the clone is installed. The AUR is temporarily closed to new accounts; the package
goes there once it reopens, and then installs with `yay -S carscreen`.

`carscreen-check` says whether this computer is ready (the widget shows the same). Without the
widget, `systemctl --user enable --now carscreen.service` turns it on and the `carscreen`
command connects and pairs cars. The first car session restarts Bluetooth once, to present
the computer as a phone; connected devices drop for a moment. TESTING.md walks a tester
through the first drive.

To remove it, turn carscreen off in the widget (or `systemctl --user disable --now
carscreen.service`), then `sudo pacman -R carscreen`, which puts Bluetooth and the firewall
back. The `carscreen-car` Wi-Fi profile and the logs and known cars in
`~/.local/state/carscreen` stay.

From a checkout, for development: `./install.sh --check`, then `./install.sh`, which builds
carscreen and puts the widget on the bar; `./uninstall.sh` undoes it. Run `./uninstall.sh`
before moving from a checkout install to the package.

In a car without the daemon: `tools/car-test.sh start <car Bluetooth address>`.

## Layout

| Path | What |
| --- | --- |
| `libs/` | specifications and test vectors: `iap2`, `airplay`, `session`, `bluetooth`, `events`, `control` |
| `crates/` | the Rust implementation of `libs/`: `iap2`, `airplay`, `carplay-bluetooth`, `carplay-sender`, `carscreen-daemon` |
| `tools/` | car test, capture, latency and touch tools (Python and shell) |
| `browser/` | Chromium extension that gives map pages the car's GPS position |
| `scripts/` | `apply-*.sh` / `revert-*.sh` for every system change, plus spec-side reference tools |
| `captures/` | local recordings, never committed |

## How it is built

The specs in `libs/` hold the behaviour and test vectors, learned from other implementations
(read, not copied) and recordings; `crates/` implements them. Each crate passes its spec's
test vectors, and the session is checked live in real cars.

## Credit

- **carjack** (cfraz89/carjack, MIT or Apache-2.0): its documentation, iAP2 code and recorded
  bytes informed `libs/iap2`, `libs/bluetooth`, `libs/session` and the CarPlay control invite,
  and several test vectors come from its tests. Parts may be brought in directly, with credit
  and its license notice (THIRD_PARTY.md).
- **catplay** (cfraz89/catplay): no license. Read for reference only, not copied.
- **LIVI** (f-io/LIVI, GPL-3.0): read for reference only, not copied.
- Standards: HomeKit Accessory Protocol (pairing, TLV8), RFC 5869, RFC 8439, H.264 and ISO
  14496-15, USB HID 1.11.

No Apple key material is used anywhere. The phone side of the iAP2 exchange only asks for the
car's certificate and signature; carscreen verifies neither. The AirPlay session skips Apple's
MFi authentication and uses HomeKit-style pairing (pair-setup and pair-verify) with a key pair
the computer makes itself.

## Contributing

Car reports, builds, tests and the rules contributors follow: CONTRIBUTING.md.

## License

MIT, see LICENSE.

## Trademarks

CarPlay, AirPlay and iPhone are trademarks of Apple Inc. carscreen is an independent project,
not affiliated with or endorsed by Apple.
