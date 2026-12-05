# control specification

Version 0.1.1. (0.1.1: the `pairing_failed` event from outside.)

## Overview

How the bar widget and apps on the same computer read carscreen's state and change it: a
local socket where clients send one JSON request per line and carscreen answers and publishes
its state, one JSON object per line. The daemon (a systemd user service, still to be written)
serves it; it owns the session that `tools/car-test.sh` runs today.

Car data stays on the data sockets: libs/events (`events.sock`) for the session, carobd's
`obd.sock` for the engine. This socket is for state and commands only.

Nothing here names a car protocol apart from the `protocol` values (`carplay` today, more
later). This spec is our own design. Parts marked (speculative) are choices made before the
daemon exists, to check when it is built.

## The socket

    $XDG_RUNTIME_DIR/carscreen/control.sock

Same directory rules as libs/events: `/run/user/<uid>` when `XDG_RUNTIME_DIR` is unset, the
directory created with mode 0700, a stale socket file removed first, the file removed when
the daemon exits normally. If another process is listening, the daemon logs an error and
exits: two daemons must not run.

The socket exists whenever the daemon runs, with or without a car. `events.sock` still exists
only during a session (and only while the `events` feature is active). Clients that find no
socket show "carscreen is not running". To notice the daemon start, a long-lived client
watches the directory for the socket being created and removed (inotify) instead of retrying
on a timer: some, like the bar widget's Quickshell socket, log a warning for every failed
connect. The directory stays after the daemon exits; a client that finds none may create it,
with mode 0700, before watching. The file appears when the daemon binds it, a moment before it
listens, so a client gives a new socket a few quick tries.

Why a separate socket and not a two-way `events.sock`: the two have different lifetimes, the
events socket is written by the session process while this one belongs to the daemon, and the
read-only apps stay as simple as they are.

## Wire format

- UTF-8 JSON objects, one per line, each ending in `\n`. No pretty printing.
- From carscreen: every object has `event` (a string) and `t` (seconds since the Unix epoch,
  up to three decimals), as in libs/events.
- From clients: every request has `cmd` (a string) and may have `id` (a string or a number),
  which carscreen copies into the reply. Any other fields are the command's arguments. `t` in
  a request is allowed and ignored.
- Unknown fields are ignored on both sides. Unknown `event` kinds are ignored by clients. New
  fields, commands, states, features and error codes may appear without a version change;
  removing one or changing its meaning raises the major version.
- Times (`until`, `since`, `last_seen`) are epoch seconds like `t`, on carscreen's clock.

## On connect

carscreen sends `hello`, then a full `state`, then a `state` after every change and a `reply`
to every request:

    {"event":"hello","t":…,"version":"0.1.1","source":"carscreen"}

A client checks the major version and gives up with a clear message if it differs.

The client may then introduce itself (optional, once, before or after reading the snapshot):

    {"cmd":"hello","id":1,"client":"gauges","role":"app"}

- `client`: a short name shown in `held_by` and in the daemon's log. Default `""`.
- `role`: `app` (default) or `user`. See "Who may send what".
- A second `hello` on the same connection gets `not_now`. An unknown role gets `bad_args`.

A client that falls more than 256 lines behind is disconnected, as on the events socket; it
may connect again and gets a fresh snapshot.

## Replies

Every request gets exactly one reply, only on the connection that sent it, before any `state`
the request caused:

    {"event":"reply","t":…,"id":7,"cmd":"set_feature","ok":true}
    {"event":"reply","t":…,"id":7,"cmd":"set_feature","ok":false,
     "error":{"code":"forbidden","message":"apps may not change settings"}}

- `id` is copied as sent, and left out when the request had none. `cmd` is copied too (`null`
  when the line had none).
- `ok: true` means the command was accepted. Commands that take time (pairing, disconnect)
  report their outcome through `state`, not through the reply.
- `message` is for logs and people; clients act on `code`.

