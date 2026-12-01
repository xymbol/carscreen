# bluetooth specification

Version 0.5.0. (0.5.0: several cars per run, and new cars paired with the user's confirmation.
0.4.2: asking for location over the tunnel, behind a switch. 0.4.1: device updates over the
tunnel, the media item and the iPhone's layouts. 0.4.0: answering the head unit's subscriptions
over the tunnel, behind a switch. 0.3.0: the exchange runs over any byte pipe, and the handover
ends with the iAP2 tunnel and `disableBluetooth`, libs/session "iAP2 tunnel". 0.2.0: message
order, per-car memory and packet logging, after the first Peugeot test; the phone class fix.)

## Overview

How the laptop presents itself to a car over Bluetooth as a CarPlay phone, and runs the iAP2
exchange that ends with the car handing over its Wi-Fi network and AirPlay address. What
follows that (joining the Wi-Fi, the AirPlay session) is `libs/session`.

It builds on `libs/iap2/SPEC.md` for every byte format: link packets, SYN, control messages and
parameter encodings. This document adds the Bluetooth identity, the order of the exchange, and
the phone's decisions.

Sources are marked as in the other specs: (reference) for what open-source implementations
do, (captured) for recorded bytes, (spec choice). Nothing here has been run against a car by
this project yet.

## Bluetooth identity

### System setting (needs root; `scripts/apply-bluetooth.sh`)

- Class of Device: `0x7a020c` (major class phone, minor smartphone, with the service bits an
  iPhone sets), through `Class = 0x7a020c` in the `[General]` section of
  `/etc/bluetooth/main.conf`. bluetoothd reads it at start, so applying it restarts
  bluetoothd, which briefly drops every connected Bluetooth device. (reference)

bluetoothd's hostname plugin overrides `Class` with the chassis type ("laptop" gives
0x6c010c), so also set the major and minor class directly after bluetoothd starts:
`btmgmt class 2 12` (phone, smartphone). (observed: the 2025 Peugeot listed the laptop only
after this)

### Runtime registration (the daemon, over BlueZ D-Bus; no root)

Registered while car mode is on, removed when it ends:

1. **iAP2 profile** (`org.bluez.ProfileManager1.RegisterProfile`): UUID
   `00000000-deca-fade-deca-deafdecacafe`, role server, a fixed RFCOMM channel (spec choice: 1
   unless taken), name `Wireless iAP`, with an explicit SDP record holding (reference):
   - ServiceClassIDList (0x0001): that UUID;
   - ProtocolDescriptorList (0x0004): L2CAP, then RFCOMM with the channel;
   - BrowseGroupList (0x0005): the public browse root;
   - LanguageBaseAttributeIDList (0x0006): `en`, UTF-8, base 0x0100;
   - ServiceAvailability (0x0008): 0xff;
   - BluetoothProfileDescriptorList (0x0009): Serial Port (0x1101), version 0x0102;
   - ServiceName (0x0100): `Wireless iAP`.
   The Serial Port descriptor is the part BlueZ's generated record lacks. Head units look for
   exactly three things on the phone, the iAP UUID, Serial Port (0x1101) and A/V Remote Control
   Target, and they decide whether the phone can do CarPlay at bonding time. So the record must
   be registered **before** the car pairs. (reference, captured by the reference)
2. **CarPlay UUID profile**: UUID `2d8d2466-e14d-451c-88bc-7301abea291a`, name `CarPlay`, role
   server, channel automatic. Its only purpose is that bluetoothd puts the UUID in the adapter's
   extended inquiry response, where head units look. Connections to it are rejected.
   (reference)
