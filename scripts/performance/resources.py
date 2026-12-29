"""Stream a guarded macOS resource trace for explicitly attributed processes."""
import argparse
import json
from pathlib import Path
import time

from conditions import Guard, UnsafeRun, output

COUNTERS = ("cpuNs", "interruptWakeups", "diskReadBytes", "diskWriteBytes")


def interval(previous, current, elapsed):
    if elapsed <= 0 or previous.keys() != current.keys():
        raise UnsafeRun("Invalid sampling interval or process set")
    totals = dict.fromkeys(COUNTERS, 0)
    for key in ("energyNj", "instructions"):
        available = [key in sample for readings in (previous, current) for sample in readings.values()]
        if all(available):
            totals[key] = 0
        elif any(available):
            raise UnsafeRun(f"Inconsistent {key} availability")
    footprint = 0
    for pid, sample in current.items():
        old = previous[pid]
        if sample["startEpochMs"] != old["startEpochMs"] or sample["pid"] != pid:
            raise UnsafeRun(f"Process {pid} changed identity")
        footprint += sample["physicalFootprintBytes"]
        for key in totals:
            delta = sample[key] - old[key]
            if delta < 0:
                raise UnsafeRun(f"{key} regressed for process {pid}")
            totals[key] += delta
    return dict(totals, seconds=elapsed, cpuPercent=100 * totals["cpuNs"] / (elapsed * 1e9),
                summedFootprintBytes=footprint, wakeupsPerSecond=totals["interruptWakeups"] / elapsed)


def capture(args):
    guard = Guard()
    with args.trace.open("x", buffering=1) as stream:
        def emit(**row):
            print(json.dumps(row, allow_nan=False), file=stream)

        emit(event="start", schema=1, scenario=args.scenario, revision=args.revision,
             conditions=guard.first, intervalSeconds=args.interval, samples=args.samples)
        for index in range(args.samples + 1):
            if index:
                deadline = stamp + args.interval
                while (remaining := deadline - time.monotonic()) > 0:
                    time.sleep(min(5, remaining))
                    guard.verify()
            current = {pid: json.loads(output(str(args.probe.resolve()), str(pid))) for pid in args.pids}
            now = time.monotonic()
            stats = interval(previous, current, now - stamp) if index else None
            emit(event="sample", index=index, processes=current, interval=stats)
            stamp, previous = now, current
        emit(event="complete", conditions=guard.verify(boundary=True), checks=guard.checks)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("probe", type=Path)
    parser.add_argument("trace", type=Path)
    parser.add_argument("--scenario", required=True)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--samples", type=int, default=60)
    parser.add_argument("--interval", type=int, default=5)
    parser.add_argument("pids", nargs="+", type=int)
    args = parser.parse_args()
    if min(args.samples, args.interval, *args.pids) <= 0 or len(args.pids) != len(set(args.pids)):
        parser.error("Use positive counts, intervals and distinct positive PIDs")
    try:
        capture(args)
    except UnsafeRun as error:
        parser.exit(1, f"Invalid trace: {error}\n")
