"""Offline Mac Dev lifecycle with a disposable launcher, workers and HOME."""
import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import plistlib
import runpy
import shlex
import subprocess as sp
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

scripts = Path(__file__).resolve().parent


def fixture(exe, args):
    home = Path.home()
    root = home / ".fuzukue-dev"
    endpoint = home / "fixture.sock"
    if exe.name == "fuzukue-dev":
        sys.platform = "darwin"
        script = str(scripts / "dev-self-build.py")
        sys.argv = [script, "--trusted-checkout", str(home / "trusted checkout"), *args]
        # No listening socket in a sandbox. The supervisor only needs the
        # readiness line and socket metadata. Never connect to a real service.
        with patch.object(Path, "is_socket", lambda path: path == endpoint and path.is_file()):
            runpy.run_path(script, run_name="__main__")
        return
    pid = os.getpid()
    build = exe.parent.name[0]

    def record(kind, *values):
        with (home / "events").open("a") as stream:
            print(kind, pid, build, *values, file=stream)

    if exe.name == "fuzukue-client":
        box = Path(os.environ["FUZUKUE_DEV_CONTROL"])
        assert Path(os.environ["FUZUKUE_RESIDENT_PROFILE"]) == root
        assert Path(os.environ["FUZUKUE_CLIENT_STATE_DIR"]) == root / "profile"
        assert not (box / "connected").exists()
        if (home / ("fail-" + build)).exists():
            record("failed")
            sys.exit(1)
        (box / "connected").write_text(build * 40)
        record("open", args[0], box.name)
        close = home / f"close-{pid}"
    else:
        assert "FUZUKUE_RESIDENT_PROFILE" not in os.environ
        stop = Path(os.environ["FUZUKUE_IDLE_SHUTDOWN_FILE"])
        if exe.name == "toryo-server":
            endpoint.touch()
            print(endpoint, flush=True)
        else:
            print(f"listening on 127.0.0.1:{20000 + pid % 40000}", flush=True)
        record(exe.name)
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline and not (home / "abort").exists():
        if exe.name == "fuzukue-client":
            if close.exists():
                record("closed")
                sys.exit(int(close.read_text()))
        else:
            if (home / f"crash-{pid}").exists():
                return
            if exe.name == "fuzukue-server" and (home / "pulse").exists():
                (home / "pulse").unlink()
                record("progress")
            if stop.exists():
                record("drain", exe.name)
                while stop.exists() and (home / "busy").exists() and time.monotonic() < deadline:
                    time.sleep(.03)
                if not stop.exists():
                    continue
                record("stopped", exe.name)
                return
        time.sleep(.03)


