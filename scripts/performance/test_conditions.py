import unittest
from unittest.mock import patch

import conditions as c


class ConditionsTest(unittest.TestCase):
    def setUp(self):
        self.responses = {
            "pmset": "Now drawing from 'AC Power'",
            "ps": "0.0 /usr/bin/login",
            "tart": '[{"Source":"local","Name":"mac-relay-abcdef012345","Running":true}]',
            "gh": '{"runners":[{"name":"mac-relay-abcdef012345","status":"online","busy":false}]}',
        }
        self.now = 100
        self.enterContext(patch.object(c.platform, "system", return_value="Darwin"))
        self.enterContext(patch.object(c.time, "time", side_effect=lambda: self.now))
        self.status = self.enterContext(patch.object(c, "STATUS"))
        self.status.read_text.return_value = "Ready · macOS 15 arm64"
        self.status.stat.return_value.st_mtime = self.now
        self.enterContext(patch.object(c, "output", side_effect=lambda name, *args: self.responses[name]))

    def test_ready_only_with_live_confirmation(self):
        self.assertEqual(c.check()["runner"], "mac-relay-abcdef012345")
        for response in ("{}", "bad", self.responses["gh"].replace("false", "true"),
                         self.responses["gh"].replace("online", "offline"),
                         self.responses["gh"].replace("abc", "bbb")):
            with self.subTest(response=response), patch.dict(self.responses, gh=response):
                self.assertRaises(c.UnsafeRun, c.check)

    def test_unknown_relay_vm_state(self):
        for value in ("null", '"false"', "1"):
            inventory = self.responses["tart"].replace("true", value)
            with self.subTest(value=value), patch.dict(self.responses, tart=inventory):
                self.assertRaises(c.UnsafeRun, c.check)

    def test_power_or_build_change_during_run(self):
        guard = c.Guard()
        for key, value in [("pmset", "Battery Power"), ("ps", "0.0 /bin/rustc"), ("ps", "0.0 Runner.Worker")]:
            with patch.dict(self.responses, {key: value}):
                self.assertRaises(c.UnsafeRun, guard.verify)
        self.status.read_text.return_value = "Building · org"
        self.assertRaises(c.UnsafeRun, guard.verify)

    def test_stale_status_and_monitoring_gap(self):
        guard = c.Guard()
        self.now += 31
        self.assertRaises(c.UnsafeRun, c.check)
        self.status.stat.return_value.st_mtime = self.now
        self.assertRaises(c.UnsafeRun, guard.verify)

    def test_replaced_runner_invalidates_pair(self):
        guard = c.Guard()
        for key in ("tart", "gh"):
            self.responses[key] = self.responses[key].replace("abc", "bbb")
        self.assertRaises(c.UnsafeRun, guard.verify, boundary=True)

    def test_paused_requires_confirmed_vm_shutdown(self):
        self.status.read_text.return_value = "Paused"
        self.assertRaises(c.UnsafeRun, c.check)
        self.responses["tart"] = "[]"
        self.assertRaises(c.UnsafeRun, c.check)
        self.responses["tart"] = '[{"Source":"local","Name":"mac-relay-base","Running":false}]'
        guard = c.Guard()
        self.assertIsNone(guard.first["runner"])
        self.status.read_text.return_value = "Ready · macOS 15 arm64"
        self.assertRaises(c.UnsafeRun, guard.verify)

    def test_busy_guest_and_indexer(self):
        self.responses["ps"] = "65.0 /path with spaces/com.apple.Virtualization.VirtualMachine"
        guard = c.Guard()
        self.responses["ps"] += "\n11.0 /usr/bin/mds"
        self.assertRaisesRegex(c.UnsafeRun, "Spotlight", guard.verify)
