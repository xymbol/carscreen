# session specification

Version 0.3.0. (0.3.0: the control invite, "Before the session". 0.2.0: real resource rules in
"Modes", media audio, the iAP2 tunnel and the Bluetooth handover, frame timestamps one epoch
below the timing replies; notes marked 0.2.0. 0.1.1: lessons from the first clean-room sender,
notes marked 0.1.1.)

## Overview

How a phone-side sender runs one CarPlay screen session over IP, from a TCP connection to the
head unit's AirPlay port until video flows and touches come back. It builds on
`libs/airplay/SPEC.md` (TLV8, keys, framing, screen frames, H.264, HID), which an implementer
must read first.

Out of scope: the Bluetooth side, the first iAP2 exchange and joining the head unit's Wi-Fi
(they hand over the receiver's address, libs/bluetooth), microphone audio, telephony and Siri.
The receiver's address and port are inputs. In scope since 0.2.0: media audio, the resource
rules, and the iAP2 tunnel that ends the Bluetooth link.

Sources are marked as in `libs/airplay`: (standard), (reference) for what open-source
implementations do, (checked) for facts this project confirmed against an independent head-unit
implementation, (captured) for bytes seen from the 2025 Peugeot or in a third-party capture of
an iPhone, (spec choice), and (guess) for a choice no source settles, to check against a
recording. catplay was read for behaviour only; nothing is copied from it. carjack is MIT or
Apache-2.0.

## Conventions

- Text protocol lines end in CRLF.
- Binary property lists are Apple's `bplist00` format; any general plist library is fine.
  Dictionary keys are case-sensitive and exactly as written here. "data" means a plist data
  value, "int" a plist integer, "string" a plist string.
- UUIDs are written as lowercase hyphenated strings unless stated otherwise.
- All TCP and UDP connections go to the receiver's IP address; only ports differ.

## RTSP framing

Every TCP channel except the screen stream carries RTSP/1.0 messages. (reference, checked)

A request is a request line `METHOD PATH RTSP/1.0`, header lines `Name: value`, an empty line,
then `Content-Length` bytes of body. A response is `RTSP/1.0 CODE REASON`, headers, empty line,
body. Every request carries `CSeq` (an integer starting at 0, plus one per request on that
connection); the response repeats it. Send `Content-Length` whenever there is a body (and
`Content-Length: 0` is acceptable when there is none). Header names are case-insensitive on
receipt.

Requests the sender makes carry `User-Agent: AirPlay/566.25.21`. (reference; the version
number is what receivers gate features on)

Field experiment, off by default (`CARPLAY_DEVICE_HEADERS=1`): every request on the control
channel, from the first pairing request on, also carries
- `X-Apple-Device-ID: 0x` followed by the device ID (the same address as SETUP's `deviceID`) as
  12 lower-case hex digits without separators, for example `0x021122334455`;
- `X-Apple-Client-Name:` the same name SETUP's `name` carries.
Hypothesis, to test: a receiver reads both on every request and, without the first, makes up
an identity from the sender's IP address until SETUP, so a car that ties the session to the
phone on Bluetooth needs the identity from the first request. (guess)

Bodies:

- pairing: `Content-Type: application/pairing+tlv8`, TLV8 body;
- plists: `Content-Type: application/x-apple-binary-plist`.

A non-2xx status is a failure of that step.

## Before the session: the control invite (0.3.0)

Head units with the CarPlay-control feature (bit 37) that hand over their Wi-Fi without an
AirPlay address (the Peugeot, the Toyota) find the phone instead: once the phone is on the
car's network, it advertises a control service, and the car invites it. (reference: carjack;
captured: the Toyota with a real iPhone, NOTES.md "Discovery and the control invite")

1. **Listen** on a TCP port (default 8082) on all addresses, IPv6 and IPv4 alike, before
   advertising.
2. **Advertise** over the system's mDNS responder (Avahi; a second responder would fight it
   for port 5353), instance name `iPhone`:
   - `_carplay-ctrl._tcp` on that port, TXT `srcvers=566.25.21` then `id=<the phone's
     Bluetooth address, upper case>`;
   - `_device-info._tcp` on that port, TXT `model=D84AP`.
   The Toyota invited only an advert copied from the iPhone 17 Pro it invited: `id` first and
   in lower case, `srcvers=1005.13.1`, model `V53AP`. (captured, 2026-11-24)
3. **Answer** every HTTP request on that port with `HTTP/1.1 200 OK` and no headers or body,
   on the same connection, which may carry several requests. A request's body
   (`Content-Length`) is read and ignored. A connection silent for 30 s is closed.
