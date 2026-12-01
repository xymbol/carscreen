#!/usr/bin/python3
"""Write run.json for a car session: car, its Bluetooth name, commit and settings.

Usage: run-info.py <out.json> <car address> <settings>   (RUN_LABEL names the run)
"""
import json
import os
import subprocess
import sys
import time

out, car, settings = sys.argv[1:4]


def run(*cmd):
    try:
        return subprocess.run(cmd, capture_output=True, text=True, timeout=5).stdout
    except (OSError, subprocess.TimeoutExpired):
        return ""


name = next((line.split(":", 1)[1].strip() for line in run("bluetoothctl", "info", car).splitlines()
             if line.strip().startswith("Name:")), "")
commit = run("git", "rev-parse", "--short", "HEAD").strip()
if run("git", "status", "--porcelain", "--untracked-files=no").strip():
    commit += "-dirty"
with open(out, "w") as f:
    json.dump({"started": round(time.time(), 3), "car": car, "car_name": name, "commit": commit,
               "settings": settings, "label": os.environ.get("RUN_LABEL", "")}, f, indent=1)
