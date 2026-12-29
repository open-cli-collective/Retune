"""Render a verified, balanced desktop or WebKit comparison as Markdown."""
import json
import math
from pathlib import Path
from statistics import median
import sys

from run import order

ACTIONS = {"search": "Library search", "clear": "Clear library search",
           "importFilter": "Filter review queue", "importClear": "Clear review filter"}


NATIVE = {
    "startup": "Launch to library", "search": "Library search", "clear": "Clear library search",
    "sort": "Sort by plays", "reverse": "Reverse plays order", "playlist": "Open playlist",
    "library": "Return to library", "play": "Double-click to Pause control",
    "review": "Open Last.fm queue", "importFilter": "Filter review queue",
    "importClear": "Clear review filter",
}


def summarize(data):
    native = data.get("kind") == "native"
    actions = NATIVE if native else ACTIONS
    pairs = data["pairs"]
    if data["schema"] != 1 or not pairs or len(pairs) % 2:
        raise ValueError("Expected an even number of complete pairs")

    def verify(status):
        runner = status["runner"]
        paused = status["relay"] == "paused" and runner is None
        ready = (status["relay"] == "ready" and bool(runner)
                 and 0 <= status["heartbeatAgeSeconds"] <= 30)
        if status["power"] != "AC" or not (ready or paused) or runner != data["start"]["runner"]:
            raise ValueError("Unverified environment")

    verify(data["start"])
    verify(data["end"])
    if data["checks"] < 1 + 3 * len(pairs):
        raise ValueError("Missing trial checks")
    for i, pair in enumerate(pairs):
        if tuple(pair) != order(i):
            raise ValueError("Missing arm or wrong trial order")
        for sample in pair.values():
            verify(sample["conditions"])
            if native:
                if sample["viewports"] != data["viewports"]:
                    raise ValueError("Changed window size")
            elif sample["webkit"] != data["webkit"] or sample["playwright"] != data["playwright"]:
                raise ValueError("Changed browser")
            if sample["durations"].keys() != actions.keys():
                raise ValueError("Changed browser or workload")
            if not all(math.isfinite(v) and v > 0 for v in sample["durations"].values()):
                raise ValueError("Invalid duration")

    before, after = (data["builds"][arm] for arm in order(0))
    if native:
        title = "Retune native comparison"
        platform = "Tauri"
        if "tracks" in data:
            platform += f" · {data['tracks']:,} tracks"
            actions = {**actions, None: "Combined wait"}
        note = ("Release builds with real IPC and isolated fixtures. Timings in ms include "
                "a frame after the expected UI state. Playback measures the control change.")
    elif before["fixture"] != after["fixture"]:
        raise ValueError("Fixture mismatch")
    else:
        title = "Retune WebKit comparison"
        platform = f"WebKit {data['webkit']}"
        note = ("Synthetic input to the animation frame after the expected rows appeared, in ms. "
                "The browser uses simulated IPC. Negative savings indicate slower responses.")
    lines = [f"# {title}", "",
             f"`{before['commit'][:8]}` → `{after['commit'][:8]}` · {len(pairs)} alternating pairs · "
             f"{platform} · {data['machine']} · macOS {data['macOS']}", "", note, "",
             "| Action | Before p50 | After p50 | Saved | Before p95 | After p95 |",
             "| --- | ---: | ---: | ---: | ---: | ---: |"]
    if "provisional" in data:
        lines[2:2] = [f"**Provisional.** {data['provisional']['reason']}", ""]
    for key, name in actions.items():
        def value(sample):
            durations = sample["durations"]
            return sum(durations.values()) if key is None else durations[key]

        arms = [sorted(value(p[arm]) for p in pairs) for arm in order(0)]
        a, b = map(median, arms)
        tails = [f"{v[math.ceil(.95 * len(v)) - 1]:.1f}" if len(v) >= 20 else "—" for v in arms]
        lines.append(f"| {name} | {a:.1f} | {b:.1f} | {(1-b/a):.1%} | {tails[0]} | {tails[1]} |")
    if None in actions:
        lines.extend(["", "Combined wait sums the 11 measured intervals per launch before computing "
                      "percentiles. It excludes the settling delays between actions."])
    if len(pairs) < 20:
        lines.extend(["", "Pilot only. Fewer than 20 pairs, so p95 is omitted."])
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    print(summarize(json.loads(Path(sys.argv[1]).read_text())), end="")
