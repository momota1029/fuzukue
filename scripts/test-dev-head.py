"""Isolated supervisor state machine. No real checkout, services or enrollment."""
from pathlib import Path
import json
import os
import runpy
import sys
import tempfile
import unittest
from unittest.mock import patch

module = runpy.run_path(str(Path(__file__).with_name("dev-self-build.py")))
Update = module["Update"]
save = module["save"]


class LocalRestart(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        base = Path(tmp.name).resolve()
        self.repo = base / "repo"
        self.repo.mkdir()
        self.root, self.desktop = base / "wsl", base / "windows"
        self.dev = self.open()
        self.old = self.bundle("8e271dd2", "3672cf441")
        self.new = self.bundle("e584f12a", "87da1c623c")
        self.dev.publish(current=self.old, pending=self.new, next=None)

    def open(self):
        dev = module["Developer"](self.repo, self.root, self.desktop)
        self.addCleanup(dev.lock.close)
        return dev

    def bundle(self, build, sha):
        folder = self.root / build.ljust(32, "0")
        folder.mkdir()
        hashes = {}
        for name in self.dev.names:
            path = folder / name
            path.write_text(sha)
            path.chmod(0o700)
            hashes[name] = module["digest"](path)
        return dict(id=folder.name, commit=sha.ljust(40, "0"), hashes=hashes)

    def test_close_survives_interrupted_drain_and_fresh_control_directory(self):
        dev = self.dev
        dev.status("ready", self.new["commit"])
        dev.request("pending")
        status = json.loads((dev.box / "status.json").read_text())
        self.assertEqual((status["phase"], status["ready"]), ("close", "87da1c623c"))
        dev.lock.close()  # Supervisor lost while waiting for server.idle.
        resumed = self.open()
        self.assertNotEqual(resumed.box, dev.box)
        self.assertEqual(resumed.state["current"], self.old)
        self.assertEqual(resumed.state["next"], "pending")
        with patch.object(resumed, "session", return_value=None) as start:
            resumed.run(None)
            start.assert_called_once_with(self.new, background=False)

    def test_ready_alone_does_not_switch_and_explicit_current_cancels_restart(self):
        with patch.object(self.dev, "session", return_value=None) as start:
            self.dev.run(None)
            start.assert_called_once_with(self.old, background=False)
            self.dev.request("pending")
            self.dev.run("current")
            start.assert_called_with(self.old, background=False)
            self.dev.promote(self.old)
        self.assertIsNone(self.dev.state["next"])
        self.assertEqual(self.dev.state["pending"], self.new)

    def test_unwritable_record_never_acknowledges_restart(self):
        with patch.object(self.dev, "publish", side_effect=OSError("private path")):
            self.dev.request("pending")
        status = json.loads((self.dev.box / "status.json").read_text())
        self.assertEqual(status["phase"], "error")
        self.assertIn(module["SWITCH_ERRORS"]["queue"], status["detail"])
        self.assertNotIn("private path", status["detail"])
        self.assertIsNone(self.dev.queued)
        self.assertIsNone(self.dev.state["next"])

    def test_corrupt_candidate_after_close_consumes_choice_without_promoting(self):
        self.dev.request("pending")
        (self.root / self.new["id"] / module["RELAY"]).write_text("changed")
        self.dev.lock.close()
        resumed = self.open()
        attempts = []

        def start(version, *, background=False):
            attempts.append(version)
            resumed.verify(version)

        with patch.object(resumed, "session", side_effect=start):
            resumed.run(None)
        self.assertEqual(attempts, [self.new, self.old])
        self.assertIsNone(resumed.state["next"])
        self.assertEqual(resumed.state["switch_error"], "verify")
        self.assertEqual(resumed.state["current"], self.old)


class Host:
    status = module["Developer"].status
    branch, source, step, windows = "branch", None, "", True

    def __init__(self, box):
        self.repo = self.box = box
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

    def test_current_worker_id_is_diagnostic_only_and_cleared_on_idle(self):
        self.flow.begin(self.request)
        self.vote("host")
        self.vote("peer")
        self.flow.tick()
        server, toryo = (p.with_suffix(".busy") for p in self.flow.probes)
        job = "job-" + "a" * 32
        agent = "agent-" + "b" * 16
        server.write_text("poll:stale\n" + job)
        toryo.write_text(self.flow.probe + "\n" + agent + "\nprivate text")
        self.flow.tick()
        status = lambda: json.loads((self.box / "progress.json").read_text())
        self.assertNotIn("waiting_job", status())
        toryo.write_text(self.flow.probe + "\n" + agent)
        self.flow.tick()
        self.assertEqual(status()["waiting_job"], agent)
        server.write_text(self.flow.probe + "\n" + job)
        self.flow.tick()
        self.assertEqual(status()["waiting_job"], job)
        self.assertEqual(self.flow.phase, "waiting")
        self.assertTrue(status()["work"])
        self.clear_workers()
        self.flow.tick()
        self.assertNotIn("waiting_job", status())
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
        self.flow.fail(module["UPDATE_FAILED"])
        self.flow.begin(self.request)
        self.assertEqual(self.dev.builds, 1)
        self.assertEqual(self.dev.state["current"]["commit"], "b" * 40)

    def test_relay_outage_releases_reservation_and_requires_fresh_votes(self):
        self.confirm()
        self.vote("host")
        self.vote("grant")
        self.flow.tick()
        self.assertIsNotNone(self.flow.reserved)
        previous = self.flow.challenge
        self.flow.tick(module["RELAY_TIMEOUT"])
        self.assertEqual(self.flow.phase, "waiting")
        self.assertIsNone(self.flow.reserved)
        self.assertNotEqual(previous, self.flow.challenge)
        self.assertTrue(all(not path.exists() for path in self.flow.probes))
        for name in ("progress", "status"):
            info = json.loads((self.box / (name + ".json")).read_text())
            self.assertIn("Tailscale identity query timed out", info["detail"])
        self.flow.tick()
        self.assertEqual(self.flow.vote("grant.json"), "offline")
        self.assertNotIn("detail", json.loads((self.box / "progress.json").read_text()))
        self.assertEqual(self.dev.builds, 1)

    def test_restart_limit_and_worker_exit_have_safe_failure_details(self):
        for reason, args in [(module["RELAY_STOPPED"], (module["RELAY_STOPPED"],)),
                             (module["WORKER_STOPPED"], (None, False))]:
            self.flow.begin(dict(op="head", ticket=self.flow.ticket))
            self.flow.tick(*args)
            self.assertEqual(self.flow.phase, "failed")
            for name in ("progress", "status"):
                state = json.loads((self.box / (name + ".json")).read_text())
                self.assertEqual(state["detail"], reason)
            self.flow.tick()

    def test_relay_stops_retrying_after_limit(self):
        relay = self.box / "relay"
        relay.write_text(f"""#!{sys.executable}
import sys
from pathlib import Path
sys.stdin.readline()
with Path("attempts").open("a") as log:
    print("started", file=log)
print("Error: Tailscale identity query timed out", file=sys.stderr)
sys.exit(1)
""")
        relay.chmod(0o700)

        class ShortRelay(module["Relay"]):
            BACKOFF = (.05, .1)

        guard = ShortRelay(relay, {}, self.box / "relay.log", [])
        self.addCleanup(guard.close)
        guard.thread.join(timeout=5)
        self.assertFalse(guard.thread.is_alive())
        self.assertEqual(guard.issue, module["RELAY_STOPPED"])
        self.assertEqual((self.box / "attempts").read_text().splitlines(), ["started"] * 3)
        self.assertIn("Attempt 2", (self.box / "relay.log").read_text())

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

    def test_error_details_are_nonempty_and_never_forward_arbitrary_text(self):
        for raw in ("", "  ", "secret-token or private path"):
            self.dev.status("error", raw)
            status = json.loads((self.box / "status.json").read_text())
            self.assertEqual(status["detail"], module["CHECKOUT"])
            self.flow.fail(raw)
            progress = json.loads((self.box / "progress.json").read_text())
            self.assertEqual(progress["detail"], module["UPDATE_FAILED"])

    def test_expired_receipt_does_not_report_a_failed_update(self):
        receipt = Update(self.dev, self.box, self.flow.ticket)
        receipt.waiting_since -= 3601
        receipt.tick()
        self.assertIsNone(receipt.completed)
        self.assertEqual(receipt.phase, "idle")


if __name__ == "__main__":
    unittest.main()
