# airplay specification

Version 0.3.0. (0.3.0 added audio packets and the audio format bits. 0.2.0 renamed the `side`
values of `channel_keys` to `client` and `server`.)

## Overview

Once iAP2 has told the phone where the head unit's AirPlay receiver is, the phone (the
sender) opens TCP connections to it, pairs, and streams the screen as H.264. The head unit
sends touches back as USB HID reports. This library covers the pure byte formats of the
sender side:

- TLV8, the type-length-value format of the pairing messages;
- key derivation and nonces for the encrypted channels;
- the encrypted framing on the control and events channels;
- the screen stream: its 128-byte frame header and encrypted video frames;
- audio packets: encrypted RTP over UDP, and the bits that name audio formats;
- H.264 conversions between Annex B (what encoders emit), AVCC (what the stream carries) and
  the decoder configuration record;
- reading the head unit's HID report descriptors and touch reports.

It does not cover sockets, RTSP requests, the pairing exchanges (pair-setup, pair-verify,
MFi-SAP), timing or the order of messages. "Session flow" at the end describes those as
guidance.

### Sources

Each fact is marked with its source:

- **(standard)**: a published standard: HomeKit Accessory Protocol for TLV8, RFC 5869 for
  HKDF, RFC 8439 for ChaCha20-Poly1305, ITU-T H.264 Annex B and ISO/IEC 14496-15 for the
  H.264 formats, USB HID 1.11 for report descriptors.
- **(captured)**: seen in bytes recorded from a real device: the HID descriptors of a CFMOTO
  1000MT-X motorcycle dash (a CarPlay head unit), and H.264 output of this project's own
  laptop encoder (VA-API on a Radeon 840M).
- **(reference)**: what open-source CarPlay implementations do, not yet confirmed against a
  recording of an iPhone with a car.
- **(spec choice)**: a rule this specification adds where the sources are silent or vary.

Nothing here has been checked against a car yet.

## Conventions

- In tests.yaml, bytes are lowercase hexadecimal strings with no separators. Functions that
  return bytes return them as bytes in your language; the tests compare their lowercase hex.
- Byte order is stated per field. AirPlay framing is little-endian; H.264 lengths are
  big-endian.
- "Error" means: raise or return an error in the language's usual way. The tests only check
  that the call fails.
- Text is UTF-8. Counters and stream ids reach 2^64 - 1; use a type that holds them.
- A key is exactly 32 bytes. A wrong-sized key is an error everywhere.

## TLV8

A TLV8 item is a type byte, a length byte (0 to 255) and that many value bytes. Items follow
each other with nothing in between. (standard)

### tlv8_encode(items: list) -> bytes

Each item is `{type, value}`, `type` 0 to 255 (else error), `value` bytes.

- An empty value is written as one item of length 0.
- A value longer than 255 bytes is split into consecutive items of the same type: 255-byte
  chunks, then the remainder. A value of exactly 255 * n bytes gives n full items and no empty
  item after them. (standard)
- Two separate items of the same type must not touch, or a reader joins them. Callers put a
  separator between them (type `0xff`, empty value). The encoder does not insert one.

### tlv8_decode(data: bytes) -> list

Read items in order. When an item follows a 255-byte item of the same type, its value is
appended to that item instead of starting a new one (a fragment). Any other item starts a new
entry, including one of the same type after a shorter item. Separator items are returned like
any other. (standard)

The reference joins every item of the same type, adjacent or not. This spec follows the
standard.

Errors: a type byte with no length byte; a length that runs past the end.

## Keys and nonces

### hkdf_sha512(salt: text, ikm: bytes, info: text, length: integer = 32) -> bytes

HKDF (extract then expand) with SHA-512, as in RFC 5869. `salt` and `info` are used as their
UTF-8 bytes. `length` is 1 to 16320; anything else is an error. Every key in this protocol uses
32 bytes. (standard)

Known salt and info pairs, for the pairing exchanges (reference):

| Purpose | Salt | Info |
| --- | --- | --- |
| pair-verify session key | `Pair-Verify-Encrypt-Salt` | `Pair-Verify-Encrypt-Info` |
| pair-setup encryption | `Pair-Setup-Encrypt-Salt` | `Pair-Setup-Encrypt-Info` |
| pair-setup controller signing | `Pair-Setup-Controller-Sign-Salt` | `Pair-Setup-Controller-Sign-Info` |
| pair-setup accessory signing | `Pair-Setup-Accessory-Sign-Salt` | `Pair-Setup-Accessory-Sign-Info` |

