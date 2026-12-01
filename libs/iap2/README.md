# iap2

The spec of the iAP2 layer: the protocol an iPhone and a CarPlay head unit
speak before video starts, over Bluetooth RFCOMM or USB. Link packets, the link
synchronization parameters, control session messages and their parameter values.

- `SPEC.md`: every function, byte by byte, with the errors to raise; the session flow as
  guidance (refined in `libs/bluetooth`).
- `tests.yaml`: 141 language-neutral cases, 23 of them recorded from devices.

Implemented in `crates/iap2`, which passes all 141 cases. An independent Ruby implementation,
written from SPEC.md and tests.yaml alone (2026-11-22), also passed all of them.

Out of scope: timers, retransmission, acknowledgement bookkeeping and the AirPlay session that
follows.

## Origin

Derived from the iAP2 layer of carjack (cfraz89/carjack, MIT or Apache-2.0), a wireless CarPlay
source for Linux that runs against a CFMOTO 1000MT-X motorcycle dash and an aftermarket AUTO
BOX head unit. The recorded cases come from that dash and from an iPhone talking to it, via
carjack's tests. Every case was either recorded from a device or checked against carjack's
implementation (`scripts/iap2-ref/`); where this spec is stricter, SPEC.md says so.
