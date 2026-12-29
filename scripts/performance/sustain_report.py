"""Report only complete, stable-process traces from sustain.py."""
import json
from pathlib import Path
import sys

from resources import interval


def summarize(rows):
    if not rows or rows[0]["event"] != "start" or rows[-1]["event"] != "complete":
        raise ValueError("Incomplete trace")
    markers = [row for row in rows if row["event"] not in ("start", "sample", "roles", "complete")]
    if [m["event"] for m in markers] != ["idle", "playing", "played", "paused", "done"]:
        raise ValueError("Invalid checkpoint sequence")
    if [m["playing"] for m in markers] != [False, True, True, False, False]:
        raise ValueError("Unexpected playback state")
    if markers[2]["position"] <= markers[1]["position"] or markers[4]["position"] != markers[3]["position"]:
        raise ValueError("Unexpected playback progress")
    roles, = [r["roles"] for r in rows if r["event"] == "roles"]
    lines = ["| Phase | Process | CPU % | Wakeups/s | Mean power (mW) | Footprint start / peak / end (MiB) |",
             "| --- | --- | ---: | ---: | ---: | ---: |"]
    identities = None
    for phase in ("idle", "playing", "paused"):
        samples = [r for r in rows if r["event"] == "sample" and r["phase"] == phase]
        if [s["index"] for s in samples] != list(range(rows[0]["samples"] + 1)):
            raise ValueError(f"Missing {phase} samples")
        if any(s["processes"].keys() != roles.keys() for s in samples):
            raise ValueError("Process set changed")
        for sample in samples:
            current = {pid: p["startEpochMs"] for pid, p in sample["processes"].items()}
            if identities is not None and identities != current:
                raise ValueError("Process changed across phases")
            identities = current
        for name, group in [("Total", list(roles)), *[(name, [pid]) for pid, name in roles.items()]]:
            series = [{int(pid): s["processes"][pid] for pid in group} for s in samples]
            durations = [s["interval"]["seconds"] for s in samples[1:]]
            for a, b, dt in zip(series, series[1:], durations):
                interval(a, b, dt)
            delta = interval(series[0], series[-1], sum(durations))
            memory = [sum(s["physicalFootprintBytes"] for s in point.values()) / 2**20 for point in series]
            energy = f"{delta['energyNj']/1e6/sum(durations):.3f}" if "energyNj" in delta else "n/a"
            lines.append(f"| {phase} | {name} | {delta['cpuPercent']:.3f} | "
                         f"{delta['wakeupsPerSecond']:.2f} | {energy} | "
                         f"{memory[0]:.1f} / {max(memory):.1f} / {memory[-1]:.1f} |")
    return "\n".join(lines)


if __name__ == "__main__":
    print(summarize([json.loads(line) for line in Path(sys.argv[1]).read_text().splitlines()]))
