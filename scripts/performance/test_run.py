import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from prepare import digest, require_noindex
from run import run, order, UnsafeRun


class RunTest(unittest.TestCase):
    def setUp(self):
        self.folder = Path(self.enterContext(TemporaryDirectory()))
        self.builds = {}
        for arm in ("before", "after"):
            root = self.folder / arm
            root.mkdir()
            (root / "index.html").write_text(arm)
            self.builds[arm] = {"bundle": digest(root), "fixture": "same"}
        self.manifest = self.folder / "builds.json"
        self.manifest.write_text(json.dumps(self.builds))

    def test_noindex_requires_real_ancestor(self):
        require_noindex(self.folder / "study.noindex" / "media")
        self.assertRaises(ValueError, require_noindex, self.folder / "study.noindex-old")
        link = self.folder / "alias.noindex"
        link.symlink_to(self.folder, target_is_directory=True)
        self.assertRaises(ValueError, require_noindex, link / "media")

    def test_alternate(self):
        self.assertEqual(order(0), ("before", "after"))
        self.assertEqual(order(1), ("after", "before"))

    def test_tampered_assets(self):
        (self.folder / "after/index.html").write_text("changed")
        with self.assertRaisesRegex(UnsafeRun, "Changed after"):
            run(self.folder, 2)

    def test_changed_fixture(self):
        self.builds["after"]["fixture"] = "different"
        self.manifest.write_text(json.dumps(self.builds))
        with self.assertRaisesRegex(UnsafeRun, "Different fixture"):
            run(self.folder, 2)

    @patch("run.output", return_value="fixture")
    @patch("run.Guard")
    @patch("run.trial", return_value={"webkit": "example"})
    def test_interrupted_pair(self, trial, guard, output):
        guard.return_value.verify.side_effect = UnsafeRun("busy")
        self.assertRaises(UnsafeRun, run, self.folder, 2)
        self.assertEqual(trial.call_count, 2)
