#!/usr/bin/python3
"""A stand-in for the carscreen daemon on the control socket (libs/control/SPEC.md).

It keeps the state and answers every command as the daemon will, but drives no car. What the
daemon learns from outside (a pairing code, a car connecting, the picture coming up) comes in
as JSON lines on stdin, in the shape of the `daemon` steps in libs/control/tests.yaml:

    {"pairing_code": {"code": "482913", "car_name": "Peugeot"}}
    {"car_found": {"car": "c1"}}
    {"screen_on": {"protocol": "carplay", "screen": {"width": 1060, "height": 480, "fps": 30}}}
    {"borrowed": true}   {"unborrowed": true}   {"session_ended": true}
    {"error": {"code": "car_wifi", "message": "..."}}   {"uplink": {"kind": "none"}}

With --auto it plays those itself a few seconds after the matching command, for working on
the bar plugin without a car: pairing finds "Demo car", connect brings the picture up,
take_screen gives it back and disconnect ends the session.

    tools/control-stub.py --auto
    tools/control-stub.py --socket /tmp/c.sock --given '{"cars": [...]}'
"""

import argparse
import asyncio
import copy
import json
import os
import random
import signal
import socket
import sys
import threading
import time

VERSION = "0.1.1"
FEATURES = {
    "sound": ("on", "off"),
    "touch": ("on", "off"),
    "location": ("on", "off", "auto"),
    "events": ("on", "off", "auto"),
    "night_sync": ("on", "off"),
}
DEFAULTS = {"sound": "on", "touch": "on", "location": "auto", "events": "on", "night_sync": "on"}
WAIT_FOR_NEXT_SESSION = ("sound", "touch")
APP_COMMANDS = {"hello", "get_state", "hold", "release"}
USER_COMMANDS = {"set_auto_connect", "pair_start", "pair_accept", "pair_reject", "pair_cancel",
                 "connect", "disconnect", "take_screen", "forget_car", "rename_car",
                 "set_feature", "set_themes"}
RUNNING = ("found", "connecting", "on_screen", "borrowed", "stopping")
PAIRING_ACTIVE = ("discoverable", "confirm", "finishing")
DETAILS = {
    "off": "",
    "found": "car found",
    "connecting": "connecting to the car",
    "on_screen": "on the car screen",
    "borrowed": "the car is using its screen",
    "stopping": "stopping",
    "error": "",
}


def now():
    return round(time.time(), 3)


def default_socket():
    run = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    return os.path.join(run, "carscreen", "control.sock")


