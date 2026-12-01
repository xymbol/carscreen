# events specification

Version 0.1.0.

## Overview

What carscreen tells apps on the same computer about the car and the session: a local socket
that sends one JSON object per line. Apps such as `cartop` read it and never see CarPlay, iAP2
or AirPlay, so the same app works with any protocol carscreen speaks later (Android Auto).

The socket only publishes. Apps send nothing; anything they send is read and ignored.

To read carscreen's state or change it, for example to turn the car's location on while an
app runs, apps use the control socket, `control.sock` in the same directory, which exists
whenever the daemon runs (libs/control).

This spec is our own design. Facts about where the values come from are in libs/session
(`/info`, `setNightMode`), libs/bluetooth "Location over the tunnel" and libs/iap2 "Known
parameters".

## Turning it on

Off by default for now. On with `--events-socket <path>` on `carplay-sender`, or with the
environment variable `CARSCREEN_EVENTS=1`, which uses the default path:

    $XDG_RUNTIME_DIR/carscreen/events.sock

If `XDG_RUNTIME_DIR` is unset, `/run/user/<uid>`. The directory is created with mode 0700
if missing. A stale socket file at the path (nothing listening) is removed first; if another
process is listening, the sender logs a warning and runs without the socket. The socket file
is removed when the sender exits normally.

With the location events wanted, also set `CARPLAY_LOCATION=1` (libs/bluetooth).

## Wire format

- UTF-8 JSON objects, one per line, each line ending in `\n`. No pretty printing.
- Every object has `event` (a string, the kind) and `t` (seconds since the Unix epoch, the
  sender's clock, as a number with up to three decimals).
- Unknown values are `null` or left out; apps must accept both, and must ignore fields and
  event kinds they do not know. New fields and kinds may appear without a version change;
  removing or changing the meaning of one raises the major version.
- Coordinates are decimal degrees, south and west negative. Speeds are km/h, altitudes
  metres, angles degrees clockwise from true north.

## On connect

The first line is `hello`. Then, in this order, the latest `session`, `night_mode`,
`location`, `vehicle` and `link` events, each only if one has been sent this session (with
their original `t`). Then live events as they happen.

A client that falls more than 256 lines behind is disconnected; it may connect again and
gets a fresh snapshot.

## Events

### hello

    {"event":"hello","t":…,"version":"0.1.0","source":"carscreen"}

### session

    {"event":"session","t":…,"state":"running","protocol":"carplay",
     "car":{"name":"CarPlay","model":"Crony 2010Peugeot","manufacturer":null},
     "screen":{"width":1060,"height":480,"width_mm":202,"height_mm":92,"max_fps":30},
     "right_hand_drive":false}

- `state`: `running` once the screen stream is set up (libs/session step 13), `stopped`
  when the session ends for any reason. `stopped` carries only `event`, `t` and `state`.
- `car` from `/info`: `name`, `model`, `manufacturer`. `screen` from `/info`'s first
  display. `right_hand_drive` from `/info`'s `rightHandDrive`.

### night_mode

    {"event":"night_mode","t":…,"on":true}

From `/info`'s `nightMode` when the session starts, then from every `setNightMode` command
the head unit sends. The command's parameter name is not yet captured (guess: the first
boolean value in its `params`; the sender logs the params). Sent again only when the value
changes.

### location

The car's own position. Sent once per `RMC` sentence (about once a second), merging the
latest `GGA`. (The example and test positions are the Obelisco in Buenos Aires, a public
landmark, not a recorded fix.)

    {"event":"location","t":…,"source":"car","fix":true,
     "lat":-34.6037,"lon":-58.3816,"alt_m":25.0,"speed_kmh":50.0,"course_deg":84.4,
     "sats":9,"hdop":0.9,"utc":"2026-11-29T12:35:19Z",
     "nmea":["$GPGGA,…","$GPRMC,…"]}

- `fix`: `RMC` status `A`. Without a fix, `lat`, `lon`, `speed_kmh` and `course_deg` are
  `null`.
- `lat`, `lon`, `speed_kmh`, `course_deg`, `utc` from `RMC`; `alt_m`, `sats`, `hdop` from the
  latest `GGA` (null before the first one).
- `nmea`: the raw sentences this event was built from (the `GGA` used, then the `RMC`).
- Sentences with a wrong or missing checksum are dropped (logged at debug level).

### vehicle

The car's own speed sensor, from `PASCD` (libs/iap2; the layout is a guess):

    {"event":"vehicle","t":…,"speed_kmh":50.0,"gear":"D","nmea":"$PASCD,…"}

