# Testing carscreen in your car

Thanks for trying carscreen. It makes an Omarchy laptop pose as an iPhone, so a car with
wireless CarPlay shows a second monitor from the laptop on its screen. Version 0.1 has worked
in two cars so far (README.md, "Tested vehicles"); yours is what we want to learn about.

## What you need

- Omarchy on a laptop with Bluetooth and a Wi-Fi card that does 5 GHz. Only a MediaTek MT7925
  has been tried in a car so far; others may work, and that is worth knowing too.
- A car with **wireless** CarPlay (wired-only cars are not supported yet).
- Optional: internet during the drive needs a second link (the phone over USB with Personal
  Hotspot, Ethernet, or a second Wi-Fi card), since the built-in card talks to the car. With
  a phone that knows the car, turn its Wi-Fi off, or it joins the car's network on its own.

## Install

```sh
git clone https://github.com/xymbol/carscreen
cd carscreen/pkgbuild && makepkg -si   # builds the release; asks for your sudo password
omarchy plugin add https://github.com/xymbol/carscreen-plugin --enable
carscreen-check          # what is missing, changes nothing
```

Then click the car icon on the bar and turn carscreen on. The first car session restarts
Bluetooth once (headphones drop for a moment). README.md "Try it" says how to remove it.

## In the car

1. Parked, car on, laptop open. In the car's Bluetooth or CarPlay settings, delete any old
   pairing with this laptop.
2. Click the car icon on the laptop's bar, then **Pair a car**. Start adding a phone in the
   car and pick the laptop by its name. Compare the code on both screens and press
   **Accept**.
3. The car may ask whether to use CarPlay: say yes. The first time, the laptop asks which
   screen to share: pick **CARPLAY-1**.
4. The car screen shows a workspace of the laptop. Move a window there (a terminal, a browser,
   a video) with the usual Omarchy keys.

After that, **Connect** in the widget, or the "connect to my cars" switch, starts it next time.
The same from a terminal: `carscreen` (status), `carscreen pair`, `carscreen connect`,
`carscreen watch`.

## What we want to learn

Answer each with yes, no, partly or not tried. "Not tried" is a fine answer.

1. **Pairing**: the code showed on both screens, and accepting it paired the car.
2. **Picture**: the car screen showed the laptop's workspace.
3. **Touch**: tapping and dragging on the car screen moved the pointer and clicked.
4. **Sound**: a video on the laptop played its sound through the car.
5. **Car menus**: you went to the car's own menus and back to CarPlay, and the picture came
   back.
6. **Reversing camera**: reverse gear showed the camera, then CarPlay came back.
7. **Off and on**: you switched the car off and on again, and the session came back.
8. **Auto-connect**: next time, the car connected without pairing again.
9. **Night mode**: the laptop's theme followed the car's night mode (dusk, or a garage).
10. **GPS and speed**: the companion apps (cartop, gauges, carview; PLAN.md "Apps") showed
    the car's position and speed.
11. **A 30-minute drive**: the session held for half an hour of driving.

Some cars only work right after a fresh pairing: if a reconnect fails, delete the pairing in
the car and pair again, and say so in the report.

Also tell us:

- the car's make, model, year and market (the country it was sold for);
- the head unit's software version, if the car shows one in its settings;
- the laptop model and its Wi-Fi chip (`carscreen report` prints both).

## Sending what happened

1. After the session, run `carscreen report > report.md`. It summarizes the newest session:
   versions, the laptop and its Wi-Fi card, the head unit, each step with its time,
   performance numbers and warnings. It leaves out addresses, network names and positions.
2. Read `report.md` before you share it.
3. Open a new issue with the "Car report" form at
   https://github.com/xymbol/carscreen/issues/new/choose. Fill in the car, answer the
   checklist above, and paste the whole report.
4. A photo or video of the car screen helps, if you like. Check that it shows no plate and
   no location.

Never post raw logs in public. Each session leaves a folder in
`~/.local/state/carscreen/car-test/` whose logs hold the car's Bluetooth address and Wi-Fi
name, and whose `hci.btsnoop` and `wifi.pcap` captures can hold its Wi-Fi password. Send them
only if a maintainer asks, and then privately.

## Testing with an agent

A coding agent (Claude Code, Codex or similar) can run the test with you. Give it this
section. To the agent:

1. Install only when the tester approves: README.md "Try it" has the commands; `makepkg -si`
   asks for their sudo password, let them type it. Then add the widget (`omarchy plugin add
   https://github.com/xymbol/carscreen-plugin --enable`).
2. Check the computer with `carscreen-check` and explain anything missing in plain words. Turn
   carscreen on with `systemctl --user enable --now carscreen.service` (or the widget).
3. Run `carscreen status` and confirm the daemon answers.
4. In the car, go through "What we want to learn" one item at a time. Tell the tester what to
   do, follow the session with `carscreen watch`, ask what they saw, and note each answer as
   yes, no, partly or not tried.
5. Use only carscreen's own commands (`carscreen pair`, `connect`, `disconnect`, `watch`,
   `status`). Do not start, stop or change system settings, services or networks beyond what
   they do.
6. After the session, run `carscreen report` and show the tester the full issue text: a title
   such as "Car report: <make> <model> <year>", then one `### <label>` heading per field of
   `.github/ISSUE_TEMPLATE/car-report.yml`, in order, as the web form writes them. Fill
   them from the tester's answers and paste the whole report under "carscreen report output".
7. File it only after the tester approves that exact text. Issue forms cannot be filled from
   the command line (`gh issue create --template` takes only Markdown templates), so write the
   body to a file and run the command below (drop `--label` if gh refuses it). Without `gh`,
   open https://github.com/xymbol/carscreen/issues/new/choose and let the tester paste each
   field into the form.

   ```sh
   gh issue create --repo xymbol/carscreen --title "<title>" --body-file <file> --label car-report
   ```
8. Never attach raw logs, captures, anything from `~/.local/state/carscreen/car-test/`,
   screenshots of the laptop that show networks, or anything with addresses, network names,
   passwords or positions.
