#!/usr/bin/python3
"""Native messaging host for the carscreen location extension (browser/).

Reads carscreen's events socket (libs/events) and passes each `location` event to the
extension as a native message: a 4-byte length in native byte order, then UTF-8 JSON. Sends
{"stale": true} when the session stops or the socket goes away, and waits for the next
session. The browser starts it and closes stdin when the extension disconnects.
"""
import json
import os
import socket
import struct
import sys
import threading
import time

SOCKET = os.environ.get("CARSCREEN_EVENTS_SOCKET") or os.path.join(
    os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"), "carscreen", "events.sock"
)
KEYS = ("fix", "lat", "lon", "alt_m", "speed_kmh", "course_deg", "hdop", "sats", "utc", "stale")
lock = threading.Lock()


def send(message):
    data = json.dumps(message).encode()
    with lock:
        try:
            sys.stdout.buffer.write(struct.pack("=I", len(data)) + data)
            sys.stdout.buffer.flush()
        except BrokenPipeError:
            # The browser is gone.
            os._exit(0)


LOG = os.path.join(
    os.environ.get("XDG_STATE_HOME", os.path.expanduser("~/.local/state")), "carscreen",
    "browser-location.log",
)


def watch_stdin():
    # Messages from the extension: notes on what the page asks for, appended to LOG. The browser
    # closes stdin when the extension lets go; exit with it.
    stdin = sys.stdin.buffer
    while True:
        head = stdin.read(4)
        if len(head) < 4:
            os._exit(0)
        body = stdin.read(struct.unpack("=I", head)[0])
        try:
            note = json.loads(body).get("log")
        except ValueError:
            continue
        if note:
            os.makedirs(os.path.dirname(LOG), exist_ok=True)
            with open(LOG, "a", encoding="utf-8") as f:
                f.write(f"{time.strftime('%H:%M:%S')} {note}\n")


def follow():
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.connect(SOCKET)
        for line in s.makefile("r", encoding="utf-8"):
            try:
                event = json.loads(line)
            except ValueError:
                continue
            kind = event.get("event")
            if kind == "location":
                send({k: event.get(k) for k in KEYS if k in event})
            elif kind == "session" and event.get("state") == "stopped":
                send({"stale": True})


def main():
    threading.Thread(target=watch_stdin, daemon=True).start()
    while True:
        try:
            follow()
        except OSError:
            pass
        send({"stale": True})
        time.sleep(2)


if __name__ == "__main__":
    main()