class Failure(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code
        self.message = message


class Conn:
    seq = 0

    def __init__(self, writer):
        Conn.seq += 1
        self.n = Conn.seq
        self.writer = writer
        self.client = ""
        self.role = "app"
        self.introduced = False
        self.holds = set()

    def send(self, obj):
        if self.writer.is_closing():
            return
        self.writer.write((json.dumps(obj, separators=(",", ":")) + "\n").encode())


class Stub:
    def __init__(self, given, auto):
        self.auto = auto
        self.conns = []
        self.auto_connect = bool(given.get("auto_connect", False))
        self.cars = []
        for car in given.get("cars", []):
            self.cars.append({"id": car["id"], "name": car["name"],
                              "protocols": list(car.get("protocols", ["carplay"])),
                              "last_seen": car.get("last_seen"), "own_name": car["name"]})
        self.uplink = given.get("uplink", {"kind": "none"})
        self.settings = dict(DEFAULTS)
        for name, f in given.get("features", {}).items():
            if "setting" in f:
                self.settings[name] = f["setting"]
        self.themes = {"day": "Flexoki Light", "night": "Tokyo Night"}
        self.applied = {}  # sound and touch as they were when the session started
        self.left_alone = None
        self.pairing = None
        self.session_off()
        self.last_sent = None
        self.timers = []

    # State

    def session_off(self):
        self.session = {"state": "off", "detail": "", "since": now(), "protocol": None,
                        "car": None, "screen": None, "error": None}

    def set_session(self, state, **fields):
        self.session.update(fields)
        self.session["state"] = state
        self.session["since"] = now()
        if state != "error":
            self.session["detail"] = DETAILS[state]
            self.session["error"] = None
        if state == "on_screen" and self.session.get("screen"):
            s = self.session["screen"]
            self.session["detail"] = f"on the car screen, {s['width']}x{s['height']}"

    def start_session(self, car, state):
        self.applied = {f: self.settings[f] for f in WAIT_FOR_NEXT_SESSION}
        self.set_session(state, car={"id": car["id"], "name": car["name"]},
                         protocol=None, screen=None, error=None)

    def running(self):
        return self.session["state"] in RUNNING

    def holders(self, feature):
        names = []
        for c in self.conns:
            if feature in c.holds or (feature == "events" and "location" in c.holds):
                names.append(c.client)
        return names

    def feature_state(self, name):
        setting = self.settings[name]
        f = {"setting": setting}
        if "auto" in FEATURES[name]:
            held = self.holders(name)
            f["active"] = setting == "on" or (setting == "auto" and bool(held))
            f["held_by"] = held
        elif name in WAIT_FOR_NEXT_SESSION and self.running():
            f["active"] = self.applied[name] == "on"
            if self.applied[name] != setting:
                f["pending"] = True
        else:
            f["active"] = setting == "on"
        if name == "night_sync":
            f["day_theme"] = self.themes["day"]
            f["night_theme"] = self.themes["night"]
        return f

    def snapshot(self):
        cars = sorted(self.cars, key=lambda c: -(c["last_seen"] or 0))
        return {
            "auto_connect": self.auto_connect,
            "session": copy.deepcopy(self.session),
            "cars": [{k: v for k, v in c.items() if k != "own_name"} for c in cars],
            "pairing": ({k: copy.deepcopy(v) for k, v in self.pairing.items()
                         if not k.startswith("_")} if self.pairing else None),
            "uplink": copy.deepcopy(self.uplink),
            "features": {name: self.feature_state(name) for name in FEATURES},
        }

    def publish(self, force_to=None):
        snap = self.snapshot()
        key = json.dumps(snap, sort_keys=True)
        if key == self.last_sent and force_to is None:
            return
        self.last_sent = key
        msg = {"event": "state", "t": now(), **snap}
        for c in ([force_to] if force_to else self.conns):
            c.send(msg)

    # Timers: the pairing countdowns, and --auto's simulated outside world

    def later(self, seconds, fn):
        loop = asyncio.get_running_loop()
        self.timers.append(loop.call_later(seconds, self.wrap(fn)))

    def wrap(self, fn):
        def run():
            fn()
            self.publish()
        return run

    def pairing_ends(self, state, **fields):
        self.pairing = {"state": state, **fields}
        token = object()
        self.pairing["_token"] = token
        self.later(10, lambda: self.pairing and self.pairing.get("_token") is token
                   and setattr(self, "pairing", None))

    def find_car(self, req):
        cid = req.get("car")
        for car in self.cars:
            if car["id"] == cid:
                return car
        raise Failure("bad_args", f"unknown car {cid!r}")

    # Commands

    def handle(self, conn, line):
        reply = {"event": "reply", "t": now()}
        try:
            req = json.loads(line)
            if not isinstance(req, dict):
                raise ValueError
        except ValueError:
            reply.update(cmd=None, ok=False,
                         error={"code": "bad_args", "message": "not a JSON object"})
            conn.send(reply)
            return
        if "id" in req:
            reply["id"] = req["id"]
        cmd = req.get("cmd")
        reply["cmd"] = cmd
        try:
            if not isinstance(cmd, str):
                raise Failure("bad_args", "no cmd")
            if cmd not in APP_COMMANDS and cmd not in USER_COMMANDS:
                raise Failure("unknown_command", f"unknown command {cmd}")
            if cmd in USER_COMMANDS and conn.role != "user":
                raise Failure("forbidden", "apps may not change settings")
            extra = getattr(self, "cmd_" + cmd)(conn, req) or {}
            reply.update(ok=True, **extra)
        except Failure as e:
            reply.update(ok=False, error={"code": e.code, "message": e.message})
        conn.send(reply)
        self.publish()
        if not self.auto:
            return
        if reply["ok"]:
            self.auto_follow(cmd)

    def auto_follow(self, cmd):
        if cmd == "pair_start":
            code = f"{random.randrange(1000000):06d}"
            self.later(4, lambda: self.sim({"pairing_code": {"code": code, "car_name": "Demo car"}}))
        elif cmd == "pair_accept":
            n = len(self.cars) + 1
            car = {"id": f"demo{n}", "name": "Demo car", "protocols": ["carplay"]}
            self.later(2, lambda: self.sim({"paired": {"car": car}}))
        elif cmd == "connect":
            self.later(3, lambda: self.sim({"screen_on": {
                "protocol": "carplay", "screen": {"width": 1060, "height": 480, "fps": 30}}}))
        elif cmd == "take_screen":
            self.later(1, lambda: self.sim({"unborrowed": True}))
        elif cmd in ("disconnect", "forget_car") and self.session["state"] == "stopping":
            self.later(2, lambda: self.sim({"session_ended": True}))

    def cmd_hello(self, conn, req):
        if conn.introduced:
            raise Failure("not_now", "hello was already sent")
        role = req.get("role", "app")
        client = req.get("client", "")
        if role not in ("app", "user") or not isinstance(client, str):
            raise Failure("bad_args", "role is app or user, client a string")
        conn.introduced = True
        conn.role = role
        conn.client = client

    def cmd_get_state(self, conn, req):
        return {"state": self.snapshot()}

    def auto_feature(self, req):
        feature = req.get("feature")
        if feature not in FEATURES or "auto" not in FEATURES[feature]:
            raise Failure("bad_args", f"{feature!r} cannot be held")
        return feature

    def cmd_hold(self, conn, req):
        feature = self.auto_feature(req)
        conn.holds.add(feature)
        return {"active": self.feature_state(feature)["active"]}

    def cmd_release(self, conn, req):
        conn.holds.discard(self.auto_feature(req))

    def cmd_set_auto_connect(self, conn, req):
        on = req.get("on")
        if not isinstance(on, bool):
            raise Failure("bad_args", "on is true or false")
        if on and not self.auto_connect:
            self.left_alone = None
        self.auto_connect = on

    def cmd_pair_start(self, conn, req):
        if (self.pairing and self.pairing["state"] in PAIRING_ACTIVE) or self.running():
            raise Failure("not_now", "a pairing or a session is going on")
        token = object()
        self.pairing = {"state": "discoverable", "until": now() + 120, "_token": token}
        self.later(120, lambda: self.pairing and self.pairing.get("_token") is token
                   and self.pairing["state"] in ("discoverable", "confirm")
                   and self.pairing_ends("failed", reason="timeout"))

    def pairing_in(self, *states):
        if not self.pairing or self.pairing["state"] not in states:
            raise Failure("not_now", "no pairing in that step")

    def cmd_pair_accept(self, conn, req):
        self.pairing_in("confirm")
        self.pairing = {"state": "finishing", "car_name": self.pairing["car_name"]}

    def cmd_pair_reject(self, conn, req):
        self.pairing_in("confirm")
        self.pairing_ends("failed", reason="rejected")

    def cmd_pair_cancel(self, conn, req):
        self.pairing_in(*PAIRING_ACTIVE)
        self.pairing_ends("failed", reason="cancelled")

    def cmd_connect(self, conn, req):
        car = self.find_car(req)
        if self.running() or (self.pairing and self.pairing["state"] in PAIRING_ACTIVE):
            raise Failure("not_now", "a session or a pairing is going on")
        self.left_alone = None
        self.start_session(car, "connecting")

    def cmd_disconnect(self, conn, req):
        state = self.session["state"]
        if state in ("off", "stopping"):
            raise Failure("not_now", "no session")
        if state == "error":
            self.session_off()
            return
        self.left_alone = self.session["car"]["id"]
        self.set_session("stopping")

    def cmd_take_screen(self, conn, req):
        if self.session["state"] != "borrowed":
            raise Failure("not_now", "the car has not borrowed its screen")

    def cmd_forget_car(self, conn, req):
        car = self.find_car(req)
        if self.running() and self.session["car"]["id"] == car["id"] \
                and self.session["state"] != "stopping":
            self.set_session("stopping")
        self.cars.remove(car)
        if self.left_alone == car["id"]:
            self.left_alone = None

    def cmd_rename_car(self, conn, req):
        car = self.find_car(req)
        name = req.get("name")
        if name is None:
            name = car["own_name"]
        elif not isinstance(name, str) or not 1 <= len(name) <= 64:
            raise Failure("bad_args", "a name of 1 to 64 characters, or null")
        car["name"] = name
        if self.session["car"] and self.session["car"]["id"] == car["id"]:
            self.session["car"]["name"] = name

    def cmd_set_feature(self, conn, req):
        feature, value = req.get("feature"), req.get("value")
        if feature not in FEATURES or value not in FEATURES[feature]:
            raise Failure("bad_args", f"{feature!r} does not take {value!r}")
        self.settings[feature] = value

    def cmd_set_themes(self, conn, req):
        day, night = req.get("day"), req.get("night")
        if not (isinstance(day, str) and day and isinstance(night, str) and night):
            raise Failure("bad_args", "day and night theme names")
        self.themes = {"day": day, "night": night}

    # What the daemon learns from outside

    def sim(self, event):
        for kind, arg in event.items():
            state = self.session["state"]
            if kind == "pairing_code" and self.pairing and self.pairing["state"] == "discoverable":
                self.pairing = {"state": "confirm", "until": now() + 30, "code": str(arg["code"]),
                                "car_name": arg["car_name"], "_token": self.pairing["_token"]}
            elif kind == "paired" and self.pairing and self.pairing["state"] == "finishing":
                car = arg["car"]
                self.cars.insert(0, {"id": car["id"], "name": car["name"],
                                     "protocols": list(car.get("protocols", ["carplay"])),
                                     "last_seen": None, "own_name": car["name"]})
                self.pairing_ends("done", car={"id": car["id"], "name": car["name"]})
            elif kind == "pairing_failed" and self.pairing \
                    and self.pairing["state"] in ("discoverable", "confirm", "finishing"):
                reason = arg.get("reason")
                if reason not in ("timeout", "rejected", "cancelled"):
                    reason = "other"
                self.pairing_ends("failed", reason=reason)
            elif kind == "car_found":
                cars = [c for c in self.cars if c["id"] == arg["car"]]
                if cars and self.auto_connect and state in ("off", "error") \
                        and self.left_alone != arg["car"]:
                    self.start_session(cars[0], "found")
                    if self.auto:
                        self.auto_follow("connect")
            elif kind == "screen_on" and state in ("found", "connecting"):
                self.set_session("on_screen", protocol=arg.get("protocol"),
                                 screen=arg.get("screen"))
            elif kind == "borrowed" and state == "on_screen":
                self.set_session("borrowed")
            elif kind == "unborrowed" and state == "borrowed":
                self.set_session("on_screen")
            elif kind == "session_ended" and self.running():
                for car in self.cars:
                    if self.session["car"] and car["id"] == self.session["car"]["id"]:
                        car["last_seen"] = now()
                self.session_off()
            elif kind == "error" and self.running():
                self.session["state"] = "error"
                self.session["since"] = now()
                self.session["error"] = {"code": arg.get("code", "other"),
                                         "message": arg.get("message", "")}
                self.session["detail"] = arg.get("message", "")
            elif kind == "uplink":
                self.uplink = arg
            else:
                log(f"ignored {kind} in session {state}")

    # Connections

    async def serve(self, reader, writer):
        conn = Conn(writer)
        self.conns.append(conn)
        conn.send({"event": "hello", "t": now(), "version": VERSION, "source": "carscreen"})
        self.publish(force_to=conn)
        try:
            while line := await reader.readline():
                text = line.decode("utf-8", "replace").strip()
                if text:
                    self.handle(conn, text)
                await writer.drain()
        except (ConnectionError, asyncio.IncompleteReadError):
            pass
        finally:
            self.conns.remove(conn)
            writer.close()
            self.publish()


def log(text):
    print(f"control-stub: {text}", file=sys.stderr, flush=True)


def claim(path):
    os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
    if os.path.exists(path):
        probe = socket.socket(socket.AF_UNIX)
        try:
            probe.connect(path)
            log(f"something is already listening on {path}")
            sys.exit(1)
        except OSError:
            os.unlink(path)
        finally:
            probe.close()


def read_stdin(loop, stub):
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            event = json.loads(line)
        except ValueError:
            log(f"not JSON: {line}")
            continue
        loop.call_soon_threadsafe(stub.wrap(lambda e=event: stub.sim(e)))


async def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--socket", default=default_socket())
    ap.add_argument("--given", default="{}", help="starting state, a partial state as JSON")
    ap.add_argument("--auto", action="store_true", help="play the car's side by itself")
    args = ap.parse_args()
    stub = Stub(json.loads(args.given), args.auto)
    claim(args.socket)
    server = await asyncio.start_unix_server(stub.serve, path=args.socket)
    log(f"listening on {args.socket}")
    print("ready", flush=True)
    loop = asyncio.get_running_loop()
    threading.Thread(target=read_stdin, args=(loop, stub), daemon=True).start()
    try:
        async with server:
            await server.serve_forever()
    finally:
        if os.path.exists(args.socket):
            os.unlink(args.socket)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