### channel_keys(params: map) -> map

Derives the two keys of one encrypted TCP connection from the pairing's 32-byte shared secret.

Input: `shared_secret` (32 bytes), `channel` (`control`, `events` or `screen`), `side`
(`client` or `server`), and for `screen` only, `stream_connection_id` (0 to 2^64 - 1).
Output: `{read_key, write_key}`.

| Channel | Salt | First info | Second info |
| --- | --- | --- | --- |
| `control` | `Control-Salt` | `Control-Read-Encryption-Key` | `Control-Write-Encryption-Key` |
| `events` | `Events-Salt` | `Events-Read-Encryption-Key` | `Events-Write-Encryption-Key` |
| `screen` | `DataStream-Salt` + id in decimal | `DataStream-Input-Encryption-Key` | `DataStream-Output-Encryption-Key` |

Each key is `hkdf_sha512(salt, shared_secret, info, 32)`. The `client` reads with the first key
and writes with the second; the `server` does the opposite, so each side's write key is the
other's read key. (reference, checked byte for byte against the reference's codecs)

Which side is the client depends on the channel's request direction, not on who opened the TCP
connection: on `control` the phone sends requests and is the client; on `events` the head unit
sends requests and is the client, so the phone is the server even though the phone opens that
connection; on `screen` the phone is the client. The decimal id has no leading zeros or sign:
id 0 gives `DataStream-Salt0`.

Errors: unknown channel or side; a missing or out-of-range stream id for `screen`; a secret
that is not 32 bytes.

The `screen` row is the derivation for every data stream, audio included: an audio stream
uses `channel_keys(screen, client, id)` with its own `streamConnectionID`. There is no separate
`audio` channel name. (reference)

### nonce(counter: integer) -> bytes

The 12-byte ChaCha20-Poly1305 nonce: four zero bytes, then `counter` as 8 bytes
little-endian. `counter` is 0 to 2^64 - 1, else error. (reference)

Every encrypted channel keeps two counters, one per direction, both starting at 0. Each
encrypted frame uses the current counter and then increments it.

## Encrypted channel frames

The control channel (RTSP requests from the phone) and the events channel switch to this
framing once pair-verify finishes. (reference)

A frame is:

| Bytes | Field |
| --- | --- |
| 2 | plaintext length `n`, little-endian |
| `n` | ciphertext |
| 16 | Poly1305 tag |

The ciphertext and tag are ChaCha20-Poly1305 (RFC 8439) of the plaintext with the
direction's key, `nonce(counter)`, and the two length bytes as the additional data.
(reference)

### seal_frames(params: map) -> map

Input: `key`, `counter`, `plaintext` (bytes), `max_chunk` (1 to 65535, default 1024; else
error). Output: `{data, counter}` where `counter` is the next unused counter.

Split the plaintext into chunks of at most `max_chunk` bytes and seal each as one frame, in
order, with consecutive counters. Empty plaintext gives empty data and leaves the counter
alone.

The default 1024 is the standard HomeKit limit. (spec choice; the reference sends up to 1422,
which is 1440 minus the 18 bytes of overhead, and its reader accepts up to that.)

### open_frames(params: map) -> map

Input: `key`, `counter`, `data` (bytes received so far). Output: `{plaintext, counter, rest}`.

Open every complete frame at the start of `data`, in order, with consecutive counters, and
return their plaintexts joined. A trailing incomplete frame (fewer than `2 + n + 16` bytes
left) is returned untouched as `rest` and does not use a counter. A frame with `n` = 0 is
valid. Any length up to 65535 is accepted.

Errors: a frame whose tag does not verify (wrong key, wrong counter or altered bytes). A
caller must close the connection on this error; the counters are no longer in step.

## Screen stream

The screen connection carries a sequence of frames, each a 128-byte header followed by
`body_size` bytes. (reference)

### Header layout

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | `body_size`, little-endian |
| 4 | 1 | `opcode` |
| 5 | 1 | `marker` |
| 6 | 2 | `flags`, little-endian |
| 8 | 120 | `params`: 15 slots of 8 bytes |

Opcodes (reference):

