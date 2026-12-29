"""Alternate isolated Retune release processes under the Mac Relay guard."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
from queue import Queue, Empty
import shutil
import subprocess
import tempfile
from threading import Thread
import time

from conditions import Guard, UnsafeRun, output
from native_build import probe_source, sha
from prepare import digest
from run import order
from report import summarize


def require_desktop():
    try:
        registry = plistlib.loads(output("ioreg", "-a", "-n", "Root", "-d1").encode())
        sessions = [s for s in registry["IOConsoleUsers"] if s.get("kCGSSessionOnConsoleKey")]
    except (ValueError, TypeError, AttributeError, KeyError, plistlib.InvalidFileException) as error:
        raise UnsafeRun("Cannot verify console session") from error
    if (len(sessions) != 1 or not sessions[0].get("kCGSessionLoginDoneKey")
            or sessions[0].get("CGSSessionScreenIsLocked")):
        raise UnsafeRun("Native study needs an unlocked desktop")


class NativeGuard(Guard):
    def __init__(self):
        require_desktop()
        super().__init__()

    def verify(self, *, boundary=False):
        require_desktop()
        return super().verify(boundary=boundary)


def read_events(pipe, events, timed):
    try:
        for line in pipe:
            if line.startswith(b"RETUNE_STUDY "):
                events.put((time.monotonic_ns() if timed else None, line.split(b" ", 1)[1]))
    finally:
        events.put(None)


def capture(events, start, guard):
    result = {}
    durations = {}
    deadline = time.monotonic() + 60
    next_check = time.monotonic() + 4
    for expected in ("ready", "opening", "review", "done"):
        while True:
            if time.monotonic() > deadline:
                raise UnsafeRun(f"Timeout awaiting {expected}")
            try:
                entry = events.get(timeout=max(0, next_check - time.monotonic()))
                break
            except Empty:
                if guard:
                    guard.verify()
                next_check = time.monotonic() + 4
        if entry is None:
            raise UnsafeRun(f"App exited before {expected}")
        stamp, message = entry
        event = json.loads(message)
        if event.get("event") != expected:
            raise UnsafeRun(f"Expected {expected}, got {event}")
        if expected == "ready":
            if guard:
                durations["startup"] = (stamp - start) / 1e6
            result["main"] = event["viewport"]
        elif expected == "opening":
            opened = stamp
            durations.update(event["durations"])
        elif expected == "review":
            if guard:
                durations["review"] = (stamp - opened) / 1e6
            result["importer"] = event["viewport"]
        else:
            durations.update(event["durations"])
    return dict(viewports=result, durations=durations)


def trial(directory, arm, guard):
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        data = Path(tmp) / "data"
        shutil.copytree(directory / "com.rianjs.retune.performance", data)
        env = {k: v for k, v in os.environ.items() if not k.startswith("RETUNE_")}
        if guard:
            env["RETUNE_STUDY_TIMED"] = "1"
        env["RETUNE_DATA_DIR"] = str(data)
        conditions = guard.verify(boundary=True) if guard else None
        events = Queue()
        start = time.monotonic_ns() if guard else None
        with subprocess.Popen([directory / (arm + ".bin")], env=env, stdout=subprocess.PIPE) as app:
            reader = Thread(target=read_events, args=(app.stdout, events, bool(guard)), daemon=True)
            reader.start()
            try:
                result = capture(events, start, guard)
            finally:
                if app.poll() is None:
                    app.terminate()
                    try:
                        app.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        app.kill()
                        app.wait()
                reader.join(timeout=2)
        return dict(result, conditions=conditions)


def validate(directory):
    manifest = json.loads((directory / "native.json").read_text())
    expected = hashlib.sha256(probe_source(manifest["tracks"])).hexdigest()
    if manifest["fixture"] != digest(directory / "com.rianjs.retune.performance") or manifest["probe"] != expected:
        raise UnsafeRun("Fixture or probe changed")
    audio = directory / "media/silence.wav"
    if sha(audio) != manifest["audio"] or not audio.samefile(directory / "media/00000.wav"):
        raise UnsafeRun("Silent playback fixture changed")
    for arm in order(0):
        if sha(directory / (arm + ".bin")) != manifest["builds"][arm]["binary"]:
            raise UnsafeRun(f"Changed {arm} binary")
    return manifest


def check(directory):
    validate(directory)
    for arm in order(0):
        if trial(directory, arm, None)["durations"]:
            raise UnsafeRun("Unexpected timings in functional check")
        print(f"{arm} passed both windows", flush=True)


def run(directory, pairs):
    manifest = validate(directory)
    result = dict(manifest, kind="native", schema=1, machine=output("sysctl", "-n", "hw.model").strip(),
                  macOS=platform.mac_ver()[0], pairs=[])
    guard = NativeGuard()
    result["start"] = guard.first
    for index in range(pairs):
        pair = {arm: trial(directory, arm, guard) for arm in order(index)}
        result["end"] = guard.verify(boundary=True)
        for sample in pair.values():
            if sample["viewports"] != result.setdefault("viewports", sample["viewports"]):
                raise UnsafeRun(f"Window size changed: {sample['viewports']}")
        result["pairs"].append(pair)
        print(f"Verified native pair {index+1}/{pairs}", flush=True)
    return dict(result, checks=guard.checks)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("result", type=Path, nargs="?")
    parser.add_argument("--check", action="store_true", help="Test the journey without taking timings")
    parser.add_argument("--pairs", type=int, default=20)
    args = parser.parse_args()
    if args.check:
        if args.result:
            parser.error("Functional checks do not write results")
        check(args.directory.resolve())
        raise SystemExit(0)
    if not args.result or args.pairs < 2 or args.pairs % 2 or args.result.exists():
        parser.error("Use an even number of pairs and a new output path")
    try:
        result = run(args.directory.resolve(), args.pairs)
        print(summarize(result))
    except UnsafeRun as error:
        parser.exit(1, f"Discarded native comparison: {error}\n")
    with args.result.open("x") as file:
        json.dump(result, file, indent=2)
        file.write("\n")