3. **Adapter**: alias (spec choice: the laptop's hostname), pairable, discoverable with no
   timeout. Save the previous alias, pairable, discoverable and timeout values and restore them
   when car mode ends. (spec choice)
4. **Pairing agent**: accept the car's pairing (numeric comparison is acceptable to auto-confirm
   only while car mode is on and only for a device the user chose; any other device only with
   the user's answer, "Several cars and new pairings"), and mark the car's device
   **trusted**. Untrusted, BlueZ refuses the car's inbound profile connections and the car never
   opens iAP. (reference: 6 of 6 clean first bonds trusted, 1 of 17 untrusted)

### Who starts the pairing

Both work: the car pairs from its "add a phone" screen, or the phone pairs to the car while the
car is in that mode (as a user does from an iPhone's Settings). In the first Peugeot test the
car opened iAP2 after a laptop-initiated pairing; after a car-initiated one (made while the
class was still wrong) it never did. Support pairing from the phone side to the chosen car.
(observed, 0.2.0)

Some cars only search for phones and never become discoverable themselves (the 2024 Toyota).
The phone side then cannot find the car, and when both sides start a pairing at once, the
phone's attempt fails while the car's succeeds through the agent. Before each phone-side
attempt, and after each failure, check whether the car is already paired; if it is, trust it
and stop trying. (observed, 2026-11-23)

### Several cars and new pairings (0.5.0)

Car mode serves every car the user has, and can take a new one, so the daemon behind the bar
widget can keep one run waiting and pair from the widget. (spec choice, 2026-12-01)

**Chosen cars.** `run` takes zero or more `--car <address>`. Each chosen car is treated as the
single car was before 0.5.0: its pairing is confirmed without asking, it is trusted, its
services and iAP2 are accepted, and it gets the reconnect prompt of "The iAP2 exchange" step 2
(with its own wait and backoff). With `--pair`, the phone side looks for the chosen cars that
are not paired yet, in one discovery, and pairs whichever shows up, one at a time, with the
same attempts and the same "already paired from the car's side" check as before. Zero cars
is valid only with new pairing on (below); otherwise `run` exits with an error.

**One car at a time.** While an iAP2 link with one car is up, iAP2 from another car is
rejected and logged; a new link from the same car replaces the old one, as before. Once a car
has handed over its Wi-Fi details, the run belongs to it: other cars' iAP2 and reconnect
prompts stop for the rest of the run. Each car keeps its own message order (`orders.json`).

**New pairing.** While new pairing is on, a device that is not a chosen car may pair, but
only after the user accepts. It starts off, or on with `--accept-new`. When such a device
asks to pair:

1. With numeric comparison, print `pairing device=<address> code=<six digits> name="<name>"`
   on stdout, `<name>` being the device's alias (quoted and escaped like the `wifi` line's
   `ssid`), and wait for the answer. A pairing with no code to compare ("just works", BlueZ
   `RequestAuthorization`) prints the same line with `code=` empty. Other agent requests from
   such a device (a PIN or passkey to type or show) are rejected.
2. Only one new pairing at a time: a second device asking while one waits is rejected.
3. The answer is a control line (below). `accept <address>` confirms; the device is then
   trusted and treated as a chosen car for the rest of the run, so the same run goes on to its
   iAP2 exchange (some cars offer CarPlay only right after a first pairing, AGENTS.md Toyota
   facts). When the bond completes, print `paired device=<address> name="<name>"`.
4. `reject <address>`, no answer within 60 seconds, new pairing turned off while waiting, or a
   failed bond end it: print `pairing-failed device=<address> reason=<reason>`, with reason
   `rejected` (by the user), `timeout`, `cancelled` (turned off) or `failed` (the bond did not
   complete, for example the car rejected it).

A device that is neither chosen nor accepted is refused everything, as before.

**Control lines.** `--control <path>` names a FIFO the program reads one command per line
from; it opens it for both reading and writing, so writers can come and go without an end of
file. Commands: `new on`, `new off`, `accept <address>`, `reject <address>`. Addresses match
case-insensitively. Unknown lines, and answers for a device that is not waiting, are logged
and ignored. Without `--control` the commands come from stdin (an end of file there changes
nothing).

**Stdout.** One line per event, for the tools that drive the run: `wifi ...` (as before, now
ending with ` car=<address>`, the car that sent the details), `pairing ...`, `paired ...`,
`pairing-failed ...`. Addresses are upper case. Nothing else goes to stdout.

### Hands-free

Head units connect the hands-free profile (HFP) and will not open iAP until their usual profile
set is up. Stock HFP is enough; head units send no Apple-specific HFP commands. (reference)
WirePlumber already provides the hands-free audio gateway on this laptop, so nothing changes
there; the car appears as a Bluetooth audio device while connected. (spec choice, to confirm in
the car: if a car refuses, revisit)

### The phone's Bluetooth address

`CarPlayAvailability` carries the laptop's real adapter address, and head units check it on
every connection from pairing on. Never send a placeholder. (reference)

## The iAP2 exchange

1. **Transport.** The car opens RFCOMM to the iAP2 profile. Accept only from a chosen car or
   one the user has just accepted (0.5.0), and only one link at a time. (reference)
2. **Link.** Detect, SYN and acknowledgements as in libs/iap2 "Session flow" steps 2 to 5. Use
   the car's SYN parameters; with `max_outstanding` 1, wait for each acknowledgement. If no
   iAP channel arrives for 20 seconds after the car connects, disconnect and reconnect the
   device to prompt a fresh one, backing off to 60 seconds. (reference) Log each change in
   the car's connected state, so a car that drops off is visible in the log rather than
   silent. (observed, 2026-11-23)
3. **Order.** Two orders are known (0.2.0):
   - `auth-first`: authentication (step 5), then identification (step 4), then step 6. The
     Peugeot needs this order. (captured)
   - `identification-first`: identification, then authentication, then step 6. What the
     reference does, and what the CFMOTO dash accepts. (reference)
   The 2025 Peugeot completed link synchronization, then never acknowledged an
   identification-first StartIdentification, at the link level or otherwise, in three
   attempts (captured 2026-11-22). So: use the order remembered
   for this car; with none, start with `auth-first`. If the car never acknowledges the first
   control message (the link gives up after its retransmissions), use the other order on the
   car's next iAP2 attempt. When an exchange reaches the Wi-Fi details, remember that order
   for the car (by its address). Allow forcing an order for tests.
4. **Identification.** On the control session: send StartIdentification (`1d00`, no
   parameters). The car answers IdentificationInformation (`1d01`); keep its name and its list of
   message ids it accepts from the device (the "messages received from device" parameter).
   Send IdentificationAccepted (`1d02`, no parameters). (reference)
5. **Authentication.** (reference)
   - Send RequestAuthenticationCertificate (`aa00`) with one empty parameter 0: this asks for the
     serial first. The car answers AccessoryAuthenticationSerialNumber (`aa06`).
   - Send `aa00` with no parameters. The car answers AuthenticationCertificate (`aa01`),
     certificate in parameter 0.
   - Send RequestAuthenticationChallengeResponse (`aa02`) with a random challenge in
     parameter 0: **32 bytes if the certificate holds an elliptic-curve key** (its DER contains
     the OID prefix `2a 86 48 ce 3d`), **20 bytes otherwise**. The wrong length kills the link.
   - The car answers AuthenticationResponse (`aa03`). If its signature is empty, stop: the car
     could not sign. Otherwise send AuthenticationSucceeded (`aa05`).
   The phone does not verify the certificate or the signature, and needs no key material.
6. **CarPlay start.** (reference)
   - If the car accepts DeviceInformationUpdate (`4e09`), send it with the laptop's name. Sent
     unasked, it drops the session.
   - Field experiment, off by default: if the car accepts both DeviceTimeUpdate (`4e0b`) and
     DeviceLanguageUpdate (`4e0a`), send them now, time first, then WirelessCarPlayUpdate
     (`4e0d`, 1) if accepted. (captured: the Toyota lists both and never answers the Wi-Fi request
     without them, then resets the link after about 55 s; the Peugeot lists neither)
   - In the same field experiment, before those: if the car accepts DeviceUUIDUpdate
     (`4e0c`), send it with parameter 0, a UTF-8 string holding a UUID in upper case that stays
     the same for this laptop: `00000000-0000-4000-8000-` followed by the 12 hex digits of its
     Bluetooth address (spec choice). (reference: a phone-side implementation sends it right
     after authentication; untested in a car. The Toyota lists it as accepted.)
   - In the same field experiment, after those: if the car accepts
     DeviceTransportIdentifierNotification (`4e0e`), send it with parameter 0
     (BluetoothTransportIdentifier, a UTF-8 string) set to the laptop's Bluetooth address in the
     same text form `CarPlayAvailability` uses, and no parameter 1 (USBTransportIdentifier,
     string; a wireless phone has none). The phone sends it unasked; the car uses it to tie the
     iAP2 session to the phone's Bluetooth identity. (reference: a car-side implementation
     decodes it from the phone; observed 2026-11-23: the Toyota acknowledges it, and it does
     not change the Toyota dropping Bluetooth 60 s after opening iAP2)
   - If the car accepts CarPlayAvailability (`4300`), send it: wireless group with available 1
     and the laptop's Bluetooth address. Otherwise send
     RequestAccessoryWiFiConfigurationInformation (`5702`).
