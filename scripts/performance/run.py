"""Run balanced pairs, writing results only after both arms pass preflight."""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import subprocess
import time

from prepare import digest
from conditions import Guard, UnsafeRun, output


def trial(directory, arm, guard):
    conditions = guard.verify(boundary=True)
    command = ["node", Path(__file__).with_name("browser.mjs"), directory, arm, "--guarded-trial"]
    with subprocess.Popen(command, stdout=subprocess.PIPE, text=True) as child:
        try:
            deadline = time.monotonic() + 75
            while True:
                try:
                    data, _ = child.communicate(timeout=5)
                    break
                except subprocess.TimeoutExpired:
                    guard.verify()
                    if time.monotonic() > deadline:
                        raise UnsafeRun("Browser timed out")
            if child.returncode:
                raise UnsafeRun(f"{arm} browser failed")
            return dict(json.loads(data), conditions=conditions)
        finally:
            if child.poll() is None:
                child.kill()


def order(index):
    return ("after", "before") if index % 2 else ("before", "after")


def run(directory, pairs):
    builds = json.loads((directory / "builds.json").read_text())
    if builds["before"]["fixture"] != builds["after"]["fixture"]:
        raise UnsafeRun("Different fixture generators")
    for arm in ("before", "after"):
        if digest(directory / arm) != builds[arm]["bundle"]:
            raise UnsafeRun(f"Changed {arm} bundle")
    guard = Guard()
    workload = hashlib.sha256(Path(__file__).with_name("browser.mjs").read_bytes()).hexdigest()
    result = dict(schema=1, workload=workload, builds=builds, machine=output("sysctl", "-n", "hw.model").strip(),
                  macOS=platform.mac_ver()[0], node=output("node", "-v").strip(),
                  start=guard.first, pairs=[])
    for i in range(pairs):
        pair = {arm: trial(directory, arm, guard) for arm in order(i)}
        result["end"] = guard.verify(boundary=True)
        for sample in pair.values():
            for key in ("webkit", "playwright"):
                if sample[key] != result.setdefault(key, sample[key]):
                    raise UnsafeRun("Browser or driver changed during the run")
        result["pairs"].append(pair)
        print(f"Verified pair {i + 1}/{pairs}", flush=True)
    result["checks"] = guard.checks
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("result", type=Path)
    parser.add_argument("--pairs", type=int, default=10)
    args = parser.parse_args()
    if args.pairs < 2 or args.pairs % 2:
        parser.error("Use a positive even number of pairs")
    if args.result.exists():
        parser.error("Choose a new result path")
    try:
        result = run(args.directory, args.pairs)
    except UnsafeRun as error:
        parser.exit(1, f"Discarded run: {error}\n")
    with args.result.open("x") as f:
        json.dump(result, f, indent=2)
        f.write("\n")