| Code | When |
| --- | --- |
| `unknown_command` | `cmd` is not one this version knows |
| `bad_args` | the line is not JSON or has no `cmd`, an argument is missing or of the wrong type, a value is out of range, the car id is unknown |
| `forbidden` | the client's role may not send this command |
| `not_now` | the command makes no sense in the current state (accept with no code shown, take the screen back while nothing is borrowed) |
| `failed` | carscreen tried and the system said no (BlueZ, NetworkManager); `message` says what |

Requests are handled in the order they arrive on a connection. With several clients, each
command applies as it arrives and the last one wins; every client sees the result in the
next `state`.

## State

A full snapshot every time, never a diff. carscreen sends at most one `state` per request
and coalesces other changes to at most 4 a second. Countdowns are sent as an end time, so the
state does not change every second.

    {"event":"state","t":…,
     "auto_connect":true,
     "session":{"state":"on_screen","detail":"on the car screen, 1060x480","since":…,
       "protocol":"carplay","car":{"id":"c1","name":"Peugeot"},
       "screen":{"width":1060,"height":480,"fps":30},"error":null},
     "cars":[{"id":"c1","name":"Peugeot","protocols":["carplay"],"last_seen":…}],
     "pairing":null,
     "uplink":{"kind":"phone_usb","interface":"enp0s20f0u2","name":"iPhone"},
     "features":{
       "sound":{"setting":"on","active":true},
       "touch":{"setting":"on","active":true},
       "location":{"setting":"auto","active":true,"held_by":["gauges"]},
       "events":{"setting":"on","active":true,"held_by":["gauges"]},
       "night_sync":{"setting":"on","active":true}}}

### auto_connect

The "connect to my cars" switch. While on, any known car that connects gets a session on its
own; while off, carscreen ignores cars (Bluetooth stays as it is otherwise). Kept across
restarts. Turning it off does not end a running session; `disconnect` does.

### session

| `state` | Meaning |
| --- | --- |
| `off` | no session. With `auto_connect` on, the widget says "no car" (waiting) |
| `found` | a known car connected over Bluetooth, before anything else |
| `connecting` | the steps up to the picture: car's Wi-Fi, invite, receiver, stream setup |
| `on_screen` | the picture is on the car screen |
| `borrowed` | the car has taken its screen for itself (its menus, the reversing camera); the session runs |
| `stopping` | the session is being undone (can take up to 90 s); a new one waits for it |
| `error` | the last attempt failed; see `error` |

- `detail`: one line for people, such as "joining the car's Wi-Fi".
- `since`: when this state began.
- `protocol`, `car` (`id` and `name`), `screen` (`width`, `height`, `fps`): present from
  `found` (car) or `connecting` (the rest) on, once known; `null` before and in `off`.
  `fps` is the rate the stream is set up for; the measured rate is in `link` on the events
  socket.
- `error`: `null`, or in `error` `{"code":…,"message":…}`. Codes: `bluetooth`, `car_wifi`, `no_receiver` (the car's screen service
  was not found), `stream` (the session process stopped), `other`. The error stays until the
  next attempt starts or a `disconnect`.
- Clients show an unknown `state` as busy, with `detail`.

`status.json`, which `tools/car-test.sh` writes for the old widget, is not part of the
daemon: the plugin reads this socket.

### cars

The known (paired) cars, most recently seen first: `id`, `name`, `protocols` (what the car
offered at pairing, such as `["carplay"]`), `last_seen` (the end of its last session, or
`null`).

- `id` is opaque and stable for the car. Clients store and send it but never parse it.
- `name` starts as the name the car gives over Bluetooth; `rename_car` changes it here only.

### pairing

`null` when no pairing is going on. Otherwise:

| `state` | Fields | Meaning |
| --- | --- | --- |
| `discoverable` | `until` | the computer is visible as a phone; pick it on the car |
| `confirm` | `until`, `code`, `car_name` | the car asks to pair; compare `code` (six digits, a string) with the car's screen and accept or reject |
| `finishing` | `car_name` | accepted; the pairing and first exchange run |
| `done` | `car` (`id`, `name`) | the car is in `cars` |
| `failed` | `reason` | `timeout`, `rejected` (by the user or the car), `cancelled` or `other` |