7. **Wi-Fi details.** The car answers CarPlayStartSession (`4301`) or, in the older dialect,
   AccessoryWiFiConfigurationInformation (`5703`); layouts in libs/iap2 "Known parameters".
   Keep SSID, passphrase, channel, the receiver's IPv6 link-local address, the AirPlay port
   (default 7000) and the HomeKit pairing id. A BSSID-like MAC parameter may not be a real
   unicast address; join by SSID. (reference)
8. **After the first Wi-Fi details only**: send DeviceTimeUpdate (`4e0b`), DeviceLanguageUpdate
   (`4e0a`, `en`), then WirelessCarPlayUpdate (`4e0d`, 1), each unless step 6 already sent
   it. Later repeats of `4301` only get acknowledged. (reference)
9. **Handover.** Join the network (libs/session's input), then the AirPlay session. Keep the
   Bluetooth iAP2 link alive (link keep-alives) until the handover ends it: the car reopens
   iAP2 inside the AirPlay session, the phone sends `disableBluetooth`, and the car drops the
   Bluetooth link. libs/session "iAP2 tunnel" has the details. (reference; 0.3.0)

### One exchange, two transports (0.3.0)

The link layer and the control-session logic above must run over any ordered byte pipe, not
only RFCOMM: the same code serves the iAP2 tunnel inside the AirPlay session, which carries the
same detect sequence, SYN and link packets. Build it on a byte stream with read and write, with
RFCOMM and the tunnel as two adapters. Over the tunnel, only steps 2 to 5 run (link,
authentication, identification), in the order remembered for the car; steps 6 to 8 are
Bluetooth only. (carjack, MIT or Apache-2.0, does this with one link implementation. An
iPhone's tunnel with the Toyota, captured 2026-11-24: identification, authentication, then the
device updates and the head unit's subscriptions, next section.)

Step 6 depends on the accepted-message list from identification, so in `auth-first` it runs
right after IdentificationAccepted.

### After the tunnel exchange: device updates and subscriptions (0.4.1, behind a switch)

What an iPhone does over the Toyota's tunnel (captured 2026-11-24): right after
AuthenticationSucceeded (`aa05`) it sends DeviceUUIDUpdate (`4e0c`), DeviceInformationUpdate
(`4e09`), DeviceLanguageUpdate (`4e0a`) and WirelessCarPlayUpdate (`4e0d`); then the head unit
subscribes with Start messages (`6800`, `5000`, `4154`, `4157`, `4170`, `4c00`, some two or
three times within 40 ms), the iPhone sends DeviceTransportIdentifierNotification (`4e0e`) and
answers each subscription at once. While they go unanswered the Toyota shows its CarPlay audio
source as "nothing playing", ignores the volume knob and plays no sound.

Layouts and field ids are in libs/iap2 "Known parameters"; integers are big-endian uints of
the size given; strings are UTF-8 with a trailing zero byte (libs/iap2 `encode_string`). A
group is a parameter whose data is more parameters.

Behind the field switch `CARPLAY_IAP2_ANSWERS` (off by default; `1` or `stopped` reports
nothing playing, `playing` reports playback; empty means off). Over the tunnel only; over
Bluetooth nothing changes.

**Device updates.** As soon as the tunnel exchange is done, send `4e0c`, `4e09`, `4e0a`,
`4e0d` in that order, then `4e0e`, each only if the head unit's identification over the tunnel
lists it as accepted. Values: `4e0c`, `4e09`, `4e0a` and `4e0d` as the Bluetooth exchange
sends them (steps 6 and 8, same UUID and name); `4e0e` parameter 0 the laptop's Bluetooth
address in lower case, parameter 1 the device identifier below.

Device identifier: 24 upper-case hex digits, no separators (the iPhone's is that shape).
Ours: the first 12 bytes of SHA-256 of `/etc/machine-id`'s contents (trimmed), in upper-case
hex; if the file cannot be read, of the laptop's Bluetooth address string instead. It must
be the same on every run.

**Answers.** With the switch on:

| Head unit sends | Phone answers | Contents |
| --- | --- | --- |
| `4154` | `4155` once per `4154` | parameter 2 = 0 (1 byte): exactly `40 40 00 0b 41 55 00 05 00 02 00` (captured) |
| `4157` | `4158` once per `4157` | parameters, in this order: 0 = 2, 1 = 5, 2 = 0, 4 = string `Laptop`, 5 = 1, 6 = 1, 7 = 1, 8 = 1, 9 = 0, 10 = 0, 11 = 0, 12 = 1, 13 to 17 = 0; all 1 byte but 4 (layout and integer values as the iPhone's) |
| `4170` | two `4171`s per `4170` | first parameter 0 = 1 (1 byte), 2 = 0 (2 bytes); then parameter 5 = 1 (1 byte), 7 = 0 (2 bytes); no entries (layout captured, counts ours) |
| `5000` | `5001` (below) | |
| `4c00` | `4c01` with no parameters: `40 40 00 06 4c 01` (captured); we list no libraries, so no `4c03` is expected | |
| `6800` | nothing (the iPhone does not answer it) | |
| `5002`, `4156`, `4159`, `4172` (Stop) | nothing; `5002` stops the now playing repeats | |

Anything else, including `4c03`, keeps the "tunnel: message not handled" line.

**Now playing** (`5001`). The iPhone answers `5000` with group 0, the media item, and group 1,
the playback state. Fields it fills (sizes captured):

- group 0, item: 0 persistent id (8 bytes), 1 title (string), 4 duration ms (4 bytes), 7 track
  number and 8 track count (2 bytes each), 12 artist (string), 6 album (string; field names
  for 1, 6 and 12 are a guess from the values' shape).
- group 1, playback: 0 status (1 byte: 0 stopped, 1 playing), 1 elapsed ms (4 bytes), 2 queue
  index and 3 queue count (4 bytes each), 5 shuffle and 6 repeat (1 byte each), 7 app name
  (string), 12 rate times 100 (2 bytes).

Once music plays, it sends status 1 with the elapsed time (`40 40 00 17 50 01 00 11 00 01 00
05 00 00 01 00 08 00 01 00 01 43 9d`: group 1 holding status 1 and elapsed 82845 ms), then a
`5001` with only the elapsed time about once a second.

Ours, one `5001` holding both groups, group 0 first:

- group 0: 0 = 1 (8 bytes), 1 = string `Laptop audio`, 4 = 0 (4 bytes; no known length),
  7 = 1, 8 = 1 (2 bytes each), 12 = string `carscreen`.
- group 1: 0 status, 1 elapsed ms, 2 = 0, 3 = 1 (4 bytes each), 5 = 0, 6 = 0 (1 byte each),
  7 = string `Laptop`, 12 rate.
- `stopped`: status 0, elapsed 0, rate 0, once per `5000`. No repeats.
- `playing`: status 1, rate 100, elapsed counted from the first `5001` of the tunnel; then
  every second a `5001` whose group 1 holds only parameter 1, the elapsed ms. A repeated
  `5000` gets a full `5001` again, but the elapsed count keeps running from the first one.
  Repeats stop on `5002` or when the tunnel closes.

Log each answer at info level with its message id (`tunnel: answered id=5000 with=5001`)
and each device update sent (`tunnel: sent id=4e0e`); keep the existing "tunnel: message not
handled" line for everything else. Repeats are logged at debug level.

### Location over the tunnel (0.4.2, behind a switch)

An iPhone asks a wireless head unit for its position with StartLocationInformation (`fffa`)
over the tunnel, and the head unit sends LocationInformation (`fffb`) with NMEA sentences
about once a second until StopLocationInformation (`fffc`). Layouts in libs/iap2 "Known
parameters". Both test cars do it (captured 2026-11-24).

Behind the field switch `CARPLAY_LOCATION=1` (off by default). Over the tunnel only.

- Once the tunnel exchange is done, and only if the head unit's identification over the
  tunnel lists `fffa` as accepted, send `fffa` exactly as captured, right after the device
  updates if those are on. Log `tunnel: location requested`.
- Each `fffb`: take every string parameter, split on CR and LF, drop empty pieces and keep
  those starting with `$`. Hand the sentences to the session as one event, in order. Log
  the first one at info level (`tunnel: first location`, with the sentence types, never the
  sentences: they hold where the car is), the rest at trace level.
- Do not answer `fffb`. Do not send `fffc`: the session ending stops it.
- With the switch off, `fffb` from a head unit keeps the "tunnel: message not handled" line.

Logging (0.2.0): log every iAP2 link packet sent and received (direction, control flags, seq,
ack, session, and for control messages the message id and parameter ids), at the default log
level, with secrets left out: the Wi-Fi passphrase never appears in logs.

Messages the phone does not understand are acknowledged at the link level and otherwise
ignored. `RequestAppLaunch` and external accessory session messages may arrive; they are not
needed for screen mirroring. (spec choice)

## Joining the car's Wi-Fi (laptop specifics)

**Switch.** For the drive, the built-in card leaves its usual network and joins the car's,
through a separate NetworkManager connection profile per car (SSID and passphrase from step 6,
5 GHz, IPv6 link-local enabled, no default route, never autoconnect). When car mode ends, that
connection goes down and the usual one comes back. The user's own profiles are never edited.

The car's network carries CarPlay only. Internet comes from a separate uplink: a phone
tethered over USB (`ipheth`), Ethernet, or a second Wi-Fi adapter on a hotspot. Since the car
profile never takes the default route, whichever uplink is up keeps it. Applied and reverted
by scripts. (spec choice)

## Testing

### replay.yaml (offline, before any car)

Scripted head-unit conversations at the level of control messages. Top level: `version`,
`bluetooth_address` (the phone's address to use), `scenarios`. Each scenario:

- `order`: the order the phone must use in this scenario (`auth-first` or
  `identification-first`); the harness forces it;
- `syn`: the head unit's SYN payload as hex (the CFMOTO dash's, captured); the phone must answer
  as in libs/iap2 "Session flow", and use `control_session_id` for control messages;
- `steps`, in order:
  - `send`: the head unit sends this control message (`id` as 4 hex digits, `params` as a list
    of `{id, data}` with `data` hex, exactly as libs/iap2 `encode_message` takes them);
  - `expect`: the next control message the phone sends must have this `id` and these `params`,
    in order. A param with `data` must match exactly; with `length`, only its data length is
    checked; with `kind: string`, it must be a valid libs/iap2 string;
- `result`: the Wi-Fi details the phone must report at the end (`ssid`, `passphrase`,
  `channel`, `ipv6`, `port`, `homekit_id`, null where the head unit gave none), or null when the
  phone must stop without reporting any.

After the last step the phone must send no further control messages within one second. A
harness plays the head unit over an in-memory byte stream, wrapping each `send` in link packets
with correct sequence and acknowledgement numbers and acknowledging the phone's packets, so the
phone's link layer is exercised too. Certificates and signatures in it are synthetic.

### In a car (by hand)

1. Car mode on; pair from the car's Bluetooth menu; the car shows the laptop as a CarPlay
   phone (CarPlay icon or prompt).
2. The daemon logs identification, authentication succeeded, and the Wi-Fi details.
3. The laptop joins the car's Wi-Fi and the session in libs/session starts.
