# iap2 specification

Version 0.1.2. (0.1.2: location information, `fffa` and `fffb`. 0.1.1: the handover step points
at the iAP2 tunnel.)

## Overview

iAP2 is the protocol an iPhone and a CarPlay head unit speak before any video
flows. Over Bluetooth it runs on an RFCOMM channel; over USB it runs on a pair
of bulk endpoints. It carries identification, authentication, and the session
setup that tells the phone where the head unit's AirPlay receiver is.

This library covers the byte formats only:

- the link layer: packets, their checksums, and splitting a byte stream into
  packets;
- the link synchronization (SYN) parameters;
- control session messages and their parameters;
- the value encodings used inside parameters.

It does not cover timers, retransmission, acknowledgement bookkeeping or the
order of messages. The section "Session flow" at the end describes those as
guidance.

### Sources

Each fact below is marked with its source:

- **(captured)**: seen in bytes recorded from a real device. The recordings are
  a CFMOTO 1000MT-X motorcycle dash (a CarPlay head unit), an aftermarket
  "AUTO BOX" CarPlay head unit, and an iPhone talking to that dash.
- **(reference)**: what the open-source reference implementation does, not
  separately confirmed on a device.
- **(spec choice)**: a rule this specification adds where the reference is
  silent or lenient. Each one says so.

Nothing here has been checked against a car yet.

## Conventions

- All multi-byte integers are big-endian (network order). (captured)
- In tests.yaml, bytes are lowercase hexadecimal strings with no separators.
  Every function that returns bytes returns them as bytes in your language;
  the tests compare their lowercase hex form.
- Text is UTF-8.
- "Error" means: raise or return an error in the language's usual way. The
  tests only check that the call fails, not the error's type or message.
- Integers in this spec are unsigned unless stated otherwise. Some values reach
  2^64 - 1; use a type that holds them (for example `BigInt` in JavaScript).

## Checksum

### checksum(data: bytes) -> integer

The iAP2 checksum of a byte sequence: add all bytes modulo 256, then take the
two's complement modulo 256. Equivalently `(256 - (sum mod 256)) mod 256`.

- The result is an integer from 0 to 255.
- The checksum of an empty sequence is 0.
- A sequence followed by its checksum always sums to 0 modulo 256.

Source: (captured).

## Link packets

### Layout

| Offset | Size | Field | Notes |
| --- | --- | --- | --- |
| 0 | 2 | start of packet | always `ff 5a` |
| 2 | 2 | length | total packet length in bytes, including both checksums |
| 4 | 1 | control | flag bits, below |
| 5 | 1 | seq | packet sequence number |
| 6 | 1 | ack | acknowledgement number |
| 7 | 1 | session_id | session the payload belongs to; 0 for link-only packets |
| 8 | 1 | header checksum | `checksum` of bytes 0 to 7 |
| 9 | n | payload | absent when n = 0 |
| 9 + n | 1 | payload checksum | `checksum` of the payload; absent when n = 0 |

So the length field is 9 for a packet with no payload, and `10 + n` for a
packet with an n-byte payload. A length of 10 is never valid: it would describe
an empty payload with a checksum. (captured: a bare acknowledgement from the
CFMOTO dash is 9 bytes with length 9)

The largest payload is 65525 bytes, because the length field is 16 bits.

### Control byte

| Bit | Mask | Flag name | Meaning |
| --- | --- | --- | --- |
| 7 | `0x80` | `syn` | link synchronization payload |
| 6 | `0x40` | `ack` | the ack field is valid |
| 5 | `0x20` | `eak` | extended acknowledgement payload |
| 4 | `0x10` | `rst` | link reset |
| 3 | `0x08` | `sleep` | device sleep |
| 2 to 0 | `0x07` | | reserved |

Flags are represented as a list of flag names. Outputs list the set flags in
the order of the table above (`syn`, `ack`, `eak`, `rst`, `sleep`), and an
empty list when none is set. Inputs may list them in any order; a name listed
twice counts once. An unknown name is an error.