`done` and `failed` stay for 10 s, then `pairing` goes back to `null`. `until` in `confirm`
is the car's own timeout when known, else 30 s (speculative). Scanning from the computer for
cars that are not found this way comes later.

### uplink

What gives the computer internet besides the car card: `kind` is `ethernet`, `phone_usb`,
`wifi` (a second card) or `other`, with `interface` and a `name` for people when one is known;
or `{"kind":"none"}`. Checked when the network changes, not polled by clients. A session starts without an
uplink: the car needs none. The widget says that the computer has no internet then.

### features

Each feature has a user `setting` and an `active` flag, the value carscreen applies.

| Feature | Does | Settings | Default | Today |
| --- | --- | --- | --- | --- |
| `sound` | the computer's sound plays in the car | `on`, `off` | `on` | `AUDIO=1` |
| `touch` | touches on the car screen reach the computer | `on`, `off` | `on` | `TOUCH=1` |
| `location` | ask the car for its GPS and publish it | `on`, `off`, `auto` | `auto` | `CARPLAY_LOCATION=1` |
| `events` | publish car data on `events.sock` | `on`, `off`, `auto` | `on` | `CARSCREEN_EVENTS=1` |
| `night_sync` | the Omarchy theme follows the car's night mode | `on`, `off` | `on` | the plugin's "Follow the car's night mode" |

- `active` is `setting == "on"`, or `setting == "auto"` with at least one hold. `off` always
  wins over holds.
- `held_by`: the `client` names of the connections holding it, present only on features that
  take `auto`. One name per connection, so a name can repeat.
- A hold on `location` also counts as a hold on `events`: the location reaches apps only
  through the events socket.
- When a change cannot be applied during a running session, `active` keeps the value in use
  and the feature gets `"pending": true` until the next session starts. `sound` and `touch`
  wait (speculative: they may turn out to work mid-session); `location`, `events` and
  `night_sync` change at once.
- `night_sync` also has `day_theme` and `night_theme`, Omarchy theme names (default `Flexoki
  Light` and `Tokyo Night`), changed with `set_themes`. A theme picked by hand during a
  session wins until the session ends; the usual theme comes back afterwards.
- Settings are kept across restarts. Holds are not.

Other field switches (`CARPLAY_SCREEN_SUSPEND`, `CARPLAY_IAP2_ANSWERS` and the rest in
AGENTS.md) are per-car fixes, not user features, and do not appear here.

## Commands