| Value | Meaning | Body |
| --- | --- | --- |
| 0 | video frame | AVCC access unit, encrypted |
| 1 | video config | `avc_config` record, in the clear |
| 2 | keep-alive | none |
| 3 | force key frame | none |
| 4 | ignore | any |
| 5 | keep-alive with body | binary property list of sender statistics |

Flags (reference): bit 0 show HUD, bit 1 respect timestamps, bit 2 encrypted, bit 3 use format
description (HEVC config only), bit 4 unknown but set by an iPhone on config frames, bit 5
suspended, bit 6 clear screen, bit 7 interesting frame, bit 8 no display sleep.

Params used by a sender (reference):

- `params[0]`: on video and config frames, the frame's presentation time as an unsigned
  64-bit little-endian value on the session's media clock (see "Session flow").
- On config frames: `params[1]` is the encoded width and height as a float pair;
  `params[3]` and `params[5]` the view origin, `params[4]` and `params[6]` the view size, each
  a float pair (an iPhone writes the same rectangle into both pairs).
- On keep-alive-with-body frames: `params[14]` is the float pair (0, body length).
- `marker` is `0x10` on the first video frame after a config frame and 0 otherwise.

### encode_screen_header(header: map) -> bytes

Input keys: `opcode` (0 to 255, required), `body_size` (0 to 2^32 - 1, default 0), `marker`
(0 to 255, default 0), `flags` (0 to 65535, default 0), `params` (list of up to 15 slots of
exactly 8 bytes, default empty; missing trailing slots are zero). Returns the 128 bytes.

Errors: any value out of range, more than 15 params, a param that is not 8 bytes.

### decode_screen_header(data: bytes) -> map

`data` must be exactly 128 bytes, else error. Returns all five keys, with `params` always
holding 15 slots. An unknown opcode is returned as its number.

### encode_f32_pair(pair: map) -> bytes

Input `{a, b}`. Returns `a` then `b`, each an IEEE 754 single-precision float, little-endian.
The tests only use values that single precision holds exactly.

### decode_f32_pair(data: bytes) -> map

The inverse. `data` must be 8 bytes, else error.

### seal_screen_frame(params: map) -> map

Input: `key`, `counter`, `header` (as for `encode_screen_header`; its `body_size` is ignored),
`payload` (bytes). Output `{data, counter}`.

- Video frames (opcode 0) are encrypted. Set `body_size` to the payload length plus 16, encode
  the header, then append the ChaCha20-Poly1305 ciphertext and tag of the payload under `key`
  and `nonce(counter)`, with the 128 header bytes as the additional data. The counter
  increments by one. (reference)
- Every other opcode is sent in the clear: `body_size` is the payload length, the payload
  follows the header unchanged, and the counter does not change. This includes config frames,
  even though they carry the encrypted flag. (reference)

### open_screen_frame(params: map) -> map

Input: `key`, `counter`, `data` (bytes received so far). Reads one frame from the start of
`data`.

- If `data` is shorter than 128 bytes, or shorter than 128 + `body_size`, return
  `{complete: false, counter, rest: data}`.
- Otherwise return `{complete: true, header, payload, counter, rest}`: `header` as decoded
  (with `body_size` as on the wire), `payload` the body (decrypted for opcode 0), `counter` the
  next counter, `rest` the bytes after this frame.

Errors: `body_size` above 4 MiB (4194304; spec choice, matching the reference reader); a video
frame whose body is shorter than 16 bytes; a tag that does not verify.

## Audio packets

Audio streams run over UDP, one RTP packet per datagram, encrypted with ChaCha20-Poly1305.
(reference: two independent receivers read for behaviour use this layout)

### Layout

| Bytes | Field |
| --- | --- |
| 12 | RTP header, in the clear |
| `n` | ciphertext of the payload |
| 16 | Poly1305 tag |
| 8 | the nonce counter, little-endian |

RTP header (RFC 3550, big-endian):

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 1 | `0x80`: version 2, no padding, no extension, no CSRC |
| 1 | 1 | marker in bit 7, payload type in bits 0 to 6 |
| 2 | 2 | sequence number |
| 4 | 4 | timestamp |
| 8 | 4 | SSRC |

Encryption: the key is the stream's write key; the 12-byte nonce is `nonce(counter)`; the
additional data is the 8 header bytes from offset 4 to 11 (timestamp and SSRC). The version,
marker, payload type and sequence number are not authenticated. The sender's counter starts at
0 for each stream and increments per packet, and the packet carries it in its last 8 bytes, so
the receiver needs no running counter. (reference)