Encoders write the reserved bits as 0. Decoders ignore them, but the header
checksum is always computed over the bytes as received, reserved bits included.
(spec choice: every recorded packet has them at 0, and the reference rejects a
packet whose reserved bits are set)

### encode_packet(packet: map) -> bytes

Input keys:

- `control`: list of flag names.
- `seq`, `ack`, `session_id`: integers from 0 to 255.
- `payload`: bytes, possibly empty.

Builds the packet in the layout above. Errors:

- an integer field outside 0 to 255;
- an unknown flag name;
- a payload longer than 65525 bytes.

### decode_packet(data: bytes) -> map

Decodes exactly one complete packet. Returns a map with the same keys as
`encode_packet`'s input: `control` (list of flag names in table order), `seq`,
`ack`, `session_id`, `payload` (bytes, empty when there is none).

Errors, checked in this order:

1. fewer than 9 bytes;
2. the first two bytes are not `ff 5a`;
3. the header checksum (byte 8) does not match bytes 0 to 7;
4. the length field is less than 9, or exactly 10 (spec choice: the reference
   does not reject these);
5. the data is not exactly as long as the length field says (shorter or
   longer);
6. the payload checksum does not match the payload.

### The detect sequence

Before the link starts, the head unit sends six fixed bytes and repeats them
about once a second until the phone answers with the same six bytes:

`ff 55 02 00 ee 10`

This is an iAP1 "switch to iAP2" request, not an iAP2 packet. It shares its
first byte with a packet, so only the second byte tells them apart (`55`
versus `5a`). (captured: sent by the CFMOTO dash and the AUTO BOX, over
Bluetooth at link start)

### split_stream(data: bytes) -> map

Splits a buffer received from the transport into complete frames. Input is the
bytes received so far. Output keys:

- `frames`: list of frames, in order. A frame is either `{type: "detect"}` or
  `{type: "packet", control, seq, ack, session_id, payload}` with the same
  meaning as `decode_packet`'s result.
- `skipped`: integer, the total number of bytes discarded as garbage.
- `rest`: bytes, the unconsumed tail. The caller keeps it and prepends it to
  the next bytes received.

Algorithm. Repeat:

1. **Find a start.** Find the first position p such that the byte at p is `ff`
   and the byte at p + 1 is `5a` or `55`.
   - If there is none: discard every byte except a final `ff` if the buffer
     ends with one (it may start a frame). Add the number discarded to
     `skipped`. Stop.
   - Otherwise discard the p bytes before it, add p to `skipped`, and continue.
2. **Detect.** If the buffer starts `ff 55`:
   - with fewer than 6 bytes available: if they are the start of the detect
     sequence (`ff 55`, `ff 55 02`, `ff 55 02 00` or `ff 55 02 00 ee`), stop
     and wait for more; otherwise it is an error;
   - if the first 6 bytes are the detect sequence, emit a detect frame,
     consume 6 bytes and repeat;
   - otherwise it is an error.
3. **Packet.** The buffer starts `ff 5a`:
   - with fewer than 9 bytes, stop;
   - if the header checksum does not match, it is an error, even when the rest
     of the packet has not arrived yet (reference: the header is checked as
     soon as it is complete);
   - if the length field is less than 9 or exactly 10, it is an error (spec
     choice);
   - with fewer bytes than the length field says, stop;
   - if the payload checksum does not match, it is an error;
   - otherwise emit the packet, consume `length` bytes and repeat.

When stopping, `rest` is whatever remains. An error fails the whole call: no
frames are returned. An empty input returns no frames, `skipped` 0 and an empty
`rest`.

Source: (reference). Garbage before a detect was captured on the AUTO BOX: the
reference logged 113 bytes skipped before a valid start.

## Link synchronization (SYN)

