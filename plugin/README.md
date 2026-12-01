# Carscreen (Omarchy shell plugin)

Bar widget and popup for using a car's CarPlay screen as a second monitor. It is a client of
the carscreen daemon's control socket, `$XDG_RUNTIME_DIR/carscreen/control.sock`
(libs/control/SPEC.md): it reads the daemon's state and sends its commands. The widget is
optional: carscreen works without it (the `carscreen` command, auto-connect).

With no daemon the widget is dimmed and looks for it every 3 s. It also tells the two cases
apart through systemd: carscreen not installed (no `carscreen.service`; the popup says what
carscreen is and opens the project page), or installed but not running (the popup offers to
start it).

The popup has the "connect to my cars" switch, the session (disconnect, and taking the screen
back while the car uses it), the known cars (click one to connect, the bin forgets it after a
second click), "Pair a car" with the code to compare, and where the internet comes from.

| State | Icon | Glyph |
| --- | --- | --- |
| not installed, not running, or no car with the switch off | 󰸜 | md-car_off, dimmed |
| waiting, car found, connecting, the car is using its screen | 󰄋 | md-car |
| on the car screen | 󰄍 | md-car_connected |
| error | 󰸜 | md-car_off, urgent color |

Icons are generic car glyphs from the Nerd Font's Material Design Icons; Apple's CarPlay logo
is not used. Strings are in `i18n/en.json`.

## Working on it without a car

The daemon is `crates/carscreen-daemon` (`scripts/apply-daemon.sh` installs it).
`tools/control-stub.py --auto` stands in for it and plays the car's side: pairing
finds "Demo car", connecting brings the picture up after 3 s. Give it cars to start with:

```sh
tools/control-stub.py --auto --given '{"auto_connect": true, "cars": [{"id": "c1", "name": "Peugeot"}]}'
```

## Install (development)

```sh
ln -sfn "$PWD/plugin" ~/.config/omarchy/plugins/io.github.xymbol.carscreen
omarchy plugin validate plugin
omarchy bar put io.github.xymbol.carscreen --section right
```

`omarchy restart shell` picks up edits to Panel.qml. Remove with `omarchy plugin disable
io.github.xymbol.carscreen` and deleting the link.