A packet is at most 1500 bytes, so the payload is at most 1464 bytes. (reference: the receiver
read for behaviour drops longer packets)

What goes in the header for CarPlay media is in libs/session "Audio".

### seal_audio_packet(params: map) -> map

Input: `key`, `counter`, `header` (`payload_type` 0 to 127, `seq` 0 to 65535, `timestamp` 0 to
2^32 - 1, optional `ssrc` 0 to 2^32 - 1, default 0, optional `marker`, default false),
`payload` (bytes, not empty). Output `{data, counter}`, `counter` being the next one.

Errors: a field out of range; an empty payload; a packet over 1500 bytes; a wrong-sized key.

### open_audio_packet(params: map) -> map

Input: `key`, `data` (one datagram). Output `{header, payload, counter}`: `header` with all five
fields, `payload` decrypted, `counter` the value from the packet's last 8 bytes.

Errors: 36 bytes or fewer (no payload); over 1500 bytes; a version other than 2; a tag that does
not verify.

## Audio formats

A head unit's `/info` names the formats it takes as a bit mask, one bit per format, in
`audioFormats` entries (libs/session "Audio"). (reference; the bit meanings were read for
behaviour from one receiver, and a second, independent table agrees)

| Bit | Value | Format |
| --- | --- | --- |
| 2, 3 | 4, 8 | PCM 8000 Hz 16-bit: mono, stereo |
| 4, 5 | 16, 32 | PCM 16000 Hz 16-bit: mono, stereo |
| 6, 7 | 64, 128 | PCM 24000 Hz 16-bit: mono, stereo |
| 8, 9 | 256, 512 | PCM 32000 Hz 16-bit: mono, stereo |
| 10, 11 | 1024, 2048 | PCM 44100 Hz 16-bit: mono, stereo |
| 12, 13 | 4096, 8192 | PCM 44100 Hz 24-bit: mono, stereo |
| 14, 15 | 16384, 32768 | PCM 48000 Hz 16-bit: mono, stereo |
| 16, 17 | 65536, 131072 | PCM 48000 Hz 24-bit: mono, stereo |
| 18 to 21 | 2^18 to 2^21 | ALAC stereo: 44100 Hz 16-bit, 44100 Hz 24-bit, 48000 Hz 16-bit, 48000 Hz 24-bit |
| 22, 23 | 2^22, 2^23 | AAC-LC stereo: 44100 Hz, 48000 Hz |
| 24, 25 | 2^24, 2^25 | AAC-ELD stereo: 44100 Hz, 48000 Hz |
| 26, 27 | 2^26, 2^27 | AAC-ELD mono: 16000 Hz, 24000 Hz |
| 28 to 30 | 2^28 to 2^30 | Opus mono: 16000, 24000, 48000 Hz |
| 31, 32 | 2^31, 2^32 | AAC-ELD mono: 44100 Hz, 48000 Hz |

Bits 0 and 1 name no format here. PCM samples travel big-endian, channels interleaved (left
then right). (reference)

### audio_format(value: integer) -> map

Input: a mask with exactly one bit set. Output `{codec, sample_rate, bits, channels}`, `codec`
one of `pcm`, `alac`, `aac-lc`, `aac-eld`, `opus`, and `bits` null for the compressed codecs
other than ALAC. Errors: zero or more than one bit set; a bit not in the table.

## H.264

The screen stream carries H.264 as AVCC: each NAL unit prefixed by its length. Encoders such as
GStreamer's emit Annex B: NAL units separated by start codes. (standard)

### split_annexb(data: bytes) -> list

Returns the NAL units of an Annex B byte stream, in order, without start codes.

- A start code is `00 00 01`. The zero bytes before it (as in `00 00 00 01`) belong to it.
- The stream may begin with any number of zero bytes, which must be followed by `01` with at
  least two zeros before it; otherwise error.
- A NAL unit runs from after a start code to the next start code or the end. Trailing zero
  bytes are removed (a NAL unit never ends in a zero byte). Empty NAL units are dropped.
- Emulation prevention bytes (`00 00 03`) are part of the NAL unit and stay.
- Empty input, or input of only zero bytes, gives an empty list.

### join_avcc(nals: list) -> bytes

