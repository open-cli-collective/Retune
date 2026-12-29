import unittest

from resources import interval, UnsafeRun


class ResourcesTest(unittest.TestCase):
    def setUp(self):
        self.old = {pid: dict(pid=pid, startEpochMs=42, cpuNs=1, interruptWakeups=2,
                              diskReadBytes=3, diskWriteBytes=4, physicalFootprintBytes=50)
                    for pid in (7, 8)}
        self.new = {pid: dict(sample, cpuNs=500000001, interruptWakeups=12, diskWriteBytes=7)
                    for pid, sample in self.old.items()}

    def test_units_and_sums(self):
        result = interval(self.old, self.new, 5)
        self.assertEqual(result["cpuPercent"], 20)
        self.assertEqual(result["summedFootprintBytes"], 100)
        self.assertEqual(result["wakeupsPerSecond"], 4)
        self.assertEqual(result["diskReadBytes"], 0)
        self.assertEqual(result["diskWriteBytes"], 6)

    def test_extended_counters_are_optional_and_consistent(self):
        self.assertNotIn("energyNj", interval(self.old, self.new, 1))
        for sample in self.old.values():
            sample.update(energyNj=100, instructions=40)
        self.assertRaises(UnsafeRun, interval, self.old, self.new, 1)
        for sample in self.new.values():
            sample.update(energyNj=175, instructions=70)
        result = interval(self.old, self.new, 1)
        self.assertEqual((result["energyNj"], result["instructions"]), (150, 60))
        self.new[7]["energyNj"] = 99
        self.assertRaises(UnsafeRun, interval, self.old, self.new, 1)

    def test_process_reuse_or_reset(self):
        for key in ("startEpochMs", "pid", "cpuNs"):
            with self.subTest(key=key):
                changed = {**self.new, 7: dict(self.new[7], **{key: 0})}
                self.assertRaises(UnsafeRun, interval, self.old, changed, 5)

    def test_interruption_leaves_no_completion_record(self):
        import json
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from types import SimpleNamespace
        from unittest.mock import patch
        from resources import capture

        with TemporaryDirectory() as folder, patch("resources.Guard") as guard, patch("resources.output") as read:
            args = SimpleNamespace(trace=Path(folder) / "test.jsonl", scenario="fixture",
                                   revision="test", interval=1, samples=1, pids=[7], probe=Path("probe"))
            read.return_value = json.dumps(self.old[7])
            guard.return_value.first = {"power": "AC"}
            guard.return_value.verify.side_effect = UnsafeRun("lost power")
            with patch("resources.time.sleep"):
                self.assertRaises(UnsafeRun, capture, args)
            self.assertEqual([json.loads(line)["event"] for line in args.trace.read_text().splitlines()],
                             ["start", "sample"])