4. **The invite** is `GET /ctrl-int/1/connect`. Its arrival (the car's address) is what the
   phone waits for before connecting to the car's AirPlay port (7000): the car is then ready.
   Without an invite within a short wait (`INVITE_WAIT`, 15 s), connect anyway.
5. **Stop** advertising when the session ends, also when the program is stopped by a signal or
   killed: no advert may outlive it. (observed: leftover adverts, 2026-11-25)

Field switches, off by default: `CARPLAY_CTRL_IPHONE=1` (the iPhone 17 Pro's advert above),
`CARPLAY_CTRL_NAME=<name>`, `CARPLAY_CTRL_SRCVERS=<version>`, `CARPLAY_CTRL_MODEL=<model>`,
`CARPLAY_CTRL_DEVICE_INFO=0` (no `_device-info._tcp`), and `CARPLAY_CTRL_REANNOUNCE=<seconds>`
(withdraw and publish the adverts again at that interval during the first minute).

## Session sequence

| Step | Channel | Request or action |
| --- | --- | --- |
| 1 | control (TCP to the AirPlay port) | connect |
| 2 | control | `POST /pair-setup` x3, only if this receiver is not yet paired |
| 3 | control | `POST /pair-verify` x2 |
| 4 | control | from here on, the control channel is encrypted |
| 5 | timing (UDP) | bind a local UDP socket, start answering timing requests |
| 6 | control | `SETUP /setup` (initial setup) |
| 7 | control | `GET /info` |
| 8 | events (TCP to `eventPort`) | connect, encrypted, start answering commands |
| 9 | keep-alive (UDP to `keepAlivePort`) | start sending keep-alives |
| 10 | control | `SETUP /` for the screen stream |
| 11 | screen (TCP to `dataPort`) | connect, encrypted |
| 12 | control | `RECORD /` |
| 13 | screen | config frame, then video frames |
| 14 | control | `POST /feedback` every second |
| 15 | control | `modesChanged` taking the main screen, and main audio when sound is on (see "Modes") |
| 16 | control | `SETUP /` for the media audio stream, then audio packets (see "Audio") |
| 17 | events and control | the iAP2 tunnel, then `disableBluetooth` (see "iAP2 tunnel") |

(reference, checked up to step 12 against the test head unit; steps 15 and later 0.2.0. On the
Peugeot, step 15 for the screen is required: without it the screen stays black. (captured))

`/auth-setup` (MFi-SAP) is skipped: receivers do not require it once HomeKit pairing is done,
and the phone has no use for its result. (reference)

## Pairing

The sender has a long-term identity: an Ed25519 key pair (LTSK, LTPK) and a pairing identifier,
a UUID string chosen once. Keep both, and the identifier and LTPK of every receiver it has
paired with, across runs. (standard)

All pairing requests carry `X-Apple-HKP: 2`. pair-verify requests also carry `X-Apple-PD: 1`.
(reference)

TLV types used: 0 method, 1 identifier, 2 salt, 3 public key, 4 proof, 5 encrypted data,
6 state, 7 error, 10 signature. A response containing type 7 is a failure. (standard)

Encrypted sub-TLVs use ChaCha20-Poly1305 with a 32-byte key, no additional data, and a nonce of
four zero bytes followed by the 8 ASCII bytes of a label (`PS-Msg05`, `PS-Msg06`, `PV-Msg02`,
`PV-Msg03`). Encrypted data is ciphertext followed by the 16-byte tag. (standard)

`HKDF(salt, ikm, info)` below is `hkdf_sha512` from libs/airplay with a 32-byte output.

### SRP-6a (pair-setup)

(standard, details checked against the test head unit)

- Group: the 3072-bit prime of RFC 3526 (also RFC 5054), generator g = 5. Hash: SHA-512.
- Username `Pair-Setup`. Password: the setup code `3939`, which CarPlay receivers use for every
  phone. (reference, checked)
- Big numbers are converted to bytes big-endian with no leading zero bytes, except where padding
  is stated.
- `k = H(N | PAD(g))`, where `PAD(g)` is g as 384 bytes.
- `x = H(salt | H(username | ":" | password))`.
- The private value `a` is 64 random bytes; `A = g^a mod N`.
- Reject `B` if `B mod N` is 0.
- `u = H(A | B)` (both unpadded).
- `S = (B - k * g^x) ^ (a + u * x) mod N`, and the session key `K = H(S)` (64 bytes).
- Client proof `M1 = H((H(N) xor H(g)) | H(username) | salt | A | B | K)`.
- Expected server proof `M2 = H(A | M1 | K)`.

### pair-setup

1. **M1**: TLV `method = 00`, `state = 01`.
2. **M2** (response): `state = 02`, salt (16 bytes), public key `B` (384 bytes).
3. **M3**: `state = 03`, public key `A`, proof `M1`.
4. **M4** (response): `state = 04`, proof. It must equal `M2`, else fail.
5. **M5**: compute `X = HKDF("Pair-Setup-Controller-Sign-Salt", K,
   "Pair-Setup-Controller-Sign-Info")` and sign `X | identifier | LTPK` with LTSK. Build the
   sub-TLV `identifier, public key = LTPK, signature`, encrypt it under
   `HKDF("Pair-Setup-Encrypt-Salt", K, "Pair-Setup-Encrypt-Info")` with label `PS-Msg05`. Send
   `state = 05`, encrypted data.
6. **M6** (response): `state = 06`, encrypted data. Decrypt with the same key and label
   `PS-Msg06`: identifier (the receiver's pairing id), public key (its LTPK), signature. Verify
   the signature over `HKDF("Pair-Setup-Accessory-Sign-Salt", K,
   "Pair-Setup-Accessory-Sign-Info") | identifier | LTPK`. Store identifier and LTPK.

### pair-verify

1. **M1**: a fresh X25519 key pair. TLV `public key = our X25519 public key`, `state = 01`.
2. **M2** (response): `state = 02`, public key (theirs, 32 bytes), encrypted data. The shared
   secret is X25519 of our private key and their public key. Decrypt under
   `HKDF("Pair-Verify-Encrypt-Salt", shared, "Pair-Verify-Encrypt-Info")` with label `PV-Msg02`:
   identifier, signature. The identifier must be a receiver we have paired with; verify the
   signature with its LTPK over `their X25519 public | identifier | our X25519 public`.
3. **M3**: sign `our X25519 public | our identifier | their X25519 public` with LTSK. Sub-TLV
   `identifier, signature`, encrypted under the same key with label `PV-Msg03`. Send
   `state = 03`, encrypted data.
4. **M4** (response): `state = 04`. Done.

The 32-byte X25519 shared secret is the `shared_secret` of every `channel_keys` call for this
session. (reference, checked)

A receiver's pairing identifier is only learned during pairing, so remember each paired receiver
by the address it was reached at as well. Skip pair-setup when that address is known. (0.1.1,
spec choice)

If pair-verify fails with a receiver we thought was paired, forget it, run pair-setup, then
pair-verify again on the same connection. (reference; checked: the test head unit makes a new
identity on every start, and the fallback completes)

### Encryption switch

The first byte after the M4 response, in both directions on the control connection, is framed
with libs/airplay "Encrypted channel frames": `channel_keys(control, client)`, both counters
from 0. (reference, checked)

## Timing

The receiver synchronizes its clock to the sender's. The sender binds a UDP socket (any port),
reports its port as `timingPort` in initial setup, and answers every valid request with
`timing_response`. Reply to the address each request came from; do not connect the socket,
since the receiver may change its source port. (reference, checked)

Packets are 32 bytes: byte 0 `0x80` (version 2), byte 1 the type (`0xd2` request, `0xd3`
response), bytes 2 and 3 the length in 32-bit words minus one (7) big-endian, bytes 4 to 7 an
RTP timestamp (0 in responses), then three 64-bit NTP timestamps t1, t2, t3, big-endian.

### timing_response(params: map) -> bytes

Input `{request: bytes, now: integer}`. The request must be 32 bytes with version 2, type
`0xd2` and length 7, else error. Returns a response with t1 = the request's t3, and t2 = t3 =
`now`.

### ntp_from_nanos(nanos: integer) -> integer

The sender's media clock in NTP format: whole seconds in the upper 32 bits (modulo 2^32), the
fraction `floor(remainder * 2^32 / 10^9)` in the lower 32. Negative input is an error.

The media clock is any monotonic clock in nanoseconds, for example time since start. Two
encodings of it are used (0.2.0):

- timing responses carry `ntp_from_nanos(clock + 2208988800 * 10^9)`, the clock moved to the
  NTP era;
- frame timestamps (`params[0]` of screen frames) carry `ntp_from_nanos(clock)`, the bare
  clock, exactly one epoch offset (2208988800 s) below.

The receiver learns the offset between its clock and the sender's from the timing exchange,
where the constant cancels, and reads frame timestamps in the bare domain. (captured: a
capture of an iPhone with a CarPlay head unit, recorded in carjack's docs/status.md, showed
timing `t3` 2209933588.87 s and frame timestamps 944789.37 s half a second later; catplay,
read for behaviour, does the same and pins it in a test.) Version 0.1.1 put both on the NTP
era; that is wrong, and is harmless only while the receiver ignores frame timestamps.

### media_times(nanos: integer) -> map

Input: the media clock in nanoseconds (0 or more, else error). Output `{frame, timing}`:
`frame = ntp_from_nanos(nanos)`, `timing = ntp_from_nanos(nanos + 2208988800 * 10^9)`.

## Initial setup

`SETUP /setup` with a plist dictionary (reference):

| Key | Type | Value |
| --- | --- | --- |
| `deviceID` | string | a MAC-style id, for example `02:00:00:00:00:02` |
| `macAddress` | string | the same |
| `model` | string | free text (spec choice: `carscreen`) |
| `name` | string | free text |
| `osBuildVersion` | string | free text |
| `sessionUUID` | string | a fresh UUID, uppercase |
| `sessionCorrelationUUID` | string | another fresh UUID, uppercase |
| `sourceVersion` | string | `566.25.21` |
| `timingPort` | int | the local timing port |
| `statsCollectionEnabled` | bool | false |
| `keepAliveLowPower` | bool | true |
| `updateSessionRequest` | bool | false |

Leave out `et` (encryption type): its absence after pairing means ChaCha20-Poly1305 streams.

The response dictionary has `eventPort` (int), `timingPort` (int, the receiver's; not needed),
optionally `keepAlivePort` (int), and `enabledFeatures`.

## /info

`GET /info` with an empty plist dictionary as its body. The response dictionary includes
(reference, checked):

- `displays`: array of dictionaries with `uuid`, `widthPixels`, `heightPixels`,
  `widthPhysical`, `heightPhysical` (millimetres), `maxFPS`.
- `hidDevices`: array of dictionaries with `uuid`, `name`, `displayUUID`, `hidDescriptor`
  (data, a HID report descriptor), `hidVendorID`, `hidProductID`.
- `modes`: the receiver's initial modes request (see "Modes"), same shape as a `changeModes`
  command's params.
- `deviceID`, `name`, `model`, `sourceVersion`, `features`.

Stream to `displays[0]`, encoded at exactly its `widthPixels` x `heightPixels`.

## Events channel

Right after `/info`, connect TCP to `eventPort`. The channel is encrypted from its first byte
with `channel_keys(events, server)`: the head unit sends requests and the phone answers, even
though the phone opened the connection. (reference, checked byte for byte)

Requests arrive as `POST /command` with a plist body `{type: string, params: dictionary}`. Some
commands carry their fields next to `type` instead of inside `params` (`hidSendReport` does, on
the test head unit): read `params` when present, otherwise the top-level dictionary. (0.1.1,
observed) Answer every one with `RTSP/1.0 200 OK` and its `CSeq`; a body only where stated.
(reference)

| `type` | Action |
| --- | --- |
| `changeModes` | apply "Modes", answer with the plist body given there |
| `requestUI` | the user wants the phone's screen: see "Modes", "requestUI". Params may hold `url` (string); ignore it (0.2.0) |
| `iAPSendMessage` | params `data` (data): answer 200 at once, then feed the bytes to the tunnel, see "iAP2 tunnel" (0.2.0) |
| `disableBluetooth` | params `deviceID` (string): the head unit ends the Bluetooth link itself; see "iAP2 tunnel" (0.2.0) |
| `hidSendReport` | params `uuid` (string), `hidReport` (data), optional `timestamp`: decode with the device whose `uuid` matches in `/info`, see "Touch" |
| `forceKeyFrame` | the receiver lost sync; make the encoder produce an IDR soon. If the encoder cannot be asked, drop frames until its next IDR and send the config again with it (0.1.1) |
| anything else (`requestSiri`, `setNightMode`, `setLimitedUI`, `duckAudio`, `unduckAudio`, `hidSetInputMode`) | answer 200, no action |

Commands the phone sends go the other way: `POST /command` on the control channel, plist body
`{type, params}`, the receiver answering 200. They are `modesChanged`, `iAPSendMessage` and
`disableBluetooth`. (reference; 0.2.0) `iAPSendMessage` travels in both directions.
`disableBluetooth` is sent by the phone (carjack's notes), but one reference
handles it arriving from the head unit too, so accept it on the events channel as well.

## Modes

Rewritten in 0.2.0. The source is catplay's resource manager, read for behaviour (the model,
its terms and the exact rules), with values captured from the Peugeot. The rules below are this
spec's own statement of them; `modes_*` in tests.yaml pin them.

### The model

There are two resources, the main screen (`resourceID` 1) and main audio (2). The phone (the
controller, entity 1) is the arbiter: the head unit (the accessory, entity 2) asks with
`changeModes`, the phone decides, and the phone's answer or its `modesChanged` says who has
what. The head unit changes nothing until the phone says so, and must follow every
`modesChanged`. (reference)

Each resource has a current user and a permanent owner (entity 0 for none):

| user, owner | Meaning |
| --- | --- |
| 1, 1 | the phone has taken it |
| 2, 2 | the head unit has taken it |
| 2, 1 | the head unit borrows it from the phone |
| 1, 2 | the phone borrows it from the head unit |
| 0, 0 | unclaimed (after an untake) |

A take lasts until someone else takes it. A borrow must be given back with an unborrow, and
the resource then returns to its owner. (reference) The phone also keeps, per resource:

- `take_constraint` and `borrow_constraint`: set by whoever took the resource last; they say
  what the other side needs to take or borrow it;
- `unborrow_constraint`: set by the borrower; it says what the owner needs to take the
  resource back during the borrow;
- `borrows`: how many borrows are open (a side may borrow again while borrowing).

Priorities (`transferPriority`): 100 nice to have, 500 user initiated. Constraints: 100
anytime, 500 user initiated only, 1000 never. A priority meets a constraint when the
constraint is below 1000 and the priority is at least the constraint. (The numbers are captured
from the Peugeot and match the reference.)

App states, each with an entity: `speech` (`appStateID` 1, plus `speechMode`: -1 none, 1
speaking, 2 recognizing), `phoneCall` (2), `turnByTurn` (3).

### State at the start

Before `/info`: both resources taken by the phone (1, 1), all constraints 100, no borrows, all
app states entity 0, speech mode -1. Then read `/info` `modes` (reference; no checks apply):

1. each `initialPermanentEntity` entry `{resourceID, permanentEntity, takeConstraint?,
   borrowConstraint?}`: permanent entity 1 makes the resource (1, 1); 2 makes it (2, 2) with
   the given constraints (default 100); 0 changes nothing;
2. each `resources` entry: a take (`transferType` 1) makes it (2, 2) with its
   `takeConstraint` and `borrowConstraint` (default 100); a borrow (3) makes it (2, 1) with
   its `unborrowConstraint` (default 100) and one borrow, but only if the phone owns it or it
   is unclaimed; untake and unborrow change nothing;
3. each `appStates` entry as in "App states" below.

The Peugeot's `/info` `modes` (captured): both resources taken, `transferPriority` 500,
`takeConstraint` 500, `borrowConstraint` 100; phone call and turn by turn false; speech mode
-1; no `initialPermanentEntity`. So both start as (2, 2) with take 500 and borrow 100.

### Applying a request

A request is a `changeModes` params dictionary `{resources?, appStates?, reasonStr?}` from the
head unit, or one the phone makes for itself (below). Apply the app states, then the resources,
in order, to a copy of the state. If any item is refused, the whole request is refused and the
state does not change. "Actor" is the side asking, "other" the opposite side.

**Take** (`transferType` 1). Needs `transferPriority`, `takeConstraint` and
`borrowConstraint`; refused if any is missing. With the actor's priority `p`:

- if the actor has taken it already: accepted (the new constraints replace the old);
- if the other side borrows it from the actor: accepted when `p` meets `unborrow_constraint`;
- otherwise (the other side owns it, the actor borrows it, or it is unclaimed): accepted when
  `p` meets `take_constraint`.

Accepted, the resource becomes (actor, actor) with the request's two constraints, unborrow
constraint 100 and no borrows.

**Untake** (2). Refused if it carries any priority or constraint. If the actor is the owner,
the resource becomes unclaimed, constraints back to 100. Otherwise accepted with no change.

**Borrow** (3). Needs `transferPriority` and `unborrowConstraint`, and must not carry
`takeConstraint` or `borrowConstraint`; else refused.

- If the actor already borrows it: one more borrow, accepted.
- If the actor owns it (taken, or lent to the other side): refused.
- Otherwise (the other side has taken it, or it is unclaimed): accepted when the priority meets
  `borrow_constraint`. It becomes (actor, other) with the request's unborrow constraint and one
  borrow.

**Unborrow** (4). Refused if it carries any priority or constraint. If the actor borrows it:
one borrow fewer; at none, it returns to the owner (other, other) with unborrow constraint
100. If the other side borrows it from the actor: refused. Otherwise accepted with no change.

An unknown `resourceID` or `transferType` is refused.

**App states** (only the head unit's are used here):

- speech: needs `speechMode`, else refused. Mode 1 or 2 gives entity 2 and that mode; any
  other value (-1, which the test head unit and the Peugeot send, or 0) gives entity 0 and
  mode -1 (0.1.1);
- `phoneCall`: needs `state`, else refused. True: refused if the phone has the call, else
  entity 2. False: entity 0 if the head unit had it, else no change;
- `turnByTurn`: needs `state`, else refused. True: entity 2 (the last one to start wins, spec choice).
  False: entity 0 if the head unit had it, else no change;
- any other `appStateID` is refused.

### The phone's view on the wire

`modesChanged` params, and the `params` of a `changeModes` answer, list both resources and all
three app states, in this order (reference):

```
{resources: [{resourceID: 1, entity, permanentEntity}, {resourceID: 2, entity, permanentEntity}],
 appStates: [{appStateID: 2, entity}, {appStateID: 3, entity},
             {appStateID: 1, entity, speechMode}]}
```

An unclaimed resource is written as entity 1, permanent entity 1. (reference)

### Answering changeModes

Apply the request from the head unit. Accepted: answer `{status: 0, params: <the view of the
new state>}`. Refused: answer `{status: 1}` with no `params`. (reference; what a head unit does
with status 1 is not known (guess))

After an answer the phone sends no extra `modesChanged`. When the head unit now has the main
screen, keep the screen stream running; the head unit just does not show it (spec choice).

Field experiment, off by default (`CARPLAY_SCREEN_SUSPEND=1`), what a real iPhone does with
the Peugeot (captured 2026-11-24, NOTES.md "Leaving CarPlay and coming back"; it is the only phone
that got `requestUI` back from that car):
- **The head unit takes the main screen** (an accepted `changeModes` after which the head unit
  is the screen's user and owner, a take; not a borrow): answer as above, then send `modesChanged` with the view of the new
  state, then suspend the screen stream: stop sending video frames, close the screen TCP
  connection, and send `TEARDOWN /` with `{streams: [{type: 110}]}` on the control channel.
  The session, the events channel, keep-alives, feedback and the audio stream go on. The
  capture and encoder may keep running; frames produced while suspended are dropped (spec
  choice).
- **`requestUI` while suspended**: take the main screen and send `modesChanged` as in "The
  phone's own requests", then set the screen stream up again as in "Screen stream": a new
  `SETUP /` with a new `streamConnectionID` (so new channel keys), connect to the new
  `dataPort`, the video counter from 0, and the config frame then a key frame first. No second
  `RECORD` (the iPhone sent none). If the take is refused, stay suspended.
- **The head unit borrows the main screen** (`borrowID` `backupCamera` when reversing,
  `displayOff`): keep the screen stream running, as without the switch.
- **The borrow ends** (the next accepted `changeModes` leaves the head unit no longer
  borrowing: an unborrow, or a take of its own): take the main screen and send `modesChanged`
  as for `requestUI`, and set the stream up again if it was suspended. The Peugeot ended a
  reversing camera borrow once with an unborrow and once with a take after 19 s, and both
  times showed nothing until the driver picked CarPlay, which sends `requestUI`; our answer to
  that brought the picture back at once (2026-11-29). Whether a real iPhone does this is not
  captured (guess). The Peugeot shows the
  stream again at once when the borrow ends. Suspending on its reversing camera borrow and
  setting the stream up again at the unborrow, without a take, left the car asking for key
  frames once a second and showing nothing until the driver picked CarPlay (2026-11-29, NOTES.md
  "Borrows: reversing camera and ignition off").
- **The head unit gives the screen back while suspended** (an accepted `changeModes` after which
  the phone is the screen's user again): set the screen stream up again as above, without a
  take and without an extra `modesChanged` (the answer carries the state). Not captured
  (guess).
- Log each suspension with the time since `RECORD`, so a take right at the start shows.
- Ending the session while suspended: no screen stream to tear down; the rest as in
  "Teardown".

### The phone's own requests

The phone applies its own requests with itself as the actor, and sends `modesChanged` (`POST
/command` on the control channel, `{type: "modesChanged", params: <view>}`) when one is
accepted. The phone's requests (spec choice, unless marked):

- **After RECORD**: take the main screen with priority 500, take constraint 100, borrow
  constraint 100. The user chose to connect, so the take counts as user initiated, which the
  Peugeot's take constraint of 500 requires. (captured: the Peugeot shows the stream only after
  this; carjack, MIT or Apache-2.0, takes with the same values)
- **When sound is on** (media audio wanted, see "Audio"): take main audio the same way, as a
  second request with its own `modesChanged`, then set up the audio stream.
- **requestUI**: the head unit sends it when the user asks for the phone's screen, and it is
  required after the head unit untakes the screen (reference). Take the main screen with
  priority 500, constraints 100 and 100. If accepted, send `modesChanged`, also when the phone
  already had the screen (a re-assertion; the reference notes that an iPhone re-asserts modes
  this way). If refused (for example the head unit took it with take constraint 1000), do
  nothing. Then ask the encoder for a key frame (spec choice).
- **Losing main audio** (the head unit takes or borrows it): stop sending and tear the audio
  stream down; set it up again when main audio comes back (spec choice).

Constraints of 100 on the phone's takes leave the head unit free to take the screen back at any
time. (spec choice)

Not settled (guess): which message, if any, the Peugeot sends when the user taps CarPlay after
choosing Bluetooth audio took the screen. In that test it sent nothing; earlier runs sent
`requestUI` three to seven times while the head unit had the screen. Answer `requestUI` as above
and log everything else.

## Keep-alive

Every 10 seconds, send 4 zero bytes over UDP to `keepAlivePort`, or to the AirPlay port number
if the receiver gave none. No reply comes. (reference)

## Screen stream

`SETUP /` with plist `{streams: [{type: 110, streamConnectionID: <id>, latencyMs: 75, uuid:
<displays[0].uuid>}]}`. Pick the id at random in 1 to 2^63 - 1 (spec choice: the plist integer
is signed). The response is `{streams: [{type: 110, dataPort: <int>}]}`. (reference, checked)

Connect TCP to `dataPort`. Frames follow libs/airplay "Screen stream" with
`channel_keys(screen, client, id)`; one counter for the sender's video frames, from 0. Then send
`RECORD /` (no body) on the control channel.

### Sending video

Input: an H.264 Annex B byte stream, Baseline, Main or High profile, at the display's size,
whose access units each begin with an access unit delimiter (NAL type 9). (spec choice)

For each access unit, split it into NAL units (`split_annexb`), then:

1. Drop delimiters (9). Take any SPS (7) and PPS (8) out of the unit for the config frame.
   (reference: receivers reject frames that start with a delimiter) The video frame carries
   coded slices (types 1 to 5) only, so a key frame opens on the IDR slice. (captured
   2026-11-22: the Peugeot, given SPS and PPS ahead of the IDR, asked for a key frame every
   3 s and stayed black) The sender's `CARPLAY_KEEP_PARAMS` keeps them in the video frame
   too, for a test head unit whose recording does not decode without them. (0.1.1)
2. Until the first IDR (type 5) has been sent, drop access units without one.
3. If this unit brought SPS or PPS that differ from the last config sent, or no config was sent
   yet, first send a config frame: opcode 1, flags `0x0116` (respect timestamps, encrypted,
   bit 4, no display sleep), `params[0]` the frame timestamp of the current media clock,
   `params[1]` `encode_f32_pair(width, height)`, `params[3]` and `params[5]`
   `encode_f32_pair(0, 0)`, `params[4]` and `params[6]` `encode_f32_pair(width, height)`, body `avc_config` of the SPS and PPS. (reference)
4. Send the remaining NAL units as one video frame: opcode 0, flags 0, `params[0]` the frame
   timestamp (`media_times(...).frame`) at capture time, `marker` `0x10` if this is the first
   video frame after a config frame, body `join_avcc`. (reference)
5. If a second passes without any frame, send a keep-alive frame (opcode 2). (reference)

Flags `0x0116` (0.2.0): an iPhone sends `0x0116` on H.264 config frames to a head unit with
source version 320.14 (captured, in carjack's docs/status.md); bit 1 asks the head unit to
present frames at their timestamps. It is only right with the frame timestamps of "Timing":
before 0.2.0 they were one epoch too high, so 0.1.1 sent `0x0114`. Frame timestamps must rise
and lie near the present; a frame stamped in the past may be dropped (carjack's notes).
Whether the Peugeot plays smoothly with bit 1 set is untested (guess); `0x0114` is the
fallback.

### Feedback

Every second while streaming, `POST /feedback` on the control channel with no body. Ignore the
response body. (reference)

## Audio

Media audio inside the session (0.2.0): PCM 48 kHz, 16-bit, stereo on stream type 100, the
format the Peugeot offers for `media` there (captured). The whole section is reference
behaviour of receivers, read for behaviour, unless marked; no phone-side source sends audio to
a car, so every sender choice is a guess until a recording settles it.

### /info

`audioFormats`: array of `{type, audioType, audioOutputFormats, audioInputFormats?}`. `type` is
the stream type (100 main audio, 101 alternate audio, 102 main high audio); `audioType` a
string (`default`, `media`, `alert`, `telephony`, `speechRecognition`, `compatibility`); the
format masks use the bits of libs/airplay "Audio formats". `audioLatencies` lists the head
unit's own latencies per type and format; nothing here needs it. The Peugeot (captured):

| `type` | `audioType` | `audioOutputFormats` |
| --- | --- | --- |
| 100 | `media` | 32768: PCM 48 kHz 16-bit stereo |
| 102 | `media` | 8388608: AAC-LC 48 kHz stereo |
| 100 | `compatibility` | 32852: PCM 48 kHz stereo plus 8, 16 and 24 kHz mono |
| 101 | `compatibility` | 16384: PCM 48 kHz mono |

(and `default`, `telephony`, `speechRecognition`, `alert` entries that this spec does not use).

### choose_audio_format(params: map) -> integer or null

Input `{audio_formats, audio_type, stream_type, supported}`: the `/info` array, the wanted
`audioType` and stream type, and the sender's format bits in order of preference. Take the
first entry whose `type` and `audioType` both match; return the first bit of `supported` set
in its `audioOutputFormats`. Return null when no entry matches or no bit is set.

The sender asks for `audio_type` `media`, `stream_type` 100, `supported` `[32768]`. With null,
there is no media audio for this head unit. AAC-LC on type 102 is left for later.

### Setup

Once the phone has main audio ("Modes"), bind two UDP sockets, any ports: one to send packets
from, one as the control port. Then `SETUP /` on the control channel with:

```
{streams: [{type: 100, streamConnectionID: <id>, audioType: "media", audioFormat: 32768,
            audioLatencyMs: 75, controlPort: <local control port>, input: false,
            supportsHighAccuracyTimestamps: true, supportsRTPPacketRedundancy: false}]}
```

- `streamConnectionID`: fresh, random in 1 to 2^63 - 1, not the screen's (as for the screen).
- `audioLatencyMs`: receivers buffer this long before playing, clamped to 32 to 2000. 75
  matches the screen's `latencyMs` (spec choice).
- `input` false: output only, no microphone.
- No `spf` (samples per frame) and no `dataPort`: the reference sender leaves both out (guess
  for the Peugeot; if it refuses the SETUP, retry with `spf: 352`).

`audio_setup` in tests.yaml builds this dictionary from `{stream_connection_id, audio_format,
control_port, latency_ms?, stream_type?, audio_type?}` (defaults 75, 100, `media`); errors: an
id outside 1 to 2^63 - 1, a format that is not one bit, a port outside 1 to 65535.

The response is `{streams: [{type: 100, streamConnectionID, dataPort, controlPort?, ...}]}`.
`dataPort` is required; ignore the other keys. A non-2xx status means no audio this session.

RECORD is not sent again: it starts the session once, and the receiver refuses a second one.

### Packets

Send each packet as one UDP datagram from the sending socket to the receiver's address and
`dataPort`, sealed with libs/airplay `seal_audio_packet`:

- key: the write key of `channel_keys(screen, client, <audio streamConnectionID>)`;
- counter: from 0, one per packet;
- payload type 100, the stream type (reference; what an iPhone writes is unknown);
- SSRC 0 and marker 0 (reference);
- sequence number from 0, plus one per packet, modulo 2^16;
- timestamp in samples per channel (frames), from 0, plus 352 per packet, modulo 2^32. A
  receiver told `supportsHighAccuracyTimestamps` expects the first timestamp to be 0;
- payload: 352 frames of PCM, 1408 bytes: each sample a signed 16-bit big-endian integer,
  left then right.

352 frames per packet is the reference's PCM packet size; it keeps each datagram at 1444
bytes. Nothing is sent to the receiver's control port, and whatever arrives on the phone's
control port is read and dropped (reference: the receiver treats that port as unused).

### Feeding PCM

The audio source hands the sender 48 kHz, 16-bit, stereo, interleaved little-endian samples,
the native format of PipeWire on this laptop (spec choice: a PipeWire sink the daemon
creates, for example `carscreen-audio`, set as the default output while the car is
connected). Swap each sample to big-endian, cut the stream into 352-frame payloads, and send
them paced in real time: packet `k` leaves at start + `k` * 352 / 48000 s on the monotonic
clock, not after a fixed sleep. While the source has nothing, send silence (zero payloads) so
the timeline stays continuous (spec choice). A receiver also fills a timestamp gap with
silence, so jumping the timestamp forward after a stall is acceptable (reference).

Sound and picture are not synchronized beyond both being sent at capture time: the receiver
plays audio on arrival plus its latency (reference). Lip sync is untested (guess).

### Teardown

Stop sending, wait `audioLatencyMs` so the receiver plays what it has, then `TEARDOWN /` with
`{streams: [{type: 100}]}` (reference). Do this when main audio goes to the head unit and at the
end of the session.

## iAP2 tunnel

New in 0.2.0. Over Wi-Fi, the iAP2 link moves inside the AirPlay session, and Bluetooth ends
when the phone sends `disableBluetooth`. Until then iAP2 runs over both Bluetooth and the
tunnel; after it, the head unit disconnects every Bluetooth connection to the phone.
(reference: carjack's `iap2_tunnel.rs`, MIT or Apache-2.0)

### Transport

- Head unit to phone: `iAPSendMessage` commands on the events channel, `{type:
  "iAPSendMessage", params: {data: <data>}}`. Answer each 200 with no body at once, before
  handling the bytes, so the events channel never waits on the tunnel (carjack).
- Phone to head unit: the same command as `POST /command` on the control channel, body
  `{type: "iAPSendMessage", params: {data: <data>}}` (reference: catplay's receiver reads the
  phone's tunnel bytes from its `/command` handler; carjack sends them this way).
- The tunnel is a byte stream, not a message channel. Append each received `data` to one
  inbound buffer, in order, and run libs/iap2 `split_stream` over it; a command need not hold
  exactly one link packet. Send each outgoing link packet (or the detect answer) as one
  command, in order (spec choice).
- Start nothing on the tunnel before the head unit's first `iAPSendMessage`; head units do not
  announce it. (carjack)

The Peugeot (captured): `iAPSendMessage` with `data` `ff55 0200 ee10`, the iAP2 detect
sequence, about 150 ms after RECORD and then once a second, ten times in all; with no answer it
gives up.

### Link

Exactly as over Bluetooth, libs/iap2 "Session flow" steps 2 to 5 (carjack: the link layer runs
unchanged over the tunnel): answer the detect with the same six bytes; answer the head unit's
SYN with SYN and ACK echoing its parameters; then acknowledge, retransmit and send link
keep-alives for the rest of the session. The head unit's SYN values over the tunnel are not
captured; take whatever it sends.

### What the phone says

What an iPhone and the Toyota exchange over the tunnel is captured in libs/bluetooth "After the
tunnel exchange: device updates and subscriptions". This spec's choice: the phone plays the
iAP2 device role as over Bluetooth and runs authentication and identification (libs/bluetooth
"The iAP2 exchange" steps 3 to 5, in the order and with the certificate request form that
worked for this car over Bluetooth). It sends no CarPlayAvailability, no
RequestAccessoryWiFiConfigurationInformation and none of the step 8 updates. Every other
message is acknowledged at the link level and logged by id and parameter ids, with Wi-Fi
passphrases left out.

### disableBluetooth

The phone sends, once, `POST /command` on the control channel:

```
{type: "disableBluetooth", params: {deviceID: "<the phone's Bluetooth address>"}}
```

`deviceID` is the laptop's Bluetooth adapter address, uppercase hexadecimal pairs separated by
colons, the address sent in CarPlayAvailability (reference: the field names the phone's
address). When: after identification over the tunnel completes (the reference gives the order,
the exact point is a spec choice). If the head unit stops its detect sequence without a link,
or the tunnel exchange has not finished 15 seconds after RECORD, send it anyway (guess).

Afterwards the head unit drops every Bluetooth connection to the phone (reference). The phone
stops its Bluetooth iAP2 keep-alives and lets the RFCOMM link close; if the car is still
connected over Bluetooth 10 seconds later, disconnect it from the phone's side, keeping the
pairing (spec choice). A2DP and hands-free go with it, so "Audio" is the only sound path from then on.  The car's
phonebook sync attempts are expected to stop too (inference, untested).

`disableBluetooth` arriving from the head unit on the events channel (params `deviceID`, the
phone's address): answer 200, do the same Bluetooth cleanup, and do not send one back.
(carjack handles it this way; its head units dropped the link themselves.)

## Touch

For a `hidSendReport` whose `uuid` names a device in `/info` `hidDevices`, run `hid_touches`
(libs/airplay) on that device's `hidDescriptor` and the report. Scale each contact to the display:
`x_px = (x - x_min) * (widthPixels - 1) / (x_max - x_min)`, likewise for y, rounded to nearest.
Track `tip` per contact across reports to produce down, move and up events.

On the laptop, deliver them through a uinput multitouch device named `carscreen-touch`
sized to the display (this project's `tools/touch_rx.py` shows the ioctls; Hyprland binds that
name to the car output). (spec choice)

## Teardown

Closing the control connection ends the session; the receiver closes the rest. A sender may
first tear down the audio stream ("Audio", "Teardown") and send `TEARDOWN /` with `{streams:
[{type: 110}]}`. A `TEARDOWN /` with an empty `streams` list ends the whole session.
(reference)

## Testing

### tests.yaml

Cases for the pure functions below, in the same format as libs/airplay. Generated by
`scripts/session-ref/gen_tests.py`; never edit by hand. Cases marked (captured) use the
Peugeot's `/info` values.

| Function | `input` | `output` |
| --- | --- | --- |
| `srp_client` | map `salt` (hex), `a` (hex, big-endian), `b_pub` (hex), `password`, optional `username` (default `Pair-Setup`) | map `a_pub`, `session_key`, `client_proof`, `server_proof` (hex) |
| `timing_response` | map `request` (hex), `now` (integer) | hex |
| `ntp_from_nanos` | integer | integer |
| `media_times` | integer | map `frame`, `timing` |
| `choose_audio_format` | map as in its section | integer or null |
| `audio_setup` | map as in "Audio", "Setup" | the SETUP plist as a map |
| `modes_from_info` | `/info` `modes` as a map | state |
| `modes_apply` | map `state`, `from` (`accessory` or `controller`), `request` (a `changeModes` params map) | map `accepted` (bool), `state` |
| `modes_changed` | state | the wire view as a map |
| `modes_scenario` | map `info_modes`, `steps` | list, one entry per step |

A state is `{screen, audio, phone_call, turn_by_turn, speech}`: `screen` and `audio` are
`{user, owner, take_constraint, borrow_constraint, unborrow_constraint, borrows}`, the two
app-state values entities, and `speech` `{entity, mode}`. A refused `modes_apply` returns the
input state unchanged.

`modes_scenario` starts from `modes_from_info(info_modes)` and runs each step:

- `{event: "changeModes", request}`: the head unit's request; the entry is `{reply, send:
  null}` with `reply` the answer of "Answering changeModes";
- `{event: "start"}` (the take after RECORD), `{event: "audio"}` (taking main audio) or
  `{event: "requestUI"}`: the phone's own request from "The phone's own requests"; the entry is
  `{reply: null, send}` with `send` the `modesChanged` params, or null when refused.

Compare plists as maps: key order does not matter, integers and booleans must match.
