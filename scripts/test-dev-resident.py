"""Exercise Mac Dev's real lock, control files and session loop with fake child processes."""
import contextlib
import io
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

dev = runpy.run_path(str(Path(__file__).with_name("dev-self-build.py")))
Developer = dev["Developer"]
MacSession = dev["MacSession"]


class Resident(unittest.TestCase):
    def setUp(self):
        self.stack = contextlib.ExitStack()
        self.addCleanup(self.stack.close)
        home = Path(self.stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.stack.enter_context(patch.dict(os.environ, HOME=str(home)))
        self.stack.enter_context(patch.object(sys, "platform", "darwin"))
        self.stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
        self.stack.callback(os.umask, os.umask(0o077))
        self.repo = home / "project"
        self.repo.mkdir()
        self.root = home / ".fuzukue-dev"
        self.owner = Developer(self.repo, self.root, self.root)
        self.stack.callback(self.owner.lock.close)
        self.box = self.owner.box
        self.session = MacSession(self.root, self.box)
        self.login = dev["MacLogin"](self.root)
        self.login.launcher.touch(mode=0o700)
        self.version = dict(id="a" * 32, commit="b" * 40)
        self.owner.publish(current=self.version)
        self.owner.verify = Mock(return_value=self.root / self.version["id"])
        self.owner.inspect = Mock()
        self.clients = []
        self.stops = {}
        self.shutdown = []
        self.busy = False
        self.fail_client = False
        self.stack.enter_context(patch.object(Path, "is_socket", return_value=True))
        self.stack.enter_context(patch.object(dev["sp"], "Popen", side_effect=self.spawn))

    def command(self, *args):
        with patch.object(sys, "argv", ["dev", "--trusted-checkout", str(self.repo), *args]):
            dev["main"]()

    def spawn(self, argv, *, env, **kwargs):
        name = argv[0].name
        child = Mock(returncode=None)
        if name == "fuzukue-client":
            self.assertEqual(argv[1:], ["127.0.0.1:45678"])
            self.assertEqual(Path(env["FUZUKUE_DEV_CONTROL"]), self.box)
            self.assertEqual(Path(env["FUZUKUE_RESIDENT_PROFILE"]), self.root)
            self.assertEqual(Path(env["FUZUKUE_DEV_LOGIN_PLIST"]), self.login.path)
            self.assertEqual(Path(env["FUZUKUE_CLIENT_STATE_DIR"]), self.root / "profile")
            marker = self.box / "connected"
            self.assertFalse(marker.exists(), "every window needs a fresh handshake")
            if self.fail_client:
                self.fail_client = False
                child.returncode = 1
            else:
                marker.write_text(self.version["commit"])
            self.clients.append(child)
            child.poll.side_effect = lambda: child.returncode
        else:
            self.assertNotIn(name, self.stops, "second server launched")
            stop = self.stops[name] = Path(env["FUZUKUE_IDLE_SHUTDOWN_FILE"])
            print("/fixture.sock" if name == "toryo-server" else "listening on 127.0.0.1:45678",
                  file=kwargs["stdout"], flush=True)
            child.poll.side_effect = lambda: 0 if stop.exists() and not self.busy else None

            def wait():
                self.assertTrue(stop.exists())
                self.assertFalse(self.busy, "worker shutdown before jobs finished")
                self.shutdown.append(name)
            child.wait.side_effect = wait
        return child

    def play(self, events, *, login=False):
        # Each yield advances a single supervisor poll without wall-clock delays.
        with patch.object(time, "sleep", side_effect=lambda _: next(events)):
            self.owner.run(None, login=login)
        self.assertEqual(self.shutdown, ["fuzukue-server", "toryo-server"])
        self.assertEqual(list(events), [])

    def test_hidden_job_reopen_failed_handshake_retry_and_one_shot_stop(self):
        def events():
            self.busy = True
            self.session.enabled.touch()
            self.command()  # duplicate launch while visible
            yield
            self.assertFalse(self.session.reopen.exists())
            self.clients[0].returncode = 0
            yield
            self.assertFalse(any(path.exists() for path in self.stops.values()))
            self.assertFalse(self.login.path.exists())
            with self.assertRaises(dev["ProfileBusy"]):
                self.command("--start", "previous")
            self.fail_client = True
            self.command()
            yield
            self.assertEqual(self.clients[-1].returncode, 1)
            self.assertFalse(any(path.exists() for path in self.stops.values()))
            self.command()
            self.command()
            yield
            self.assertEqual(len(self.clients), 3)
            self.session.stop.touch()
            self.clients[-1].returncode = 0
            yield
            self.assertTrue(self.stops["fuzukue-server"].exists())
            self.assertFalse(self.stops["toryo-server"].exists())
            self.busy = False
            yield

        self.play(events())
        self.assertTrue(self.session.enabled.exists())
        self.assertEqual(self.owner.verify.call_count, 3)

    def test_login_stays_hidden_and_cannot_promote_an_untried_build(self):
        self.owner.publish(next="pending", pending=dict(commit="new"))
        self.owner.run(None, login=True)
        self.owner.verify.assert_not_called()
        self.owner.publish(next=None)
        self.session.enabled.touch()
        self.command("--start-at-login", "on")

        def events():
            self.assertFalse(self.clients)
            self.command("--login")  # duplicate login must not open a window
            self.command("--start-at-login", "off")
            self.assertFalse(self.login.enabled())
            self.assertTrue(self.session.enabled.is_file())
            yield
            self.assertFalse(self.clients)
            self.command()
            yield
            self.assertEqual(len(self.clients), 1)
            self.session.enabled.unlink()
            self.clients[0].returncode = 0
            yield
            self.assertTrue(self.stops["fuzukue-server"].exists())
            yield

        self.play(events(), login=True)
        self.assertEqual(self.owner.state["pending"], dict(commit="new"))

    def test_default_close_waits_and_allows_return_to_answer_approval(self):
        def events():
            self.assertFalse(self.session.enabled.exists())
            self.assertFalse(self.login.path.exists())
            self.busy = True
            self.clients[0].returncode = 0
            yield
            self.assertTrue(self.stops["fuzukue-server"].exists())
            self.command()
            yield
            self.assertFalse(self.stops["fuzukue-server"].exists())
            self.busy = False
            self.clients[1].returncode = 0
            yield
            self.assertTrue(self.stops["fuzukue-server"].exists())
            yield

        self.play(events())

    def test_terminal_stop_requires_confirmation_and_preserves_the_window(self):
        def events():
            self.session.enabled.touch()
            with patch.object(sys, "stdin", io.StringIO("no")):
                self.command("--stop")
            self.assertFalse(self.session.stop.exists())
            with patch.object(sys, "stdin", io.StringIO("yes")):
                self.command("--stop")
            yield
            self.assertTrue(self.session.stop.exists())
            self.assertFalse(any(path.exists() for path in self.stops.values()))
            self.clients[0].returncode = 0
            yield
            self.assertTrue(self.stops["fuzukue-server"].exists())
            yield

        self.play(events())
        self.assertTrue(self.session.enabled.is_file())

    def test_reopen_failure_keeps_a_confirmed_drain_in_progress(self):
        self.session.enabled.touch()

        def events():
            self.busy = True
            self.session.stop.touch()
            self.clients[0].returncode = 0
            yield
            self.assertTrue(self.stops["fuzukue-server"].exists())
            self.fail_client = True
            self.command()
            yield
            self.assertTrue(self.stops["fuzukue-server"].exists())
            self.busy = False
            yield

        self.play(events())
        self.assertEqual(len(self.clients), 2)

    def test_login_without_residency_opens_a_normal_window(self):
        self.login.configure(True)

        def events():
            self.assertEqual(len(self.clients), 1)
            self.assertFalse(self.session.enabled.exists())
            self.clients[0].returncode = 0
            yield
            self.assertTrue(self.stops["fuzukue-server"].exists())
            yield

        self.play(events(), login=True)
        self.assertTrue(self.login.enabled())

    def test_finder_hands_off_to_an_independent_supervisor(self):
        with patch.object(dev["sp"], "Popen") as spawn:
            self.command("--finder")
            spawn.assert_called_once()
            self.assertEqual(spawn.call_args.args[0], [self.login.launcher])
            self.assertTrue(spawn.call_args.kwargs["start_new_session"])
            self.assertFalse(self.login.path.exists())

    def test_explicit_build_switch_takes_priority_over_residency(self):
        self.session.enabled.touch()
        candidate = dict(id="c" * 32, commit="d" * 40)
        self.owner.publish(pending=candidate)

        def events():
            (self.box / "action").write_text("pending")
            yield
            self.assertEqual(self.owner.queued, candidate)
            self.clients[0].returncode = 0
            yield

        with patch.object(time, "sleep", side_effect=events()):
            self.assertEqual(self.owner.session(self.version), candidate)
        self.assertEqual(json.loads(self.owner.record.read_text())["next"], "pending")
        self.assertEqual(self.shutdown, ["fuzukue-server", "toryo-server"])

    def test_fast_close_persists_rollback_before_waiting_for_another_window(self):
        self.session.enabled.touch()
        previous = dict(id="c" * 32, commit="d" * 40)
        self.owner.publish(previous=previous)

        def events():
            (self.box / "action").write_text("previous")
            self.clients[0].returncode = 0
            yield

        with patch.object(time, "sleep", side_effect=events()):
            self.assertEqual(self.owner.session(self.version), previous)
        record = json.loads(self.owner.record.read_text())
        self.assertEqual(record["next"], "previous")
        self.assertEqual(record["current"], self.version)
        self.assertEqual(self.shutdown, ["fuzukue-server", "toryo-server"])

    def test_abnormal_close_cancels_persisted_switch(self):
        self.session.enabled.touch()
        candidate = dict(id="c" * 32, commit="d" * 40)
        self.owner.publish(pending=candidate)

        def events():
            (self.box / "action").write_text("pending")
            yield
            self.assertEqual(json.loads(self.owner.record.read_text())["next"], "pending")
            self.clients[0].returncode = 1
            yield

        self.play(events())
        record = json.loads(self.owner.record.read_text())
        self.assertIsNone(record["next"])
        self.assertEqual(record["switch_error"], "exit")
        self.assertEqual(record["pending"], candidate)

    def test_build_on_close_is_discarded_before_reconnect(self):
        self.session.enabled.touch()
        self.owner.build = Mock()

        def events():
            (self.box / "action").write_text("head")
            self.clients[0].returncode = 0
            yield
            self.command()
            yield
            self.assertEqual(len(self.clients), 2)
            self.session.enabled.unlink()
            self.clients[1].returncode = 0
            yield
            yield

        self.play(events())
        self.owner.build.assert_not_called()

    def test_maintenance_lock_and_stale_control_directory_are_not_sessions(self):
        with self.assertRaises(RuntimeError):
            self.command()
        self.owner.lock.write("control-missing")
        self.owner.lock.flush()
        with self.assertRaises(RuntimeError):
            self.command()
        self.assertFalse(self.session.reopen.exists())


if __name__ == "__main__":
    unittest.main()
