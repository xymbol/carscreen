#!/usr/bin/python3
"""Sample the laptop side of a car session once a second, as JSON lines: the Wi-Fi link to the
car (from `iw station dump`), CPU use of the whole machine and of the sender and capture
processes, and GPU busy percentage.

Usage: car-metrics.py [--iface <car card>] --out metrics.jsonl [--seconds N]
Read-only: it runs `iw` without root and reads /proc and /sys.
"""
import argparse
import glob
import json
import os
import re
import subprocess
import time

# Processes to account for, by a substring of their command line.
PROCESSES = {"sender": "carplay-sender", "capture": "portal_h264.py", "bluetooth": "carplay-bluetooth"}
TICK = os.sysconf("SC_CLK_TCK")


def car_wifi():
    """CAR_WIFI, otherwise the first built-in (PCI) Wi-Fi card, or None."""
    if os.environ.get("CAR_WIFI"):
        return os.environ["CAR_WIFI"]
    for d in sorted(glob.glob("/sys/class/net/*/wireless")):
        d = os.path.dirname(d)
        if os.path.basename(os.path.realpath(os.path.join(d, "device/subsystem"))) == "pci":
            return os.path.basename(d)
    return None


def station(iface):
    """Counters for the first station on the interface (the car's access point), or {}."""
    try:
        out = subprocess.run(["iw", "dev", iface, "station", "dump"], capture_output=True,
                             text=True, timeout=3).stdout
    except (OSError, subprocess.TimeoutExpired):
        return {}
    fields = {}
    for line in out.splitlines():
        key, _, value = line.strip().partition(":")
        value = value.strip()
        if key == "signal":
            fields["signal_dbm"] = int(value.split()[0])
        elif key in ("tx bitrate", "rx bitrate"):
            m = re.match(r"([\d.]+) MBit/s", value)
            if m:
                fields[key.replace(" ", "_") + "_mbps"] = float(m.group(1))
        elif key in ("tx retries", "tx failed", "tx packets", "rx packets", "tx bytes", "rx bytes"):
            fields[key.replace(" ", "_")] = int(value)
        elif key == "Station" or line.startswith("Station"):
            if fields:
                break
    return fields


def cpu_total():
    with open("/proc/stat") as f:
        parts = [int(x) for x in f.readline().split()[1:]]
    idle = parts[3] + parts[4]
    return sum(parts), idle


def process_ticks():
    """CPU ticks (user + system) per role, summed over matching processes."""
    ticks = dict.fromkeys(PROCESSES, 0)
    for pid in os.listdir("/proc"):
        if not pid.isdigit():
            continue
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as f:
                cmd = f.read().replace(b"\0", b" ").decode(errors="replace")
            with open(f"/proc/{pid}/stat") as f:
                stat = f.read().rsplit(")", 1)[1].split()
        except OSError:
            continue
        for role, needle in PROCESSES.items():
            if needle in cmd and "car-metrics" not in cmd:
                ticks[role] += int(stat[11]) + int(stat[12])
    return ticks


def gpu_busy():
    values = []
    for path in glob.glob("/sys/class/drm/card*/device/gpu_busy_percent"):
        try:
            with open(path) as f:
                values.append(int(f.read()))
        except (OSError, ValueError):
            pass
    return max(values) if values else None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--iface", default=car_wifi(), help="default: CAR_WIFI or the built-in Wi-Fi card")
    ap.add_argument("--out", required=True)
    ap.add_argument("--seconds", type=float, default=0, help="0: until stopped")
    args = ap.parse_args()
    if not args.iface:
        ap.error("no built-in Wi-Fi card: pass --iface or set CAR_WIFI")
    ncpu = os.cpu_count() or 1
    started = time.monotonic()
    prev_total, prev_idle = cpu_total()
    prev_ticks = process_ticks()
    prev_station = station(args.iface)
    with open(args.out, "a", buffering=1) as out:
        while not args.seconds or time.monotonic() - started < args.seconds:
            time.sleep(1)
            total, idle = cpu_total()
            ticks = process_ticks()
            st = station(args.iface)
            dt = max(total - prev_total, 1)
            row = {"t": round(time.time(), 3), "kind": "metrics",
                   "cpu_pct": round(100 * (1 - (idle - prev_idle) / dt), 1),
                   "gpu_busy_pct": gpu_busy()}
            # Per-process CPU as a percentage of one core.
            for role in PROCESSES:
                used = max(ticks[role] - prev_ticks.get(role, 0), 0)
                row[f"cpu_{role}_pct"] = round(100 * used / (dt / ncpu), 1)
            for key in ("signal_dbm", "tx_bitrate_mbps", "rx_bitrate_mbps"):
                if key in st:
                    row[key] = st[key]
            for key in ("tx_retries", "tx_failed", "tx_packets", "tx_bytes", "rx_bytes"):
                if key in st and key in prev_station:
                    row[key] = max(st[key] - prev_station[key], 0)
            out.write(json.dumps(row) + "\n")
            prev_total, prev_idle, prev_ticks, prev_station = total, idle, ticks, st


if __name__ == "__main__":
    main()