| `cmd` | Arguments | Role | Does |
| --- | --- | --- | --- |
| `hello` | `client`, `role` | any | introduces the client (see "On connect") |
| `get_state` | | any | the reply carries the full snapshot as `state` |
| `hold` | `feature` | any | holds a feature that takes `auto` while this connection stays open |
| `release` | `feature` | any | drops this connection's hold |
| `set_auto_connect` | `on` (bool) | user | the "connect to my cars" switch |
| `pair_start` | | user | makes the computer discoverable for 120 s |
| `pair_accept` | | user | accepts the code shown in `confirm` |
| `pair_reject` | | user | rejects it; `pairing` goes to `failed`, `rejected` |
| `pair_cancel` | | user | ends any pairing step; `failed`, `cancelled` |
| `connect` | `car` (id) | user | starts a session with a known car now, whether `auto_connect` is on or not |
| `disconnect` | | user | ends the session, or clears an `error` |
| `take_screen` | | user | asks the car for its screen back while `borrowed` |
| `forget_car` | `car` (id) | user | removes the pairing and everything kept for the car |
| `rename_car` | `car` (id), `name` (string, or `null` for the car's own name) | user | renames it here |
| `set_feature` | `feature`, `value` | user | changes a feature's setting |
| `set_themes` | `day`, `night` (strings) | user | the themes `night_sync` switches between |

Rules:

- `hold` on a feature that takes no `auto`: `bad_args`. A second hold of the same feature on
  one connection is accepted and counts once. `release` without a hold is accepted. The reply
  to `hold` carries `active`, so an app can say "Location is off in Carscreen" when the user
  setting is `off`.
- All holds of a connection end when it closes.
- `pair_start` while a pairing is going on, or during a session: `not_now`. `pair_accept` and
  `pair_reject` outside `confirm`: `not_now`.
- `connect` while a session runs or stops, or during a pairing: `not_now`. From `error` it
  starts again. The session goes to `connecting` with that car; the computer asks the car
  over Bluetooth, so the car must be on and in range (speculative: whether every car accepts
  a connection it did not start).
- `disconnect` in `off` or `stopping`: `not_now`. After a `disconnect`, carscreen leaves that
  car alone until its Bluetooth link drops (the car is switched off) or `auto_connect` is
  turned off and on, so the car does not get a new session at once (speculative). `connect`
  ends that wait.
- `take_screen` outside `borrowed`: `not_now`. The car may still refuse; the state stays
  `borrowed` then.
- `forget_car` on the car in session ends the session first.
- `rename_car` with an empty name, or longer than 64 characters: `bad_args`.
- `set_feature` with a value the feature does not take: `bad_args`.
- `set_themes` with a missing or empty name: `bad_args`. Theme names are not checked against
  the installed themes; a name that does not exist is logged when used.

### Who may send what

Two roles, chosen by the client in `hello`:

- `user`: the bar widget, its popup, a command line tool. Everything.
- `app`: anything on the car screen (gauges, cartop, carview). Reading state and holding
  features: `hello`, `get_state`, `hold`, `release`. Anything else gets `forbidden`.

The socket's directory is the only security boundary: any process of the same user can claim
`user`. The roles keep apps from changing the user's settings by mistake; they are not a
defense.

Why holds for apps: an app such as Gauges wants the car's location only while it runs. It
holds `location` while connected; with the setting at `auto` (the default) the location turns
on and off with it, and a user who sets `off` keeps it off whatever apps want.

## OBD

carobd stays independent: its own process, adapter and socket, and nothing about it on this
socket. It works without a car session (engine gauges at the desk or before the screen
connects), talks to its own Bluetooth adapter, and is already a separate project with its own
conventions matching these. Starting it with the session, if wanted, is a systemd matter
(speculative). If carobd ever needs commands, it gets its own control socket in the same
format.

## Testing

### tests.yaml

Hand-written cases for a server, real or stub. Three sections:

| Section | Case fields | Checks |
| --- | --- | --- |
| `permissions` | `role`, `cmd`, `allowed` | whether the role may send the command (`forbidden` if not) |
| `feature_active` | `setting`, `holds`, `active` | the `active` rule |
| `exchanges` | `given`, `steps` | requests and what comes back |

In `exchanges`:

- `given` is the starting state, as a partial `state` (fields left out are the defaults:
  `auto_connect` false, session `off`, no cars, `pairing` null, uplink `none`, every feature at
  its default with no holds).
- Each step has `client` (a name for the connection in this case; `a` if missing), and one
  of: `connect` (open a connection), `close`, `send` (a request, written as one JSON line),
  `send_raw` (a line sent as is, newline included), or `daemon` (something the
  daemon learns from outside, which a stub server must be able to simulate: `pairing_code`
  with `code` and `car_name`, `paired` with `car`, `pairing_failed` with `reason` (the pairing
  ended outside the user's answer: the car refused it, the bond failed; ignored unless a
  pairing is going on), `car_found` with `car`, `screen_on` with `protocol` and `screen`,
  `borrowed`, `unborrowed`, `session_ended`, `error` with `code` and `message`, `uplink` with
  the new `uplink` object).
- `expect` lists the objects that client receives after the step, in order. Each is matched
  as a subset: the fields given must be equal, objects recursively as subsets, lists with the
  same length and each item matched in order the same way. Extra fields are allowed and `t` is
  never compared. `expect_others` lists what every other
  open connection receives. A missing `expect` means nothing is checked.
