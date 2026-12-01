# Contributing to carscreen

Thanks for helping. carscreen is early: it works in two cars, with one laptop Wi-Fi chip.

## What helps most right now

Reports from cars and laptops, more than code:

- other cars with wireless CarPlay, any make, model, year or market;
- other laptop Wi-Fi chips than the MediaTek MT7925, the only one tried in a car so far.

A report that says "it did not work" is as useful as one that says it did.

## How to report

1. Follow TESTING.md: install, pair, and go through its checklist in the car.
2. After the session, run `carscreen report > report.md` and read it.
3. Open a new issue with the "Car report" form
   (https://github.com/xymbol/carscreen/issues/new/choose) and paste the report into it.

Never paste raw logs or captures in public. They hold the car's Bluetooth address and Wi-Fi
name, and the captures can hold its Wi-Fi password. `carscreen report` leaves those out. Send
full logs only when a maintainer asks for them, and then privately.

## Build and test

Each crate builds and tests on its own:

```sh
for c in iap2 airplay carplay-bluetooth carplay-sender carscreen-daemon; do
  (cd crates/$c && CARGO_NET_GIT_FETCH_WITH_CLI=true cargo test)
done
/usr/bin/python3 tools/control-test.py
```

`CARGO_NET_GIT_FETCH_WITH_CLI=true` is only needed when git rewrites GitHub URLs to SSH.
`tools/control-test.py` runs the control socket's tests (libs/control) against a stub;
crates/carscreen-daemon/README.md shows how to run them against the daemon.

## Rules

These come from PLAN.md ("How the work is done", "Hard rules").

- **Specs change with the code.** `libs/` holds each protocol's behaviour and test vectors.
  A change to behaviour changes the spec in the same commit.
- **No Apple key material.** No MFi identities, certificates, keys or binaries from firmware
  or apps, of any kind.
- **Evidence for every claim.** Something works when a log, a decoded capture, a screenshot or
  a passing test shows it. Label hypotheses as hypotheses.
- **Third-party code is read for behaviour.** carjack (MIT or Apache-2.0) may be brought in
  with credit (THIRD_PARTY.md). Nothing is copied from catplay (no license) or LIVI (GPL-3.0).
- **Every system change is a script pair.** BlueZ, PipeWire, networking, Hyprland, udev and
  kernel module changes go through `scripts/apply-*.sh` with a matching `scripts/revert-*.sh`.
- **Writing.** No em or en dashes. Commit titles are 50 characters at most.

## Coding agents

Coding agents read AGENTS.md first: commands, layout and the known gotchas. TESTING.md
"Testing with an agent" covers an agent helping a tester in the car.

## License

By contributing you agree that your work is released under the MIT license (LICENSE).
