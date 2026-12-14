"""Isolated supervisor state machine. No real checkout, services or enrollment."""
from pathlib import Path
import json
import os
import runpy
import sys
import tempfile
import unittest

module = runpy.run_path(str(Path(__file__).with_name("dev-self-build.py")))
Update = module["Update"]
save = module["save"]


class Host:
    def __init__(self, box):
        self.box = box
        self.head = "a" * 40
        self.state = {"current": {"commit": "b" * 40}}
        self.client = "fuzukue-client.exe"
        self.builds = 0
        self.compiled = self.errors = 0

    def inspect(self):
        return "branch", self.head, None

    def build(self, *, expected_head):
        assert expected_head == self.inspect()
        self.builds += 1
        self.state["pending"] = {"commit": self.head}

    def verify(self, version):
        assert version == self.state["pending"]
        return self.box

    def probe(self, _, flag):
        return self.head + (" dev-head-v1" if flag == "--dev-head" else " dev-client-v1")

    def windows_copy(self, version, exe):
        return exe

    def status(self, phase, detail):
        assert phase == "error" and not detail


class Supervisor(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.box = Path(folder.name)
        self.dev = Host(self.box)
        self.flow = Update(self.dev, self.box)
        self.dev.update = self.flow
        self.request = dict(op="head", ticket=self.flow.ticket)

    def vote(self, file, hold="clear", **changes):
        data = dict(op="check", ticket=self.flow.ticket, challenge=self.flow.challenge, hold=hold)
        save(self.box / (file + ".json"), {**data, **changes})

    def clear_workers(self):
        for path in self.flow.probes:
            path.with_suffix(".clear").write_text(path.read_text())

    def confirm(self):
        self.flow.begin(self.request)
        self.vote("host")
        self.vote("peer")
        self.flow.tick()
        self.clear_workers()
        self.flow.tick()
        self.assertEqual(self.flow.phase, "confirm")

    def test_no_command_ref_or_duplicate(self):
        path = self.box / "head.json"
        save(path, self.request)
        os.utime(path, (1, 1))
        self.flow.tick()
        self.assertFalse(path.exists())
        for bad in [{"op": "sync"}, {"op": "previous"}, {"ref": "other"},
                    {"ticket": module["nonce"]()}, {"path": "elsewhere"}]:
            self.flow.begin({**self.request, **bad})
        self.assertEqual(self.dev.builds, 0)
        self.flow.begin(self.request)
        self.flow.begin(self.request)
        self.flow.fail()
        self.flow.begin(self.request)
        self.assertEqual(self.dev.builds, 1)
        self.assertEqual(self.dev.state["current"]["commit"], "b" * 40)

    def test_each_client_and_worker_is_independent(self):
        self.flow.begin(self.request)
        self.flow.tick()
        for a, b in [("draft", "clear"), ("clear", "saving"), ("window", "work"),
                     ("offline", "clear"), ("work", "clear")]:
            self.vote("host", a)
            self.vote("peer", b)
            self.clear_workers()
            self.flow.tick()
            self.assertEqual((self.flow.host, self.flow.peer), (a, b))
            self.assertEqual(self.flow.phase, "waiting")
        self.flow.retry()
        self.vote("host")
        self.vote("peer")
        self.flow.tick()
        self.flow.probes[0].with_suffix(".clear").write_text(self.flow.probe)
        self.flow.tick()
        self.assertTrue(self.flow.work)
        self.assertEqual(self.flow.phase, "waiting")
        self.clear_workers()
        self.flow.tick()
        self.assertEqual(self.flow.phase, "confirm")
        self.assertEqual(self.flow.vote("host.json"), "offline")

    def test_disconnect_stale_grant_and_changed_head(self):
        self.confirm()
        self.vote("host")
        self.vote("grant")
        self.flow.tick()
        self.clear_workers()
        (self.box / "grant.json").unlink()
        self.flow.tick()
        self.assertFalse(self.flow.accepted())
        self.assertEqual(self.flow.phase, "waiting")
        self.vote("host")
        self.vote("peer")
        self.flow.tick()
        self.clear_workers()
        self.dev.head = "c" * 40
        with self.assertRaises(RuntimeError):
            self.flow.tick()

    def test_last_moment_edit_or_expired_reservation(self):
        self.confirm()
        self.vote("host")
        self.vote("grant")
        self.flow.tick()
        self.clear_workers()
        self.vote("host", "draft")
        self.flow.tick()
        self.assertFalse(self.flow.accepted())
        self.assertEqual(self.flow.phase, "waiting")
        self.confirm()
        self.vote("host")
        self.vote("grant")
        self.flow.tick()
        self.clear_workers()
        self.flow.reserved -= 10
        self.flow.tick()
        self.assertEqual(self.flow.phase, "waiting")
        self.assertFalse(self.flow.accepted())

    def test_only_fresh_normal_exit_can_switch(self):
        self.confirm()
        self.vote("host")
        self.vote("grant")
        self.flow.tick()
        self.assertTrue(self.flow.probe.startswith("hold:"))
        self.clear_workers()
        self.flow.tick()
        self.assertEqual(self.flow.phase, "switching")
        self.assertFalse(self.flow.accepted())
        self.vote("host-quit", challenge=module["nonce"]())
        self.assertFalse(self.flow.accepted())
        self.vote("host-quit")
        self.assertTrue(self.flow.accepted())
        self.flow.release()
        self.assertTrue(all(not probe.exists() for probe in self.flow.probes))
        self.dev.state["pending"] = None
        promoted = Update(self.dev, self.box, self.flow.ticket)
        promoted.begin(self.request)
        self.assertEqual(promoted.completed, self.request["ticket"])
        self.assertEqual(self.dev.builds, 1)

    def test_no_cargo_output_in_progress(self):
        self.flow.show("services")
        self.dev.windows = True
        module["Developer"].cargo(self.dev, [sys.executable, "-c",
            "print(' Compiling secret-url'); print('error: secret-token')"])
        self.flow.show()
        report = (self.box / "progress.json").read_text()
        self.assertNotIn("secret", report)
        self.assertEqual(json.loads(report)["compiled"], 1)
        self.assertEqual(json.loads(report)["errors"], 1)


if __name__ == "__main__":
    unittest.main()