The head unit opens the link with a packet whose control flags are `syn` only,
and whose payload is the SYN parameters. The phone answers with flags `syn` and
`ack`, echoing the same parameters to accept them. (captured)

### Layout

| Offset | Size | Key | Meaning |
| --- | --- | --- | --- |
| 0 | 1 | `version` | link version, 1 |
| 1 | 1 | `max_outstanding` | packets that may be sent before an acknowledgement |
| 2 | 2 | `max_packet_length` | largest packet the sender accepts, in bytes |
| 4 | 2 | `retransmit_timeout_ms` | milliseconds before resending an unacknowledged packet |
| 6 | 2 | `cumulative_ack_timeout_ms` | milliseconds a receiver may hold an acknowledgement |
| 8 | 1 | `max_retransmissions` | resends before giving up |
| 9 | 1 | `max_cumulative_acks` | packets a receiver may hold before acknowledging; 0 means no limit |
| 10 | 3 each | `sessions` | zero or more session entries |

Each session entry is three bytes:

| Offset | Size | Key | Meaning |
| --- | --- | --- | --- |
| 0 | 1 | `id` | session id, used as `session_id` in packets |
| 1 | 1 | `type` | 0 control, 1 file transfer, 2 external accessory |
| 2 | 1 | `version` | session version |

The session ids are chosen by the head unit and differ between units: the
CFMOTO dash uses 2 for its control session, the AUTO BOX uses 1. (captured)
Never assume a value.

### encode_syn(params: map) -> bytes

Input: a map with every key in the layout above. `sessions` is a list of maps
with keys `id`, `type` and `version`. Errors: any value outside its field's
range (0 to 255 for one byte, 0 to 65535 for two).

### decode_syn(data: bytes) -> map

Returns the map described above. `type` is returned as the raw integer, even if
it is not 0, 1 or 2 (spec choice: the reference turns unknown types into 2).

Errors:

- fewer than 10 bytes;
- bytes after offset 10 that are not a multiple of 3 (spec choice: the
  reference ignores 1 or 2 trailing bytes).

## Control session messages

Packets on the control session carry one or more control messages back to back.

### Message layout

| Offset | Size | Field | Notes |
| --- | --- | --- | --- |
| 0 | 2 | start of message | always `40 40` |
| 2 | 2 | length | total message length: 6 plus all parameter lengths |
| 4 | 2 | message id | see the table in "Message ids" |
| 6 | ... | parameters | zero or more, back to back |

### Parameter layout

| Offset | Size | Field | Notes |
| --- | --- | --- | --- |
| 0 | 2 | length | total parameter length: 4 plus the data length |
| 2 | 2 | parameter id | meaning depends on the message |
| 4 | ... | data | raw bytes; see "Parameter values" |

A parameter is represented as a map `{id: integer, data: bytes}`. A message is
`{id: integer, params: list of parameters}`, parameters in wire order.

Parameter ids may repeat within a message, and the order is kept. (reference)

### encode_message(message: map) -> bytes

Builds one message. Errors:

- a message id or parameter id outside 0 to 65535;
- a parameter whose data is longer than 65531 bytes;
- a message whose total length would exceed 65535 bytes.

### decode_messages(data: bytes) -> list

Decodes a payload that holds one or more messages back to back, returning the
list of messages in order. Errors:

- empty input;
- fewer than 6 bytes left where a message should start;
- a message that does not start `40 40`;
- a message length less than 6, or longer than the bytes left;
- inside a message, fewer than 4 bytes left where a parameter should start;
- a parameter length less than 4, or reaching past the end of its message.

## Parameter values

A parameter's data is one of the following. Which one depends on the message
and parameter id; the library does not know, the caller chooses.

### encode_group(params: list) -> bytes

A group is a parameter whose data is itself a list of parameters, laid out
exactly as in a message (length, id, data, back to back). Returns the
concatenated encoded parameters. An empty list returns empty bytes. Same
errors as the parameters of `encode_message`.

### decode_group(data: bytes) -> list