- `speed_kmh`: the last sample's speed (m/s times 3.6), rounded to one decimal; 0 in `P`.
  Once the car stops measuring (below about 2 km/h) it repeats its last measured sample, one
  per sentence, so parked it kept reporting 1.6 or 7 km/h for minutes (Peugeot,
  2026-11-29). While moving, the samples match GPS speed (median difference 0.33 km/h over a
  30 min drive).
- `gear`: field 3 as sent (`P`, `N`, `D`, `R` seen or expected), `null` if empty.

### link

The picture's health, once a second while video runs, from the same counters as
`sender-stats.jsonl`:

    {"event":"link","t":…,"fps":30.0,"mbps":6.12,"rtt_ms":4.0}

`fps` frames per second and `mbps` megabits per second over the interval; `rtt_ms` the TCP
round trip of the screen connection, `null` when unknown.

### Stale data

`location`, `vehicle` and `link` come about once a second. When one of them has not been sent
for 3 s (the car stopped sending, the video is suspended, the tunnel dropped), the sender
publishes that kind once more with `"stale": true`, its speeds and rates at 0 and every other
value `null`, so apps fall back to zero without timers of their own:

    {"event":"vehicle","t":…,"speed_kmh":0.0,"gear":null,"stale":true}
    {"event":"location","t":…,"source":"car","fix":false,"lat":null,"lon":null,"alt_m":null,
     "speed_kmh":0.0,"course_deg":null,"sats":null,"hdop":null,"utc":null,"stale":true}
    {"event":"link","t":…,"fps":0.0,"mbps":0.0,"rtt_ms":null,"stale":true}

One stale event per silence; the next real sample (without `stale`) ends it. The stale event
replaces the kind's latest value in the snapshot a new client gets. Seen 2026-11-29: Gauges and
cartop kept the last speed on screen after the samples stopped.

## Parsing NMEA

A sentence is `$`, a body, `*`, two hex digits. The checksum is the XOR of the body's bytes
(between `$` and `*`). Fields are comma-separated; the talker prefix (`GP`, `GN`, `GL` and so
on) is ignored, so `GPRMC` and `GNRMC` are both `RMC`.

- Latitude `ddmm.mmmm` plus `N`/`S`; longitude `dddmm.mmmm` plus `E`/`W`: degrees plus
  minutes / 60, negative for `S` and `W`. Round to 7 decimals.
- `RMC`: 1 time `hhmmss.ss`, 2 status, 3 to 4 latitude, 5 to 6 longitude, 7 speed in knots
  (times 1.852 for km/h), 8 course, 9 date `ddmmyy` (years 2000 to 2099).
- `GGA`: 6 fix quality, 7 satellites, 8 HDOP, 9 altitude (metres).
- `PASCD`: 1 timestamp, 2 sensor type, 3 gear, 4 flag, 5 sample count n, then n pairs of time
  offset and speed in m/s.
- An empty field is `null`. Round `speed_kmh` to one decimal.

### Test cases

The positions are a synthetic fix at the Obelisco in Buenos Aires, a public landmark.

| Sentences in | Event out |
| --- | --- |
| `$GPGGA,123519.00,3436.2220,S,05822.8960,W,1,09,0.9,25.0,M,15.0,M,,*57` then `$GPRMC,123519.00,A,3436.2220,S,05822.8960,W,27.0,084.4,291126,,,A*64` | `location`: fix true, lat -34.6037, lon -58.3816, alt_m 25.0, speed_kmh 50.0, course_deg 84.4, sats 9, hdop 0.9, utc `2026-11-29T12:35:19Z`, nmea both |
| `$GPRMC,123520.00,V,,,,,,,291126,,,N*75` (no GGA before) | `location`: fix false, lat, lon, speed_kmh, course_deg, alt_m, sats, hdop null, utc `2026-11-29T12:35:20Z` |
| `$GPGGA,123519.00,3436.2220,S,05822.8960,W,1,09,0.9,25.0,M,15.0,M,,*00` | nothing (bad checksum) |
| `$GPGGA,123519.00,3436.2220,S,05822.8960,W,1,09,0.9,25.0,M,15.0,M,,*57` alone | nothing (no `RMC` yet) |
| `$PASCD,1000.500,C,D,0,1,0.00,13.889*7E` | `vehicle`: speed_kmh 50.0, gear `D` |
| `$PASCD,30723.271,C,P,0,1,0.00,1.939*66` | `vehicle`: speed_kmh 0.0, gear `P` (a held sample while parked) |
