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

    def test_promotion_rotates_only_on_a_different_commit(self):
        dev = self.dev
        with patch.object(dev, "git") as git:
            dev.promote(self.new)
            git.assert_called_once_with("merge-base", "--is-ancestor",
                                        self.old["commit"], self.new["commit"])
            self.assertEqual(dev.state["previous"], self.old)
            for build, changed in [("1234", False), ("5678", True)]:
                rebuilt = self.bundle(build, "87da1c623c")
                if changed:
                    for name in (dev.client, module["RELAY"]):
                        path = self.root / rebuilt["id"] / name
                        path.write_text("rebuilt")
                        rebuilt["hashes"][name] = module["digest"](path)
                self.assertEqual(rebuilt["hashes"] != self.new["hashes"], changed)
                dev.publish(pending=rebuilt, next="pending")
                dev.promote(rebuilt)
                state = json.loads(dev.record.read_text())
                self.assertEqual(state["current"], rebuilt)
                self.assertEqual(state["previous"], self.old)
                self.assertIsNone(state["pending"])
                self.assertIsNone(state["next"])
                self.assertFalse(state["rollback"])
            self.assertEqual(git.call_count, 1)
        image = dict(commit=rebuilt["commit"], sha256=rebuilt["hashes"][dev.client])
        current = dev.relay_current(rebuilt, image)["current"]
        self.assertEqual(current["promotion"], 3)
        self.assertEqual(current["sha256"], image["sha256"])
        dev.request("previous")
        self.assertEqual(dev.queued, self.old)
        dev.promote(dev.queued)
        self.assertEqual(dev.state["previous"], rebuilt)
        self.assertTrue(dev.state["rollback"])

    def test_distinct_commits_sharing_a_short_id_still_offer_rollback(self):
        dev = self.dev
        previous = self.bundle("1234", "3672cf4410f")
        dev.publish(previous=previous)
        dev.status("running")
        self.assertEqual(json.loads((dev.box / "status.json").read_text())["previous"], "3672cf4410f")
        dev.request("previous")
        self.assertEqual(dev.queued, previous)

    def test_legacy_duplicate_is_not_a_rollback_target(self):
        dev = self.dev
        duplicate = self.bundle("1234", "3672cf441")
        dev.publish(previous=duplicate, next="previous")
        dev.status("running")
        self.assertEqual(json.loads((dev.box / "status.json").read_text())["previous"], "")
        dev.request("previous")
        self.assertIsNone(dev.queued)
        self.assertIn("different commit", json.loads((dev.box / "status.json").read_text())["detail"])
        with self.assertRaisesRegex(RuntimeError, "different commit"):
            dev.run("previous")
        (self.root / "fuzukue-dev").touch()
        with self.assertRaisesRegex(RuntimeError, "No working"):
            dev.install(rollback=True, dry_run=True)
        with patch.object(dev, "session", return_value=None) as start:
            dev.run(None)
            start.assert_called_once_with(self.old, background=False)
        dev.promote(duplicate)
        self.assertIsNone(dev.state["previous"])
        self.assertFalse(dev.state["rollback"])

    def test_local_head_coalesces_queued_click_and_declines_zno_ticket(self):
        dev = self.dev
        dev.publish(pending=None)
        dev.head = self.new["commit"]
        dev.update = Update(dev, dev.box)
        ticket = dev.update.ticket

        def compile_once(src, dest, sha):
            # Cargo blocks the only mailbox reader. Both requests arrive
            # before it can publish the candidate and process the next poll.
            self.assertEqual(dev.update.phase, "local")
            save(dev.box / "head.json", dict(op="head", ticket=ticket))
            (dev.box / "action").write_text("head")
            for name in dev.names:
                (dest / name).write_text(sha)
                (dest / name).chmod(0o700)

        with (patch.object(dev, "inspect", return_value=("main", dev.head, None)),
              patch.object(module["sp"], "check_output", return_value=""),
              patch.object(dev, "compile", side_effect=compile_once) as compile_build,
              patch.object(dev, "probe", return_value=dev.head)):
            dev.request("head")
            candidate = dev.state["pending"]
            self.assertEqual(dev.update.phase, "local")
            self.assertNotEqual(dev.update.ticket, ticket)
            dev.update.tick()
            dev.request((dev.box / "action").read_text())
            compile_build.assert_called_once()
            self.assertEqual(dev.state["pending"], candidate)
            self.assertEqual(json.loads((dev.box / "status.json").read_text())["phase"], "ready")
            self.assertIsNone(dev.queued)
            self.assertIsNone(dev.update.completed)
            self.assertEqual(dev.state["current"], self.old)
            dev.request("pending")
            self.assertEqual(dev.queued, candidate)
            with patch.object(dev, "git"):
                dev.promote(dev.queued)
            self.assertEqual(dev.state["promotion"], 1)
            self.assertEqual(dev.state["previous"], self.old)

    def test_failed_start_can_rebuild_the_same_head(self):
        dev = self.dev
        dev.local_candidate = self.new
        dev.head = self.new["commit"]
        # Even a transient verification failure at startup ends reuse.
        with patch.object(dev, "verify", side_effect=RuntimeError("failed launch")):
            with self.assertRaisesRegex(RuntimeError, "failed launch"):
                dev.session(self.new)
        with (patch.object(dev, "inspect", return_value=("main", dev.head, None)),
              patch.object(dev, "build") as build):
            dev.request("head")
            build.assert_called_once()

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
    request = module["Developer"].request
    queued = None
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
        self.box = Path(folder.name).resolve()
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

    def test_local_click_during_zno_build_keeps_one_candidate_and_ticket(self):
        def build(*, expected_head):
            (self.box / "action").write_text("head")
            Host.build(self.dev, expected_head=expected_head)

        with patch.object(self.dev, "build", side_effect=build) as builds:
            save(self.box / "head.json", self.request)
            self.flow.tick()
            candidate = self.dev.state["pending"]
            self.dev.request((self.box / "action").read_text())
            builds.assert_called_once()
        self.assertEqual(self.flow.phase, "waiting")
        self.assertIs(self.dev.update, self.flow)
        self.assertIs(self.flow.candidate, candidate)
        self.assertEqual(self.flow.ticket, self.request["ticket"])
        self.assertIsNone(self.dev.queued)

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
