#!/usr/bin/python3
"""A uinput touchscreen on the laptop, fed by touch events from tools/latency_rx.py.

The device is named carscreen-touch; scripts/apply-headless.sh binds it to the CARPLAY-1
output in Hyprland. Events arrive as replies to a HELLO keepalive this sends every second,
so no inbound firewall rule is needed. Message: "T down|move|up <slot> <x> <y>", x and y
normalized to 0..1.

Needs write access to /dev/uinput (scripts/apply-uinput.sh).
"""
import argparse
import fcntl
import os
import socket
import struct
import threading
import time

UI_SET_EVBIT, UI_SET_KEYBIT, UI_SET_ABSBIT, UI_SET_PROPBIT = 0x40045564, 0x40045565, 0x40045567, 0x4004556E
UI_DEV_SETUP, UI_ABS_SETUP, UI_DEV_CREATE, UI_DEV_DESTROY = 0x405C5503, 0x401C5504, 0x5501, 0x5502
EV_SYN, EV_KEY, EV_ABS = 0, 1, 3
BTN_TOUCH, INPUT_PROP_DIRECT, BUS_VIRTUAL = 0x14A, 1, 0x06
ABS_X, ABS_Y = 0, 1
ABS_MT_SLOT, ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_MT_TRACKING_ID = 0x2F, 0x35, 0x36, 0x39
SLOTS = 10
NAME = b"carscreen-touch"


class Touchscreen:
    def __init__(self, width, height):
        self.w, self.h = width, height
        self.fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
        self.next_id = 1
        self.ids = {}
        for ev in (EV_SYN, EV_KEY, EV_ABS):
            fcntl.ioctl(self.fd, UI_SET_EVBIT, ev)
        fcntl.ioctl(self.fd, UI_SET_KEYBIT, BTN_TOUCH)
        fcntl.ioctl(self.fd, UI_SET_PROPBIT, INPUT_PROP_DIRECT)
        for code, maximum in ((ABS_X, width - 1), (ABS_Y, height - 1), (ABS_MT_SLOT, SLOTS - 1),
                              (ABS_MT_POSITION_X, width - 1), (ABS_MT_POSITION_Y, height - 1),
                              (ABS_MT_TRACKING_ID, 65535)):
            fcntl.ioctl(self.fd, UI_SET_ABSBIT, code)
            # struct uinput_abs_setup: u16 code, pad, input_absinfo (value, min, max, fuzz, flat, res)
            fcntl.ioctl(self.fd, UI_ABS_SETUP, struct.pack("HxxiiiiiI", code, 0, 0, maximum, 0, 0, 0))
        fcntl.ioctl(self.fd, UI_DEV_SETUP, struct.pack("HHHH80sI", BUS_VIRTUAL, 0x1209, 0xCA7, 1, NAME, 0))
        fcntl.ioctl(self.fd, UI_DEV_CREATE)

    def _emit(self, *events):
        data = b"".join(struct.pack("qqHHi", 0, 0, t, c, v) for t, c, v in events)
        os.write(self.fd, data + struct.pack("qqHHi", 0, 0, EV_SYN, 0, 0))

    def event(self, kind, slot, nx, ny):
        x = max(0, min(self.w - 1, round(nx * (self.w - 1))))
        y = max(0, min(self.h - 1, round(ny * (self.h - 1))))
        if kind == "down":
            self.ids[slot] = self.next_id
            self.next_id = self.next_id % 65535 + 1
            evs = [(EV_ABS, ABS_MT_SLOT, slot), (EV_ABS, ABS_MT_TRACKING_ID, self.ids[slot]),
                   (EV_ABS, ABS_MT_POSITION_X, x), (EV_ABS, ABS_MT_POSITION_Y, y),
                   (EV_ABS, ABS_X, x), (EV_ABS, ABS_Y, y)]
            if len(self.ids) == 1:
                evs.append((EV_KEY, BTN_TOUCH, 1))
            self._emit(*evs)
        elif kind == "move" and slot in self.ids:
            self._emit((EV_ABS, ABS_MT_SLOT, slot), (EV_ABS, ABS_MT_POSITION_X, x),
                       (EV_ABS, ABS_MT_POSITION_Y, y), (EV_ABS, ABS_X, x), (EV_ABS, ABS_Y, y))
        elif kind == "up" and slot in self.ids:
            del self.ids[slot]
            evs = [(EV_ABS, ABS_MT_SLOT, slot), (EV_ABS, ABS_MT_TRACKING_ID, -1)]
            if not self.ids:
                evs.append((EV_KEY, BTN_TOUCH, 0))
            self._emit(*evs)
        return x, y

    def close(self):
        fcntl.ioctl(self.fd, UI_DEV_DESTROY)
        os.close(self.fd)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--size", default="1920x720", help="headless output size")
    ap.add_argument("--host", required=True, help="the sender's address")
    ap.add_argument("--port", type=int, default=5601)
    ap.add_argument("--seconds", type=float, default=0)
    args = ap.parse_args()
    w, h = map(int, args.size.split("x"))

    ts = Touchscreen(w, h)
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.settimeout(0.2)

    def hello():
        while True:
            sock.sendto(b"HELLO", (args.host, args.port))
            time.sleep(1)

    threading.Thread(target=hello, daemon=True).start()
    print(f"touch device {NAME.decode()} {w}x{h}, events from {args.host}:{args.port}", flush=True)
    end = time.monotonic() + args.seconds if args.seconds else None
    try:
        while end is None or time.monotonic() < end:
            try:
                data, _ = sock.recvfrom(256)
            except socket.timeout:
                continue
            parts = data.decode(errors="replace").split()
            if len(parts) == 5 and parts[0] == "T":
                x, y = ts.event(parts[1], int(parts[2]), float(parts[3]), float(parts[4]))
                print(f"{parts[1]} slot {parts[2]} -> {x},{y}", flush=True)
    except KeyboardInterrupt:
        pass
    finally:
        ts.close()


if __name__ == "__main__":
    main()