Decodes a group. Errors:

- empty data (reference: an empty value is not a group);
- fewer than 4 bytes left where a parameter should start;
- a parameter length less than 4, or reaching past the end of the data.

Plain values often fail to decode as groups, but not always: decoding is not a
way to tell a string from a group. The caller must know which it expects.
(captured: the `0x4301` message nests its Wi-Fi details in group 1, while the
older `0x5703` message carries them flat)

### encode_string(text: text) -> bytes

The UTF-8 bytes of the text followed by one `00` byte. (captured)

### decode_string(data: bytes) -> text

The bytes before the first `00`, decoded as UTF-8. If there is no `00`, all
bytes are used. Bytes after the first `00` are ignored. Error: invalid UTF-8.
(reference)

### encode_uint(value: map) -> bytes

Input keys: `value` (integer) and `size` (1, 2, 4 or 8). Returns `value` as an
unsigned big-endian integer of `size` bytes. Errors: a size other than 1, 2, 4
or 8; a negative value; a value that does not fit in `size` bytes.

### decode_uint(data: bytes) -> integer

Reads an unsigned big-endian integer. The data must be exactly 1, 2, 4 or 8
bytes long; any other length is an error.

### decode_uint16_list(data: bytes) -> list

Reads a packed list of unsigned 16-bit big-endian integers, as used by the
message-id lists in `IdentificationInformation`. Errors: empty data, or an odd
number of bytes. (reference)

## Message ids

For reference, not tested. These are the ids that matter for a CarPlay session.
"HU" is the head unit (the accessory), "phone" is the device.

| Id | Name | Sent by |
| --- | --- | --- |
| `1d00` | StartIdentification | phone |
| `1d01` | IdentificationInformation | HU |
| `1d02` | IdentificationAccepted | phone |
| `1d03` | IdentificationRejected | phone |
| `aa00` | RequestAuthenticationCertificate | phone |
| `aa01` | AuthenticationCertificate | HU |
| `aa02` | RequestAuthenticationChallengeResponse | phone |
| `aa03` | AuthenticationResponse | HU |
| `aa04` | AuthenticationFailed | phone |
| `aa05` | AuthenticationSucceeded | phone |
| `aa06` | AccessoryAuthenticationSerialNumber | HU |
| `4e09` | DeviceInformationUpdate | phone |
| `4e0a` | DeviceLanguageUpdate | phone |
| `4e0b` | DeviceTimeUpdate | phone |
| `4e0c` | DeviceUUIDUpdate | phone |
| `4e0d` | WirelessCarPlayUpdate | phone |
| `4e0e` | DeviceTransportIdentifierNotification | phone |
| `4300` | CarPlayAvailability | phone |
| `4301` | CarPlayStartSession | HU |
| `5702` | RequestAccessoryWiFiConfigurationInformation | phone |
| `5703` | AccessoryWiFiConfigurationInformation | HU |
| `5000` / `5002` | Start / StopNowPlayingUpdates | HU |
| `5001` | NowPlayingUpdate | phone |
| `4154` / `4156` | Start / StopCallStateUpdates | HU |
| `4155` | CallStateUpdate | phone |
| `4157` / `4159` | Start / StopCommunicationsUpdates | HU |
| `4158` | CommunicationsUpdate | phone |
| `4170` / `4172` | Start / StopListUpdates (recent calls, favourites) | HU |
| `4171` | ListUpdate | phone |
| `4c00` / `4c02` | Start / StopMediaLibraryInformation | HU |
| `4c01` | MediaLibraryInformation | phone |
| `4c03` / `4c05` | Start / StopMediaLibraryUpdates | HU |
| `4c04` | MediaLibraryUpdate | phone |
| `5200` / `5203` | Start / StopRouteGuidanceUpdates | HU |
| `5201` / `5202` | RouteGuidanceUpdate / RouteGuidanceManeuverUpdate | phone |
| `6800` | StartHID (a HID component on the phone side) | HU |
| `fffa` / `fffc` | Start / StopLocationInformation | phone |
| `fffb` | LocationInformation | HU |
| `7e00` | StartUSBHostMode | (wired, not yet observed) |
| `7e01` | USBModeNotification | (wired, not yet observed) |
| `7e02` | StopUSBHostMode | (wired, not yet observed) |

