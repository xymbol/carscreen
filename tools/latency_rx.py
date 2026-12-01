#!/usr/bin/python3
"""Receive the RTP H.264 stream from tools/stream_tx.py, decode it, read the timestamp stripes
and report glass-to-decode latency (sender frame time to decoded frame here), corrected by the
clock offset the sender measures.

Also answers the sender's clock pings, and forwards touch events (from --taps or the window
with --show) back to tools/touch_rx.py on the laptop, which registers by sending HELLO.

Runs on the receiving machine: /usr/bin/python3 latency_rx.py --seconds 30 --out result.json
"""
import argparse
import json
import socket
import statistics
import sys
import threading
import time
from pathlib import Path

import gi

gi.require_version("Gst", "1.0")
gi.require_version("GstApp", "1.0")
from gi.repository import GLib, Gst  # noqa: E402

sys.path.insert(0, str(Path(__file__).parent))
import stripes  # noqa: E402

DECODERS = {
    "avdec": "avdec_h264 max-threads=1",
    "vulkan": "vulkanh264dec ! vulkandownload",
}


class State:
    offset_ms = None  # receiver clock minus sender clock
    rtt_ms = None
    touch_addr = None
    samples = []
    bad = 0


def control(port, state, taps):
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("0.0.0.0", port))
    while True:
        data, addr = sock.recvfrom(256)
        parts = data.decode(errors="replace").split()
        if not parts:
            continue
        if parts[0] == "P":
            sock.sendto(f"Q {parts[1]} {time.time_ns()}".encode(), addr)
        elif parts[0] == "OFF":
            state.offset_ms, state.rtt_ms = float(parts[1]), float(parts[2])
        elif parts[0] == "HELLO":
            first = state.touch_addr is None
            state.touch_addr = addr
            if first and taps:
                threading.Thread(target=send_taps, args=(sock, state, taps), daemon=True).start()


def send_taps(sock, state, taps):
    """Taps as normalized x,y pairs: down, a short move, up, one per second."""
    time.sleep(1)
    for i, (x, y) in enumerate(taps):
        for kind, dx in (("down", 0), ("move", 0.01), ("up", 0.01)):
            sock.sendto(f"T {kind} 0 {x + dx:.4f} {y:.4f}".encode(), state.touch_addr)
            time.sleep(0.05)
        print(f"tap {i}: {x:.3f},{y:.3f}", flush=True)
        time.sleep(1)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=5600)
    ap.add_argument("--decoder", choices=DECODERS, default="avdec")
    ap.add_argument("--seconds", type=float, default=0)
    ap.add_argument("--out", help="write samples and summary as JSON")
    ap.add_argument("--taps", default="", help="e.g. 0.25,0.5;0.75,0.5 (normalized)")
    args = ap.parse_args()
    taps = [tuple(map(float, t.split(","))) for t in args.taps.split(";") if t]

    state = State()
    threading.Thread(target=control, args=(args.port + 1, state, taps), daemon=True).start()

    Gst.init(None)
    caps = "application/x-rtp,media=video,encoding-name=H264,clock-rate=90000,payload=96"
    pipeline = Gst.parse_launch(
        f'udpsrc port={args.port} caps="{caps}" buffer-size=4194304 ! rtph264depay ! h264parse ! '
        f"{DECODERS[args.decoder]} ! videoconvert ! video/x-raw,format=GRAY8 ! "
        f"appsink name=sink sync=false drop=true max-buffers=1 emit-signals=true")
    sink = pipeline.get_by_name("sink")

    def on_sample(appsink):
        now = time.time_ns() / 1e6
        sample = appsink.emit("pull-sample")
        s = sample.get_caps().get_structure(0)
        w, h = s.get_value("width"), s.get_value("height")
        buf = sample.get_buffer()
        ok, info = buf.map(Gst.MapFlags.READ)
        if not ok:
            return Gst.FlowReturn.OK
        stride = (w + 3) // 4 * 4  # GStreamer GRAY8 rows are 4-byte aligned
        low = stripes.read(info.data, w, h, stride)
        buf.unmap(info)
        if low is None:
            state.bad += 1
        elif state.offset_ms is not None:
            sender_now = now - state.offset_ms
            sent = stripes.unwrap(low, int(sender_now))
            state.samples.append(sender_now - sent)
        return Gst.FlowReturn.OK

    sink.connect("new-sample", on_sample)
    pipeline.set_state(Gst.State.PLAYING)

    def report():
        recent = state.samples[-120:]
        if recent:
            print(f"n={len(state.samples)} bad={state.bad} last120 p50={statistics.median(recent):.1f}ms "
                  f"min={min(recent):.1f} max={max(recent):.1f} offset={state.offset_ms:.2f} "
                  f"rtt={state.rtt_ms:.2f}", flush=True)
        else:
            print(f"waiting: frames read={len(state.samples)} bad={state.bad} "
                  f"offset={state.offset_ms}", flush=True)
        return True

    loop = GLib.MainLoop()
    GLib.timeout_add(2000, report)
    if args.seconds:
        GLib.timeout_add(int(args.seconds * 1000), loop.quit)
    try:
        loop.run()
    except KeyboardInterrupt:
        pass
    pipeline.set_state(Gst.State.NULL)

    xs = sorted(state.samples)
    summary = {}
    if xs:
        summary = {"n": len(xs), "bad": state.bad, "p50": xs[len(xs) // 2],
                   "p95": xs[int(len(xs) * 0.95)], "min": xs[0], "max": xs[-1],
                   "offset_ms": state.offset_ms, "rtt_ms": state.rtt_ms}
    print("summary", json.dumps(summary))
    if args.out:
        Path(args.out).write_text(json.dumps({"summary": summary, "samples": state.samples}))


if __name__ == "__main__":
    main()