Each NAL unit prefixed with its length as 4 bytes big-endian, concatenated. An empty NAL unit
is an error. (standard; 4-byte lengths are a spec choice matching the config record below)

### split_avcc(data: bytes) -> list

The inverse of `join_avcc` for 4-byte lengths. Errors: fewer than 4 bytes left for a length; a
length of 0; a length past the end.

### avc_config(params: map) -> bytes

Builds the AVC decoder configuration record (ISO/IEC 14496-15) that a config frame carries.
Input `{sps: list, pps: list}`.

| Bytes | Value |
| --- | --- |
| 1 | 1 (configuration version) |
| 3 | bytes 1, 2 and 3 of the first SPS (profile, compatibility flags, level) |
| 1 | `0xff`: reserved bits and 4-byte NAL lengths |
| 1 | `0xe0` + number of SPS |
| per SPS | 2-byte big-endian length, then the SPS |
| 1 | number of PPS |
| per PPS | 2-byte big-endian length, then the PPS |

No extension fields are added for High profiles. (spec choice; the reference does the same.
To check against an iPhone recording.)

Errors: no SPS; more than 31 SPS or 255 PPS; a first SPS shorter than 4 bytes; an empty or
over-65535-byte NAL unit.

### parse_avc_config(data: bytes) -> map

Returns `{profile, compatibility, level, length_size, sps, pps}`, with `length_size` 1 to 4
from the low two bits of byte 4. Bytes after the last PPS are ignored. Errors: version other
than 1; fewer than 7 bytes; any length running past the end.

## HID

The head unit declares each input device (touchscreen, knobs, buttons) as a USB HID report
descriptor, then sends reports. The phone reads the descriptor to find where each value sits in
a report. (standard for the format, reference for the transport)

### hid_input_fields(descriptor: bytes) -> list

Parses a report descriptor and returns its input fields, in order.

Items: each starts with a prefix byte. Bits 0 and 1 give the data size (0, 1, 2 or 4 bytes for
codes 0 to 3), bits 2 and 3 the type (0 main, 1 global, 2 local), bits 4 to 7 the tag. Data is
little-endian. The prefix `0xfe` starts a long item: a data size byte, a tag byte, then that
many data bytes; skip it. (standard)

State:

- Global items (persist until changed): usage page (tag 0), logical minimum (1, signed),
  logical maximum (2), report size in bits (7), report id (8), report count (9), push (10:
  save all globals on a stack), pop (11: restore them).
- Local items (cleared after every main item): usage (0), usage minimum (1), usage maximum (2).
  A 4-byte usage carries its own page in its upper 16 bits. A shorter one takes the usage page
  current when the usage item is read. (spec choice)
- Main items: collection (10) opens a collection; end collection (12) closes one; input (8)
  defines fields; output (9) and feature (11) define none and do not move input offsets.

Logical maximum: read it as signed (same width as its data). If that is below the logical
minimum, read it as unsigned instead. So `25 ff` after a minimum of 0 means 255. (spec choice,
common practice)

Each input item covers `report count` values of `report size` bits, packed from the current bit
offset of its report id; the offset then advances by count times size. Bit offsets count from
the first byte after the report id byte, starting at 0 for each report id. If bit 0 of the
input item's data is set (constant) or bit 1 is clear (array), the item only advances the
offset. Otherwise it yields one field per value:

`{report_id, usage_page, usage, bit_offset, bit_size, logical_min, logical_max, relative,
collection}`

- Usages are the usage items in order, then the usage minimum to maximum range. Value `k` takes
  usage `k`; if there are fewer usages than values, the last one repeats; with none, usage 0
  on the current page.
- `report_id` is 0 when the descriptor declares none.
- `relative` is bit 2 of the input item's data.
- `collection` is the index of the innermost open collection, counting collection items from
  0 in descriptor order, or -1 outside any collection.

Errors: an item whose data runs past the end; end collection with none open; pop with nothing
pushed.

### hid_read(params: map) -> integer or null

Input `{report: bytes, field: map}` with `field` as returned above. If the field has a report
id, the report's first byte must equal it, else return null; the field's bits then start at
byte 1. Read `bit_size` bits (1 to 32) starting at `bit_offset`, taking the report as one
little-endian number. If `logical_min` is negative, sign-extend the value. Errors: the report
is too short for the field, or `bit_size` is outside 1 to 32.

