import unittest

from report import ACTIONS, summarize
from run import order


def example(n):
    data = {"schema": 1, "webkit": "26", "machine": "Mac", "macOS": "26",
            "builds": {k: {"commit": k, "fixture": "identical"} for k in order(0)},
            "pairs": [], "playwright": "1", "checks": 1 + 3*n}
    for key in ("start", "end"):
        data[key] = {"power": "AC", "relay": "paused", "runner": None}
    for i in range(n):
        data["pairs"].append({k: {"webkit": "26", "playwright": "1",
                                   "conditions": data["start"].copy(), "durations": dict.fromkeys(
            ACTIONS, (i+1) * (2 if k == "before" else 1))} for k in order(i)})
    return data


class ReportTest(unittest.TestCase):
    def test_median_and_nearest_rank(self):
        self.assertIn("21.0 | 10.5 | 50.0% | 38.0 | 19.0", summarize(example(20)))
        self.assertIn("Pilot only", summarize(example(4)))

    def test_refuse_different_workloads(self):
        data = example(2)
        data["pairs"][1]["before"]["durations"].pop("search")
        self.assertRaises(ValueError, summarize, data)

    def test_refuse_invalid_duration(self):
        data = example(2)
        data["pairs"][1]["before"]["durations"]["clear"] = float("nan")
        self.assertRaises(ValueError, summarize, data)

    def test_refuse_unverified_arm(self):
        data = example(2)
        data["pairs"][0]["after"]["conditions"]["power"] = "Battery"
        self.assertRaises(ValueError, summarize, data)

    def test_refuse_driver_change(self):
        data = example(2)
        data["pairs"][1]["before"]["playwright"] = "2"
        self.assertRaises(ValueError, summarize, data)

    def test_refuse_missing_checks(self):
        data = example(2)
        data["checks"] -= 1
        self.assertRaises(ValueError, summarize, data)
