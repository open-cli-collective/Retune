"""Trace a stable desktop process group through idle, playback and pause."""
import argparse
import json
import os
from pathlib import Path
import plistlib
from queue import Empty, Queue
import shutil
import subprocess
import tempfile
from threading import Thread
import time

from conditions import Guard, UnsafeRun, output
from native_run import read_events
from resources import interval
from native_build import digest, sha
from sustain_build import PROBE

HELPERS = {"com.apple.WebKit." + name for name in ("GPU", "Networking", "WebContent")}


def helpers():
    result = {}
    for line in output("ps", "-axo", "pid=,comm=").splitlines():
        pid, path = line.strip().split(maxsplit=1)
        name = Path(path).name
        if name in HELPERS:
            result[int(pid)] = name
    return result


def locked():
    registry = plistlib.loads(output("ioreg", "-a", "-n", "Root", "-d1").encode())
    sessions = [s for s in registry["IOConsoleUsers"] if s.get("kCGSSessionOnConsoleKey")]
    if len(sessions) != 1 or not sessions[0].get("kCGSessionLoginDoneKey"):
        raise UnsafeRun("Unknown console state")
    return bool(sessions[0].get("CGSSessionScreenIsLocked"))


def checkpoint(events, expected, guard):
    for _ in range(12):
        try:
            entry = events.get(timeout=3)
        except Empty:
            guard.verify()
            continue
        if entry is None:
            raise UnsafeRun("Study process exited early")
        event = json.loads(entry[1])
        if event["event"] != expected or event["playing"] != (expected in ("playing", "played")):
            raise UnsafeRun(f"Unexpected checkpoint: {event}")
        return event
    raise UnsafeRun(f"Timeout waiting for {expected}")


def proceed(app):
    app.stdin.write(b"next\n")
    app.stdin.flush()


def run(args):
    root = args.directory.resolve()
    meta = json.loads((root / "sustain.json").read_text())
    fixture = root / "com.rianjs.retune.performance"
    if (meta["fixture"] != digest(fixture) or meta["binary"] != sha(root / "study")
            or meta["probe"] != sha(PROBE) or meta["audio"] != sha(root / "media/silence.wav")
            or not (root / "media/00000.wav").samefile(root / "media/silence.wav")):
        raise UnsafeRun("Changed study inputs")
    with tempfile.TemporaryDirectory(dir=root) as tmp, args.trace.open("x", buffering=1) as file:
        def emit(**row):
            print(json.dumps(row, allow_nan=False), file=file)

        data = Path(tmp) / "data"
        shutil.copytree(fixture, data)
        env = {k: v for k, v in os.environ.items() if not k.startswith("RETUNE_")}
        env["RETUNE_DATA_DIR"] = str(data)
        env["RETUNE_STUDY_URI"] = (root / "media/00000.wav").as_uri()
        env["RETUNE_STUDY_CYCLES"] = str(args.cycles)
        guard = Guard()
        screen = locked()
        existing = helpers()
        emit(event="start", conditions=guard.first, locked=screen, build=meta,
             interval=args.interval, samples=args.samples, warmup=args.warmup, cycles=args.cycles)
        events = Queue()
        with subprocess.Popen([root / "study"], env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE) as app:
            Thread(target=read_events, args=(app.stdout, events, False), daemon=True).start()
            try:
                group = None
                identities = None
                for phase in ["idle"] + ["playing", "paused"] * args.cycles:
                    marker = checkpoint(events, phase, guard)
                    emit(**marker)
                    print(marker, flush=True)
                    wait(args.warmup, guard, screen)
                    current = {pid: role for pid, role in helpers().items() if pid not in existing}
                    if group is None:
                        if set(current.values()) != HELPERS or len(current) != len(HELPERS):
                            raise UnsafeRun(f"Ambiguous WebKit processes: {current}")
                        group = current
                        roles = {app.pid: "Retune", **group}
                        emit(event="roles", roles=roles)
                    if current != group:
                        raise UnsafeRun("WebKit processes changed")
                    for i in range(args.samples + 1):
                        if i:
                            wait(args.interval, guard, screen)
                        now = {pid: json.loads(output(str(args.probe.resolve()), str(pid))) for pid in roles}
                        stamp = time.monotonic()
                        starts = {pid: entry["startEpochMs"] for pid, entry in now.items()}
                        if identities is not None and starts != identities:
                            raise UnsafeRun("Process changed across phases")
                        identities = starts
                        change = interval(previous, now, stamp - last) if i else None
                        emit(event="sample", phase=phase, index=i, processes=now, interval=change)
                        previous, last = now, stamp
                    guard.verify(boundary=True)
                    proceed(app)
                    if phase == "playing":
                        played = checkpoint(events, "played", guard)
                        if played["position"] <= marker["position"]:
                            raise UnsafeRun("Playback did not advance")
                        emit(**played)
                        proceed(app)
                    elif phase == "paused":
                        done = checkpoint(events, "done", guard)
                        if done["position"] != marker["position"]:
                            raise UnsafeRun("Playback advanced after pause")
                        emit(**done)
                if {p: v for p, v in helpers().items() if p not in existing} != group:
                    raise UnsafeRun("Unexpected WebKit process at end")
            finally:
                if app.poll() is None:
                    app.terminate()
                    try:
                        app.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        app.kill()
        for _ in range(10):
            if not group.keys() & helpers().keys():
                break
            time.sleep(0.5)
        else:
            raise UnsafeRun("Cannot attribute surviving helpers")
        emit(event="complete", conditions=guard.verify(boundary=True), checks=guard.checks)


def wait(seconds, guard, screen):
    deadline = time.monotonic() + seconds
    while (left := deadline - time.monotonic()) > 0:
        time.sleep(min(4, left))
        guard.verify()
        if screen != locked():
            raise UnsafeRun("Screen lock changed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("directory", "probe", "trace"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--interval", type=int, default=10)
    parser.add_argument("--samples", type=int, default=18)
    parser.add_argument("--warmup", type=int, default=15)
    parser.add_argument("--cycles", type=int, default=1)
    args = parser.parse_args()
    if min(args.samples, args.interval, args.warmup, args.cycles) <= 0:
        parser.error("Use positive intervals and sample counts")
    try:
        run(args)
    except UnsafeRun as error:
        parser.exit(1, f"Invalid trace: {error}\n")