### Known parameters

All (captured) unless marked.

- `4e09` DeviceInformationUpdate: parameter 0, the device name as a string.
- `4e0a` DeviceLanguageUpdate: parameter 0, a language code string such as
  `en`.
- `4e0b` DeviceTimeUpdate: parameter 0, Unix seconds as an 8-byte uint;
  parameter 1, minutes east of UTC as a 2-byte uint; parameter 2, a daylight
  saving flag as a 1-byte uint.
- `4e0d` WirelessCarPlayUpdate: parameter 0, 1-byte uint, 1 when active.
- `aa02` RequestAuthenticationChallengeResponse: parameter 0, a random
  challenge: 32 bytes for an elliptic-curve certificate, 20 otherwise
  (reference).
- `4300` CarPlayAvailability: group 0 for the wired (USB) bearer and group 1
  for the wireless (Bluetooth) bearer. In each group, parameter 0 is a 1-byte
  uint (1 available, 0 not) and parameter 1 a string: a USB identifier for
  wired, the phone's Bluetooth address for wireless.
- `4301` CarPlayStartSession: group 1 holds the head unit's Wi-Fi: parameter 0
  SSID (string), 1 passphrase (string), 2 channel (1-byte uint), 3 the AirPlay
  receiver's IPv6 link-local address (string). At the top level: parameter 2
  the AirPlay port (4-byte uint, 7000 seen), 3 a MAC address (string), 4 the
  head unit's HomeKit pairing id (string, a UUID), 5 a version (string).
- `5703` AccessoryWiFiConfigurationInformation: flat, parameter 1 SSID
  (string), 2 passphrase (string). (reference)
- `4e0c` DeviceUUIDUpdate: parameter 0, a UUID string. `4e0e`
  DeviceTransportIdentifierNotification: parameter 0 the Bluetooth address
  (string, lower case), parameter 1 a device identifier (string, 24 upper-case
  hex digits). (captured: the iPhone sends both to the Toyota over Bluetooth
  and over the tunnel, 2026-11-24, 57 bytes; the reference describes
  parameter 1 as a USB identifier.)

The car's subscriptions, which arrive over the AirPlay tunnel once a wireless
session is up (iPhone log with the Toyota, 2026-11-24; names from reference
message tables). A "wanted list" is a run of empty parameters, one per field
the head unit wants. Empty answers marked (guess) are what a phone with
nothing to report should send; none is tested on a car yet.

- `4154` StartCallStateUpdates: a wanted list. `4155` CallStateUpdate with no
  call: only parameter 2, status, 1-byte uint 0 (idle); the whole message is
  `40 40 00 0b 41 55 00 05 00 02 00`. Sent once per `4154`.
- `4157` StartCommunicationsUpdates: a wanted list. `4158`
  CommunicationsUpdate: 0 signal strength, 1 registration status, 2 airplane
  mode, 4 carrier name (string), 5 to 8 capability flags, 9 mute, 10 call
  count, 11 voicemail count, 12 calls can be started, 13 to 17 more flags (all
  1-byte uints but 4). The iPhone's: 0 = 2, 1 = 5, 2 = 0, 5 to 8 = 1, 9 to
  11 = 0, 12 = 1, 13 to 17 = 0 (captured).
- `5000` StartNowPlayingUpdates: parameter 0 the wanted media-item fields,
  parameter 1 the wanted playback fields. `5001` NowPlayingUpdate: group 0 the
  item, group 1 the playback state (0 status, 1 elapsed ms, 2 queue index, 3
  queue count, 5 shuffle, 6 repeat, 7 app name, 12 rate times 100, 16 bundle
  id). The iPhone answers at once, then about every second while playing.