class Resident(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()
        self.root = self.home / ".fuzukue-dev"
        self.root.mkdir(mode=0o700)
        self.launcher = self.root / "fuzukue-dev"
        self.log = self.home / "launcher.log"
        self.events = self.home / "events"
        self.events.touch()
        self.children = []
        self.addCleanup(self.cleanup)
        self.env = dict(HOME=str(self.home), PATH=f"{self.home}:/usr/bin:/bin", TMPDIR=str(self.home))
        checkout = self.home / "trusted checkout"
        checkout.mkdir()
        stub = (f"#!/bin/sh\nexec {shlex.quote(sys.executable)} -I {shlex.quote(str(Path(__file__).resolve()))}"
                ' --fixture "$0" "$@"\n')
        self.launcher.write_text(stub)
        self.launcher.chmod(0o700)
        git = self.home / "git"
        git.write_text("""#!/bin/sh
case "$3 $4" in
  'remote ') echo origin;;
  'config -z') printf 'https://github.com/fixture/fuzukue.git\\0';;
  'remote get-url') echo https://github.com/fixture/fuzukue.git;;
  'rev-parse --show-toplevel') echo "$2";;
  'rev-parse --abbrev-ref') echo main;;
  'rev-parse HEAD') echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa;;
  'rev-parse --git-path')
    shift 3
    while [ "$#" -gt 0 ]; do
      [ "$1" = --git-path ] && [ "$#" -ge 2 ] || exit 1
      printf '%s\\n' "$2"
      shift 2
    done;;
  'symbolic-ref HEAD') echo refs/heads/main;;
esac
""")
        git.chmod(0o700)

        def version(build):
            folder = self.root / (build * 32)
            folder.mkdir()
            hashes = {}
            for name in ("toryo", "toryo-server", "fuzukue-server", "fuzukue-client"):
                path = folder / name
                path.write_text(stub)
                path.chmod(0o700)
                hashes[name] = hashlib.sha256(path.read_bytes()).hexdigest()
            return dict(id=folder.name, commit=build * 40, hashes=hashes)

        self.state = self.root / "versions.json"
        self.state.write_text(json.dumps(dict(checkout=str(checkout), platform="darwin",
                                              current=version("a"), pending=version("b"))))

    def cleanup(self):
        (self.root / "resident-server").unlink(missing_ok=True)
        (self.home / "busy").unlink(missing_ok=True)
        (self.home / "abort").touch()
        for proc in self.children:
            try:
                proc.wait(timeout=3)
            except sp.TimeoutExpired:
                proc.kill()
                proc.wait()

    def start(self, *args):
        with self.log.open("a") as log:
            proc = sp.Popen([self.launcher, *args], env=self.env, cwd=self.home,
                            stdin=sp.DEVNULL, stdout=log, stderr=log)
        self.children.append(proc)
        return proc

    def command(self, *args):
        if args == ("--stop",):
            with self.log.open("a") as log:
                result = sp.run([self.launcher, *args], env=self.env, cwd=self.home, input=b"yes\n",
                                stdout=log, stderr=log, timeout=10)
            self.assertEqual(result.returncode, 0, self.log.read_text())
        else:
            self.assertEqual(self.start(*args).wait(timeout=10), 0, self.log.read_text())

    def rows(self, kind):
        return [line.split() for line in self.events.read_text().splitlines() if line.startswith(kind + " ")]

    def wait(self, condition):
        deadline = time.monotonic() + 10
        while not condition():
            if time.monotonic() > deadline:
                self.fail(self.log.read_text() + self.events.read_text())
            time.sleep(.04)

    def opened(self, n, *, phase="running"):
        self.wait(lambda: len(self.rows("open")) >= n)
        _, pid, build, address, box = self.rows("open")[n - 1]
        control = self.root / box
        self.wait(lambda: json.loads((control / "status.json").read_text())["phase"] == phase)
        return pid, build, address, control

    def close(self, client, code=0):
        tmp = self.home / "close.tmp"
        tmp.write_text(str(code))
        tmp.rename(self.home / ("close-" + client[0]))
        self.wait(lambda: any(row[1] == client[0] for row in self.rows("closed")))
        time.sleep(.4)

    def test_close_reopen_and_disable_during_work(self):
        self.command("--background")
        self.assertFalse(self.rows("toryo-server"))
        self.start()
        first = self.opened(1)
        self.command("--resident", "on")
        busy = self.home / "busy"
        busy.touch()
        self.close(first)
        (self.home / "pulse").touch()
        self.wait(lambda: self.rows("progress"))
        self.assertEqual(self.rows("progress")[0][1], self.rows("fuzukue-server")[0][1])
        for _ in range(4):
            self.start()
        second = self.opened(2)
        self.assertEqual(first[2:], second[2:])
        self.command("--resident", "off")
        time.sleep(.5)
        self.assertFalse(self.rows("drain"))
        self.assertEqual(len(self.rows("open")), 2)
        for name in ("toryo-server", "fuzukue-server"):
            self.assertEqual(len(self.rows(name)), 1)
        self.close(second)
        self.wait(lambda: self.rows("drain"))
        self.assertFalse(self.rows("stopped"))
        busy.unlink()
        self.wait(lambda: len(self.rows("stopped")) == 2)
        self.assertEqual([row[3] for row in self.rows("stopped")], ["fuzukue-server", "toryo-server"])

    def test_login_has_no_window_and_stop_does_not_relaunch(self):
        self.command("--resident", "on")
        plist, = (self.home / "Library/LaunchAgents").glob("*.plist")
        config = plistlib.loads(plist.read_bytes())
        self.assertEqual(config["ProgramArguments"], [str(self.launcher), "--login"])
        self.assertTrue(config["RunAtLoad"])
        self.assertFalse(config.get("KeepAlive"))
        owner = self.start("--background")
        self.wait(lambda: self.rows("fuzukue-server"))
        self.command("--background")
        time.sleep(.5)
        self.assertFalse(self.rows("open"))
        self.command("--open")
        first = self.opened(1)
        self.close(first, code=1)
        self.assertEqual(len(self.rows("open")), 1)
        self.command("--open")
        second = self.opened(2)
        self.assertEqual(first[2], second[2])
        self.close(second)
        self.command("--stop")
        self.assertEqual(owner.wait(timeout=5), 0)
        self.assertTrue((self.root / "resident-server").is_file())
        self.assertEqual(len(self.rows("fuzukue-server")), 1)
        self.assertEqual(len(self.rows("open")), 2)

    def test_disable_while_hidden_drains_without_window(self):
        self.command("--resident", "on")
        self.start("--background")
        self.wait(lambda: self.rows("fuzukue-server"))
        self.command("--resident", "off")
        self.wait(lambda: len(self.rows("stopped")) == 2)
        self.assertFalse(self.rows("open"))
        self.assertFalse(list((self.home / "Library/LaunchAgents").glob("*.plist")))

    def test_killed_supervisor_drains_orphans_before_reusing_profile(self):
        self.command("--resident", "on")
        owner = self.start("--background")
        self.wait(lambda: self.rows("fuzukue-server"))
        owner.kill()
        owner.wait(timeout=3)
        self.start()
        client = self.opened(1)
        self.assertEqual([line.split()[0] for line in self.events.read_text().splitlines()],
                         ["toryo-server", "fuzukue-server", "drain", "stopped", "drain", "stopped",
                          "toryo-server", "fuzukue-server", "open"])
        self.command("--resident", "off")
        self.close(client)

    def test_dead_worker_does_not_leave_a_stale_supervisor(self):
        self.command("--resident", "on")
        owner = self.start()
        self.close(self.opened(1))
        (self.home / ("crash-" + self.rows("fuzukue-server")[0][1])).touch()
        self.assertEqual(owner.wait(timeout=5), 0)
        self.assertEqual(len(self.rows("stopped")), 1)
        self.start()
        client = self.opened(2)
        self.assertEqual(len(self.rows("toryo-server")), 2)
        self.assertEqual(len(self.rows("fuzukue-server")), 2)
        self.command("--resident", "off")
        self.close(client)

    def test_scheduled_install_waits_for_gui_and_failed_candidate_restores_current(self):
        self.command("--resident", "on")
        state = json.loads(self.state.read_text())
        state["next"] = "pending"
        self.state.write_text(json.dumps(state))
        (self.home / "fail-b").touch()
        self.start("--background")
        self.wait(lambda: self.rows("fuzukue-server"))
        self.assertEqual(self.rows("fuzukue-server")[0][2], "a")
        self.assertEqual(json.loads(self.state.read_text()), state)
        self.command()
        client = self.opened(1, phase="error")
        status = json.loads((client[3] / "status.json").read_text())
        self.assertIn(dev["SWITCH_ERRORS"]["client"], status["detail"])
        self.assertIn("a" * 10, status["detail"])
        self.assertEqual(client[1], "a")
        self.assertEqual(self.rows("failed")[0][2], "b")
        self.assertEqual(json.loads(self.state.read_text())["current"], state["current"])
        self.command("--resident", "off")
        self.close(client)

    def test_stop_while_draining_cancels_restart(self):
        self.command("--resident", "on")
        owner = self.start()
        client = self.opened(1)
        busy = self.home / "busy"
        busy.touch()
        (client[3] / "action").write_text("pending")
        self.close(client)
        self.wait(lambda: self.rows("drain"))
        self.command("--stop")
        busy.unlink()
        self.assertEqual(owner.wait(timeout=5), 0)
        self.assertEqual(len(self.rows("open")), 1)
        self.assertEqual(json.loads(self.state.read_text())["current"]["commit"], "a" * 40)

    def test_bundle_entry_exits_and_stop_preserves_the_open_client(self):
        self.command("--resident", "on")
        with patch.dict(os.environ, HOME=str(self.home)):
            app = runpy.run_path(str(scripts / "dev-launcher.py"))["mac_bundle"](self.launcher)
        entry = app / "Contents/MacOS/fuzukue-dev"
        sp.run([entry], env=self.env, check=True, timeout=5)
        first = self.opened(1)
        self.close(first)
        sp.run([entry], env=self.env, check=True, timeout=5)
        second = self.opened(2)
        self.assertEqual(first[2:], second[2:])
        self.command("--stop")
        time.sleep(.4)
        self.assertFalse(self.rows("drain"))
        self.close(second)
        self.wait(lambda: not second[3].exists())
        self.assertEqual(len(self.rows("stopped")), 2)

    def test_nonresident_open_does_not_register_for_login_or_restart(self):
        self.command("--open")
        client = self.opened(1)
        self.assertFalse((self.home / "Library/LaunchAgents").exists())
        self.assertFalse((self.root / "resident-server").exists())
        self.close(client)
        self.wait(lambda: len(self.rows("stopped")) == 2)
        self.assertEqual(len(self.rows("open")), 1)

    def test_failed_reconnect_preserves_resident_session(self):
        self.command("--resident", "on")
        self.start()
        first = self.opened(1)
        self.close(first)
        failure = self.home / "fail-a"
        failure.touch()
        self.command()
        self.wait(lambda: self.rows("failed"))
        self.wait(lambda: json.loads((first[3] / "status.json").read_text())["phase"] == "error")
        failure.unlink()
        self.command()
        second = self.opened(2)
        self.assertEqual(first[2:], second[2:])
        self.assertFalse(self.rows("drain"))
        self.command("--resident", "off")
        self.close(second)

    def test_reopen_during_nonresident_drain_is_not_lost(self):
        self.start()
        first = self.opened(1)
        busy = self.home / "busy"
        busy.touch()
        self.close(first)
        self.wait(lambda: self.rows("drain"))
        self.command()
        second = self.opened(2)
        busy.unlink()
        self.assertEqual(first[2:], second[2:])
        self.assertEqual(len(self.rows("fuzukue-server")), 1)
        self.close(second)

    def test_explicit_promotion_and_rollback_take_priority_over_residency(self):
        self.command("--resident", "on")
        self.start()
        client = self.opened(1)
        for n, action, build in [(2, "pending", "b"), (3, "previous", "a")]:
            box = client[3]
            (box / "action").write_text(action)
            self.wait(lambda: json.loads((box / "status.json").read_text())["phase"] == "close")
            self.close(client)
            client = self.opened(n)
            self.assertEqual(client[1], build)
            self.assertEqual(json.loads(self.state.read_text())["current"]["commit"], build * 40)
        self.command("--resident", "off")
        self.close(client)
        self.wait(lambda: len(self.rows("stopped")) == 6)
        self.assertEqual(len(self.rows("open")), 3)


dev = runpy.run_path(str(Path(__file__).with_name("dev-self-build.py")))
Developer = dev["Developer"]
MacSession = dev["MacSession"]


class Session(unittest.TestCase):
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
        self.owner.advertise()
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
    if sys.argv[1:2] == ["--fixture"]:
        fixture(Path(sys.argv[2]), sys.argv[3:])
    else:
        unittest.main()