### hid_touches(params: map) -> list

Input `{descriptor, report}`. Groups the descriptor's input fields by `collection` and returns
one contact per collection that has both an X field (usage page 1, usage `0x30`) and a Y field
(page 1, usage `0x31`), in collection order:

`{tip, x, y, x_min, x_max, y_min, y_max}`

- `tip` is true when the collection's tip switch (page `0x0d`, usage `0x42`) or touch (page
  `0x0d`, usage `0x33`) field reads nonzero. With neither field, `tip` is true. The CFMOTO dash
  uses `0x33`. (captured)
- `x` and `y` are the raw values; the ranges let the caller scale them to its screen.
- Contacts whose report id does not match the report are left out.

## Testing

tests.yaml holds the conformance cases. Its top-level keys are `version` and one key per
function. Each case has a `name`, an `input`, and either an `output` or `error: true`.

| Function | `input` | `output` |
| --- | --- | --- |
| `tlv8_encode` | list of `{type, value}` | hex |
| `tlv8_decode` | hex | list of `{type, value}` |
| `hkdf_sha512` | map `salt`, `ikm` (hex), `info`, optional `length` | hex |
| `channel_keys` | map as in its section | map, keys as hex |
| `nonce` | integer | hex |
| `seal_frames` | map `key`, `counter`, `plaintext`, optional `max_chunk` | map `data`, `counter` |
| `open_frames` | map `key`, `counter`, `data` | map `plaintext`, `counter`, `rest` |
| `encode_screen_header` | header map, `params` as hex | hex |
| `decode_screen_header` | hex | header map, all keys |
| `encode_f32_pair` | map `a`, `b` | hex |
| `decode_f32_pair` | hex | map `a`, `b` |
| `seal_screen_frame` | map `key`, `counter`, `header`, `payload` | map `data`, `counter` |
| `open_screen_frame` | map `key`, `counter`, `data` | map as in its section |
| `split_annexb` | hex | list of hex |
| `join_avcc` | list of hex | hex |
| `split_avcc` | hex | list of hex |
| `avc_config` | map `sps`, `pps`, lists of hex | hex |
| `parse_avc_config` | hex | map, NAL units as hex |
| `hid_input_fields` | hex | list of field maps |
| `hid_read` | map `report` (hex), `field` | integer or null |
| `hid_touches` | map `descriptor`, `report` (hex) | list of contact maps |
| `seal_audio_packet` | map `key`, `counter`, `header`, `payload` | map `data`, `counter` |
| `open_audio_packet` | map `key`, `data` | map `header`, `payload`, `counter` |
| `audio_format` | integer | map |

Compare outputs as whole values: every key of a map, lists in order. Convert bytes to lowercase
hex before comparing. Cases whose name says "(captured)" use recorded bytes.

## Session flow (guidance, not tested)

What a working sender does, from the reference implementations. To be checked against a
recording of an iPhone with one of the wireless cars.

1. **Find the receiver.** iAP2 (Bluetooth) hands over the head unit's Wi-Fi network, its IPv6
   link-local address and the AirPlay port, usually 7000. Join the network, open TCP to that
   port. This is the control channel; the phone is its client.
2. **Pair.** Over plain RTSP/HTTP on the control channel: `pair-setup` (HomeKit SRP pairing,
   TLV8 bodies) on first contact, then `pair-verify` (X25519 key agreement, TLV8 bodies) every
   session. pair-verify yields the 32-byte shared secret.
3. **MFi authentication.** The phone verifies the head unit, not the other way round: the
   phone sends an ephemeral X25519 public key, the head unit answers with its key, its Apple
   certificate and a signature. A sender needs no Apple key material for this.
4. **Encrypt.** From here the control channel uses `channel_keys(control, client)` and the
   framing above.
5. **Learn the screen.** `GET /info` returns the head unit's displays (size, physical size,
   frame rate, codecs) and its HID devices, each with a report descriptor.
6. **Set up streams.** `SETUP` requests negotiate the events channel and the screen stream.
   The phone opens both TCP connections. See libs/session for the details.
7. **Stream.** `RECORD` starts the session. The phone sends a config frame, then video frames,
   the first one marked, plus keep-alives. Touches arrive as HID reports for the touchscreen's
   descriptor.
8. **Media clock.** `params[0]` timestamps are on the sender's media clock; libs/session
   "Timing" gives the encoding.
