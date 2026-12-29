import json
import plistlib
from pathlib import Path
import subprocess
import sys
import tempfile
from queue import Queue
import unittest
from unittest.mock import Mock, patch

from native_build import ROOT, probe_source, review_queue
from native_run import capture, check, require_desktop, UnsafeRun
from report import NATIVE, summarize
from test_report import example


class NativeTest(unittest.TestCase):
    def test_silent_tracks_keep_distinct_uris(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory(suffix=".noindex")))
        media = root / "media"
        data = root / "com.rianjs.retune.performance"
        subprocess.run([sys.executable, ROOT / "apps/desktop/performance/native_fixture.py",
                        "--count", "2", "--media-dir", media, "--data-dir", data],
                       stdout=subprocess.DEVNULL, check=True)
        tracks = json.loads((data / "library.json").read_text())["library"]["tracks"]
        self.assertEqual(len(tracks), 2)
        for i, track in enumerate(tracks):
            path = media.resolve() / f"{i:05}.wav"
            self.assertEqual(path.as_uri(), track["uri"])
            self.assertTrue(path.samefile(media / "silence.wav"))
            if sys.platform == "darwin":
                self.assertEqual(path.readlink(), Path("silence.wav"))

    def test_library_size_changes_only_expected_count(self):
        small = probe_source(4000)
        large = probe_source(50000)
        self.assertEqual(small.replace(b"librarySize = 4000", b"librarySize = 50000"), large)
        self.assertNotEqual(small, large)
        self.assertIn(b'aria-setsize="4100"', large)
        self.assertRaises(ValueError, probe_source, 5000)

    def test_batches_reference_unique_sources(self):
        fixture = review_queue(8000)
        ids = [b["sourceIds"][0] for b in fixture["batches"]]
        self.assertEqual(len(set(ids)), 8000)
        self.assertEqual(ids, [row["stableId"] for row in fixture["rows"]])
        self.assertEqual(fixture["rows"][-1]["album"], "Batch 8000")
        self.assertEqual(set(ids), fixture["matches"].keys())
        self.assertTrue(all(not match["candidates"] for match in fixture["matches"].values()))

    @patch("native_run.validate")
    @patch("native_run.trial", return_value={"durations": {"search": 1}})
    def test_untimed_mode_rejects_measurements(self, trial, validate):
        self.assertRaises(UnsafeRun, check, "study")
        trial.assert_called_once_with("study", "before", None)

    def test_untimed_mode_needs_no_timestamps(self):
        events = Queue()
        for event in ("ready", "opening", "review", "done"):
            events.put((None, json.dumps(dict(event=event, viewport=[100, 100], durations={}))))
        self.assertEqual(capture(events, None, None)["durations"], {})

    def test_window_timings_use_host_clock(self):
        events = Queue()
        for ms, event in [(500, "ready"), (4000, "opening"), (4300, "review"), (5200, "done")]:
            events.put((ms * 1000000, json.dumps(dict(event=event, viewport=[100, 100], durations={}))))
        result = capture(events, 100000000, Mock())
        self.assertEqual(result["durations"], {"startup": 400, "review": 300})

    def test_bad_sequence(self):
        for message in [None, (1, '{"event":"done"}'), (1, '{"event":"error"}')]:
            events = Queue()
            events.put(message)
            self.assertRaises(UnsafeRun, capture, events, 0, Mock())

    def test_report_requires_same_windows_and_actions(self):
        data = dict(example(2), kind="native", viewports={"main": [1120,720], "importer": [1320,840]})
        for pair in data["pairs"]:
            for sample in pair.values():
                sample.update(viewports=data["viewports"], durations=dict.fromkeys(NATIVE, 10))
        self.assertIn("Open Last.fm queue", summarize(data))
        sample["viewports"] = {}
        self.assertRaises(ValueError, summarize, data)
        sample["viewports"] = data["viewports"]
        sample["durations"].pop("play")
        self.assertRaises(ValueError, summarize, data)

    @patch("native_run.output")
    def test_requires_visible_session(self, output):
        session = {"kCGSSessionOnConsoleKey": True, "kCGSessionLoginDoneKey": True}
        output.return_value = plistlib.dumps({"IOConsoleUsers": [session]}).decode()
        require_desktop()
        session["CGSSessionScreenIsLocked"] = True
        output.return_value = plistlib.dumps({"IOConsoleUsers": [session]}).decode()
        self.assertRaises(UnsafeRun, require_desktop)
        output.return_value = plistlib.dumps({"IOConsoleUsers": []}).decode()
        self.assertRaises(UnsafeRun, require_desktop)

    def test_combined_median_sums_each_launch_first(self):
        data = dict(example(4), kind="native", tracks=50000, viewports={"main": [1120, 688]})
        for index, pair in enumerate(data["pairs"]):
            for sample in pair.values():
                durations = dict.fromkeys(NATIVE, 1)
                durations[list(NATIVE)[index]] = 101
                sample.update(viewports=data["viewports"], durations=durations)
        report = summarize(data)
        self.assertIn("50,000 tracks", report)
        data["provisional"] = {"reason": "Indexer active."}
        self.assertIn("**Provisional.** Indexer active.", summarize(data))
        self.assertIn("Combined wait | 111.0 | 111.0", report)

    def test_legacy_native_samples_include_combined_wait(self):
        data = json.loads((ROOT / "docs/performance/native-v1.json").read_text())
        self.assertNotIn("tracks", data)
        self.assertIn("Combined wait | 1395.9 | 857.8 | 38.5%", summarize(data))
