import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from sustain import helpers
from sustain_build import create_source
from sustain_report import summarize


def trace():
    rows = [dict(event="start", samples=1), dict(event="roles", roles={"1":"Retune"})]
    for i, phase in enumerate(("idle", "playing", "played", "paused", "done")):
        rows.append(dict(event=phase, playing=phase in ("playing", "played"), position=0 if i < 2 else 10))
        if phase in ("played", "done"):
            continue
        for index in (0, 1):
            sample = dict(pid=1, startEpochMs=1, cpuNs=index*10000000, energyNj=index*3000000,
                          interruptWakeups=index*4, diskReadBytes=0, diskWriteBytes=0,
                          physicalFootprintBytes=2**20)
            rows.append(dict(event="sample", phase=phase, index=index, processes={"1":sample},
                             interval={"seconds":2} if index else None))
    return [*rows, dict(event="complete")]


class SustainTest(unittest.TestCase):
    def test_build_requires_fresh_directory_even_without_src(self):
        with tempfile.TemporaryDirectory(suffix=".noindex") as root:
            directory = Path(root)
            media = directory / "media"
            media.mkdir()
            (media / "silence.wav").write_bytes(b"existing")
            self.assertRaises(FileExistsError, create_source, directory)
            self.assertFalse((directory / "src").exists())
            self.assertEqual(create_source(directory / "fresh"), directory / "fresh/src")

    def test_units(self):
        self.assertIn("| playing | Total | 0.500 | 2.00 | 1.500 | 1.0 / 1.0 / 1.0 |",
                      summarize(trace()))

    def test_repeated_cycles_have_independent_windows(self):
        rows = trace()
        rows[0]["cycles"] = 2
        self.assertRaises(ValueError, summarize, rows)
        rows[-1:-1] = trace()[5:-1]
        report = summarize(rows)
        self.assertIn("| playing 1 | Total |", report)
        self.assertIn("| paused 2 | Total |", report)
        rows[-2]["position"] += 1
        self.assertRaises(ValueError, summarize, rows)

    def test_unexpected_readings(self):
        rows = trace()
        rows.insert(-1, rows[-3])
        self.assertRaises(ValueError, summarize, rows)

    def test_incomplete_and_missing_sample(self):
        self.assertRaises(ValueError, summarize, trace()[:-1])
        rows = trace()
        rows.pop(4)
        self.assertRaises(ValueError, summarize, rows)

    def test_paused_progress_and_pid_changes_invalidate(self):
        rows = trace()
        rows[-2]["position"] += 1
        self.assertRaises(ValueError, summarize, rows)
        rows = trace()
        for row in rows:
            if row.get("phase") == "paused":
                row["processes"]["1"]["startEpochMs"] += 1
        self.assertRaises(ValueError, summarize, rows)

    @patch("sustain.output", return_value=" 1 /A B/com.apple.WebKit.GPU\n  2 /unrelated")
    def test_helper_names(self, _):
        self.assertEqual(helpers(), {1:"com.apple.WebKit.GPU"})