- `4170` StartListUpdates: group 1 the wanted recent-call fields, group 6 the
  wanted favourite fields. `4171` ListUpdate: 0 recents available, 2 recents
  count, repeated group 1 per entry; 5 favourites available, 7 favourites
  count, repeated group 6 per entry. Empty answer (guess): available 1, count
  0, no entries.
- `4c00` StartMediaLibraryInformation (no parameters). `4c01`
  MediaLibraryInformation: a repeated group 0 per library (0 name, 1 library
  id, 2 type: 0 local, 2 radio). The iPhone sends one with no parameters first.
- `4c03` StartMediaLibraryUpdates, one per library: 0 library id, 1 last known
  revision (string), then wanted lists. `4c04` MediaLibraryUpdate: 0 library
  id, 1 new revision (string), 7 progress (100 when done). The iPhone sends
  several small ones per library: 0 with 8 (1 byte), 0 with 9 (1 byte), then 0
  with item or playlist data (4, 3 or an empty 6), 1 and 7 = 100 (captured).
  It only gets `4c03`s for libraries its second `4c01` listed.
- `6800` StartHID: 0 component id, 1 vendor id, 2 product id, 3 country code,
  4 a HID report descriptor (the Toyota's: media buttons). The iPhone does not
  answer it.

Location, which the phone asks for and the head unit sends (iPhone logs with the Peugeot and
the Toyota, 2026-11-24, over the AirPlay tunnel; both cars list `fffb` among the messages they
send and `fffa` and `fffc` among those they accept):

- `fffa` StartLocationInformation: the iPhone's, 50 bytes, byte for byte the same to both
  cars: `40 40 00 32 ff fa`, then parameter 0 = 20 (4 bytes), parameter 1 empty, `8001` = 250
  (4 bytes), parameter 2 empty, `8002` = 250 (4 bytes), parameter 4 empty, `8004` = 20 (4
  bytes) (captured). The empty parameters 1, 2 and 4 are a wanted list; the head units
  answer with `GGA`, `RMC` and `PASCD` sentences, so 1 is probably GGA, 2 RMC and 4 the
  vehicle speed sentence. What the `800x` values and parameter 0 mean (rates or intervals)
  is not known (guess: ignore them, send them as captured).
- `fffb` LocationInformation: one or more NMEA 0183 sentences, each a string parameter
  (`$...*hh`, no line ending). The Peugeot sends one sentence per message, about one `GGA`,
  one `RMC` and one `PASCD` per second (messages of 88, 85 and 49 bytes); the Toyota sends the
  three in one 214-byte message per second (captured). Read every string parameter and split
  it on line breaks, so either shape works.
- `fffc` StopLocationInformation: no parameters, 6 bytes (captured).
- `PASCD` is not a standard NMEA sentence. Seen: `$PASCD,28676.526,C,P,0,1,0.00,0.000*69`
  (Peugeot, parked) and `$PASCD,64788.332,C,N,0,1,0.00,0.000*7C` (Toyota, parked). Guess:
  a timestamp in seconds, a sensor type, the gear (P park, N neutral), a flag, a count of
  samples, then per sample a time offset and a speed in m/s.

## Testing

tests.yaml holds the conformance cases. Its top-level keys are `version` and
one key per function. Each case has a `name`, an `input`, and either an
`output` or `error: true` (the call must fail).

Input mapping per function:

| Function | `input` | `output` |
| --- | --- | --- |
| `checksum` | hex string | integer |
| `encode_packet` | map: `control`, `seq`, `ack`, `session_id`, `payload` (hex) | hex string |
| `decode_packet` | hex string | map as for `encode_packet` |
| `split_stream` | hex string | map: `frames`, `skipped`, `rest` (hex); packet frames carry `payload` as hex |
| `encode_syn` | map as in the SYN layout | hex string |
| `decode_syn` | hex string | map as in the SYN layout |
| `encode_message` | map: `id`, `params` (list of `{id, data}` with `data` as hex) | hex string |
| `decode_messages` | hex string | list of messages, `data` as hex |
| `encode_group` | list of `{id, data}` | hex string |
| `decode_group` | hex string | list of `{id, data}` |
| `encode_string` | string | hex string |
| `decode_string` | hex string | string |
| `encode_uint` | map: `value`, `size` | hex string |
| `decode_uint` | hex string | integer |
| `decode_uint16_list` | hex string | list of integers |

Compare outputs as whole values: every key of a map, lists in order. Convert
bytes to lowercase hex before comparing. Cases whose name ends in
`(captured)` use bytes recorded from a device.

## Session flow (guidance, not tested)

What a working phone does, from the recordings. Out of scope for the tests.

1. **Transport.** Over Bluetooth the head unit opens an RFCOMM channel to the
   phone's iAP2 service. Over USB the transport is the iAP2 interface's bulk
   endpoints (not yet observed by this project).
2. **Detect.** The head unit sends `ff 55 02 00 ee 10` about once a second. The
   phone answers with the same six bytes.
3. **SYN.** The head unit sends a `syn` packet with its parameters. The phone
   answers `syn` + `ack`, echoing the parameters, with `ack` set to the head
   unit's SYN `seq`. The head unit answers with a bare `ack` packet. The echoed
   numbers bind the phone: with `max_outstanding` 1 it must wait for each
   acknowledgement before sending the next data packet.
4. **Sequence numbers.** Each data packet takes the next `seq` (mod 256).
   Bare acknowledgements reuse the last data packet's `seq` instead of taking a
   new one. Link-only packets use `session_id` 0. The reference starts its
   `seq` at `0x9d`.
5. **Acknowledging.** Acknowledge each received data packet, either in a bare
   `ack` packet or by setting `ack` on the next outgoing packet, within the
   cumulative acknowledgement timeout.
6. **Identification.** On the control session id from the SYN: phone sends
   StartIdentification, head unit replies IdentificationInformation (its name,
   and the message ids it sends and accepts), phone sends
   IdentificationAccepted.
7. **Authentication.** The phone requests the head unit's certificate serial,
   then the certificate, and sends a challenge: 32 bytes for an
   elliptic-curve certificate, 20 bytes otherwise. The head unit answers with
   a signature from its MFi chip; the phone sends AuthenticationSucceeded.
   Only the head unit holds key material. The phone side needs none. Details
   in libs/bluetooth.
8. **CarPlay start.** Over Bluetooth the phone sends CarPlayAvailability; the
   head unit answers CarPlayStartSession with its Wi-Fi details and AirPlay
   address. DeviceTimeUpdate, DeviceLanguageUpdate and WirelessCarPlayUpdate
   follow the first Wi-Fi details (libs/bluetooth). Some head
   units use the older RequestAccessoryWiFiConfigurationInformation instead;
   the head unit's IdentificationInformation lists which ids it accepts. The
   head unit may repeat CarPlayStartSession; a real iPhone only acknowledges
   the repeat.
9. **Handover.** The phone joins the Wi-Fi network and connects to the AirPlay
   receiver. iAP2 then starts again inside the AirPlay session, as a byte
   stream carried by `iAPSendMessage` commands, beginning with the same detect
   sequence. Every format here applies unchanged. libs/session "iAP2 tunnel"
   has the transport.

Observed link parameters (captured):

| | CFMOTO dash | AUTO BOX |
| --- | --- | --- |
| `max_outstanding` | 1 | 127 |
| `max_packet_length` | 4096 | 65535 |
| `retransmit_timeout_ms` | 1000 | 2000 |
| `cumulative_ack_timeout_ms` | 500 | 1000 |
| `max_retransmissions` | 15 | 30 |
| `max_cumulative_acks` | 0 | 6 |
| control session id | 2 | 1 |
