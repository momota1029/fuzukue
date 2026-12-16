"""Offline Mac Dev launch, policy and redaction fixtures. No real CLI or profile."""
import errno
import hashlib
import json
import os
from pathlib import Path
import plistlib
import runpy
import shlex
import shutil
import socket
import subprocess as sp
import sys
import tempfile
import unittest
from unittest.mock import patch

# macOS can put the Command Line Tools Python ahead of a supported interpreter.
# Keep the whole suite (including the doctor subprocess) on Dev's Python 3.11+.
if __name__ == "__main__" and sys.version_info < (3, 11):
    search = [p for p in os.get_exec_path() if os.path.isabs(p)]
    if sys.platform == "darwin":
        search.extend(["/opt/homebrew/bin", "/usr/local/bin"])
    for minor in range(11, 15):
        python = shutil.which(f"python3.{minor}", path=os.pathsep.join(search))
        if python and not os.path.samefile(python, sys.executable):
            os.execv(python, [python, "-I", "-B", *sys.argv])
    sys.exit("Mac Dev tests require Python 3.11 or newer")

import tomllib

scripts = Path(__file__).resolve().parent
dev = runpy.run_path(str(scripts / "dev-self-build.py"))
desktop = runpy.run_path(str(scripts / "dev-launcher.py"))
workspace = "workspace-0000000000000001"
secret = "PRIVATE_FIXTURE_DO_NOT_PRINT"


class MacDev(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()
        self.bin = self.home / "node 22" / "bin"
        self.bin.mkdir(parents=True)
        # Use the interpreter running the suite, including on Macs where
        # /usr/bin/python3 is older than the Dev installer requires.
        (self.bin / "python3").symlink_to(sys.executable)
        env = patch.dict(os.environ, HOME=str(self.home), PATH=f".:{self.bin}:/usr/bin:/bin",
                         OPENAI_API_KEY=secret)
        env.start()
        self.addCleanup(env.stop)

    def stub(self, name, code=0):
        cli = self.bin / name
        cli.write_text(f"#!/bin/sh\necho '1.2.3 {secret}'\necho {secret} >&2\nexit {code}\n")
        cli.chmod(0o700)

    def developer(self, platform="darwin"):
        checkout = self.home / "作業 コピー"
        checkout.mkdir(exist_ok=True)
        root = self.home / (".fuzukue-dev" if platform == "darwin" else platform)
        desktop_root = self.home / "desktop" if platform == "windows" else root
        with patch.object(sys, "platform", platform):
            supervisor = dev["Developer"](checkout, root, desktop_root)
        self.addCleanup(supervisor.lock.close)
        supervisor.head = "a" * 40
        self.enterContext(patch.object(supervisor, "inspect", return_value=("main", supervisor.head, None)))
        self.enterContext(patch.object(supervisor, "status"))
        return supervisor

    def legacy(self, supervisor, label="b"):
        folder = supervisor.root / (label * 32)
        folder.mkdir()
        hashes = {}
        for name in ("toryo", "toryo-server", "fuzukue-server", "fuzukue-client"):
            path = folder / name
            path.write_text(name)
            path.chmod(0o700)
            hashes[name] = dev["digest"](path)
        return dict(id=folder.name, commit=supervisor.head, hashes=hashes)

    def package(self, supervisor, *, help_text="--preview | --approved-plan SHA256", omit_cli=False):
        # Simulate both Cargo invocations and the bytes changed by ad hoc signing.
        # No checkout, compiler, candidate or user command runs in this fixture.
        builds, signed, verified, probes = [], [], [], []

        def cargo(args, *, cwd, env):
            builds.append(args)
            self.assertIn("--locked", args)
            self.assertIn("--release", args)
            self.assertEqual(env["FUZUKUE_SERVER_BUILD_ID"], supervisor.head)
            release = cwd / "dev-target/release"
            release.mkdir(parents=True, exist_ok=True)
            for flag, name in zip(args, args[1:]):
                if flag == "--bin" and not (omit_cli and name == "fuzukue-server"):
                    (release / name).write_text(name)
                    (release / name).chmod(0o700)

        def codesign(args):
            path = args[-1]
            if args[:-1] == ["codesign", "--force", "--sign", "-"]:
                signed.append(path.name)
                path.write_text(path.read_text() + "-signed")
            else:
                self.assertEqual(args[:-1], ["codesign", "--verify"])
                self.assertEqual(path.read_text(), path.name + "-signed")
                verified.append(path.name)

        def output(exe, *args, **kwargs):
            if exe == "git":
                self.assertIn(args[2], ("read-tree", "checkout-index"))
                return ""
            probes.append(exe)
            if args[0] == "research-harness":
                self.assertEqual(exe.name, "fuzukue-server")
                self.assertEqual(args, ("research-harness", "method", "run", "--help"))
                self.assertEqual(kwargs["stdin"], sp.DEVNULL)
                return help_text
            self.assertEqual(args, ("--build-id",))
            return supervisor.head

        with patch.object(supervisor, "cargo", cargo), patch.object(sp, "check_call", codesign), \
                patch.dict(supervisor.build.__globals__, output=output):
            supervisor.build()
        self.assertEqual(len(builds), 2)
        self.assertIn(("-p", "fuzukue-server"), list(zip(builds[0], builds[0][1:])))
        self.assertNotIn("secretaire", builds[0])
        self.assertNotIn("secretaire", builds[1])
        candidate = supervisor.state["pending"]
        folder = supervisor.verify(candidate)
        names = {"toryo", "toryo-server", "fuzukue-server", "fuzukue-client"}
        self.assertEqual(candidate["method_cli"], "fuzukue-server")
        self.assertEqual(candidate["hashes"].keys(), names)
        self.assertCountEqual(signed, names)
        self.assertCountEqual(verified, names)
        self.assertCountEqual(probes, [folder / name for name in names] + [folder / "fuzukue-server"])
        return candidate

    def test_mac_package_resolves_signed_sibling_and_stages_only_after_checks(self):
        supervisor = self.developer()
        self.stub("fuzukue-server", 1)
        candidate = self.package(supervisor)
        client = supervisor.verify(candidate) / "fuzukue-client"
        cli = client.resolve().with_name("fuzukue-server")
        self.assertTrue(os.access(cli, os.X_OK))
        self.assertEqual(cli.read_bytes(), b"fuzukue-server-signed")
        self.assertEqual(candidate["hashes"]["fuzukue-server"], hashlib.sha256(cli.read_bytes()).hexdigest())
        original = supervisor.record.read_bytes()
        with self.assertRaises(FileNotFoundError):
            self.package(supervisor, omit_cli=True)
        with self.assertRaisesRegex(RuntimeError, "approval"):
            self.package(supervisor, help_text="--preview")
        self.assertEqual(supervisor.record.read_bytes(), original)
        self.assertEqual(supervisor.state["pending"], candidate)

    def test_mac_install_replaces_legacy_candidate_once_without_switching(self):
        supervisor = self.developer()
        legacy = self.legacy(supervisor)
        current = self.legacy(supervisor, "c")
        pending = self.package(supervisor)
        supervisor.publish(current=current, pending=legacy, mac_project=workspace)
        profile = supervisor.root / "profile"
        profile.mkdir()
        (profile / "settings").write_text(secret)
        for tool in ("git", "cargo"):
            self.stub(tool)
        script = supervisor.repo / "scripts/dev-self-build.py"
        with (patch.dict(supervisor.install.__globals__, __file__=str(script), prerequisites=lambda _: None,
                         mac_tools=lambda: {}),
              patch.object(supervisor, "git"), patch.object(sp, "check_output", return_value=b"# fixture"),
              patch.object(runpy, "run_path", return_value={"register": lambda *_: None}),
              patch.object(sys, "stdin") as stdin, patch("builtins.print"),
              patch.object(supervisor, "build", side_effect=lambda: supervisor.publish(pending=pending)) as build):
            stdin.isatty.return_value = False
            for _ in range(2):
                self.assertIsNone(supervisor.install(rollback=False, dry_run=False, no_launch=True))
                self.assertEqual(supervisor.state["next"], "pending")
                self.assertEqual(supervisor.state["current"], current)
                self.assertEqual(supervisor.state["pending"], pending)
                self.assertEqual(supervisor.state["mac_project"], workspace)
            build.assert_called_once_with()
        self.assertEqual((profile / "settings").read_text(), secret)
        supervisor.verify(legacy)
        supervisor.verify(current)

    def test_mac_legacy_recovery_same_commit_upgrade_and_rollback(self):
        supervisor = self.developer()
        old = self.legacy(supervisor)
        supervisor.publish(current=old, mac_project=workspace)
        launcher = supervisor.root / "fuzukue-dev"
        launcher.touch()
        self.assertIsNone(supervisor.reusable(supervisor.head))
        folder = supervisor.verify(old)
        untracked = folder / "secretaire"
        untracked.symlink_to(folder / "toryo")
        with self.assertRaisesRegex(RuntimeError, "secretaire"):
            supervisor.verify(old)
        untracked.unlink()
        candidate = self.package(supervisor)
        self.assertEqual(supervisor.reusable(supervisor.head), "pending")
        self.assertEqual(supervisor.state["current"], old)
        supervisor.publish(next="pending")
        supervisor.install(rollback=True, dry_run=False)
        self.assertEqual(supervisor.state["next"], "current")
        self.assertEqual(supervisor.state["pending"], candidate)
        supervisor.request("pending")
        self.assertEqual(supervisor.queued, candidate)
        supervisor.promote(candidate)
        supervisor.install(rollback=True, dry_run=False)
        self.assertEqual(supervisor.state["next"], "previous")
        self.assertEqual(supervisor.verify(supervisor.state["previous"]), folder)
        self.assertEqual(supervisor.state["mac_project"], workspace)

    def test_mac_rollback_verifies_standalone_cli_without_reusing_it(self):
        supervisor = self.developer()
        legacy = self.legacy(supervisor)
        cli = supervisor.root / legacy["id"] / "secretaire"
        cli.write_text("standalone")
        cli.chmod(0o700)
        legacy["hashes"][cli.name] = dev["digest"](cli)
        supervisor.verify(legacy)  # Before the method_cli marker.
        legacy["method_cli"] = True
        supervisor.publish(current=legacy)
        self.assertIsNone(supervisor.reusable(supervisor.head))
        new = self.package(supervisor)
        supervisor.promote(new)
        (supervisor.root / "fuzukue-dev").touch()
        supervisor.install(rollback=True, dry_run=False)
        self.assertEqual(supervisor.state["next"], "previous")
        self.assertEqual(supervisor.verify(supervisor.state["previous"]), cli.parent)
        with self.assertRaisesRegex(RuntimeError, "secretaire"):
            supervisor.verify(dict(legacy, method_cli="fuzukue-server"))
        cli.write_text("damaged")
        with self.assertRaisesRegex(RuntimeError, "secretaire"):
            supervisor.verify(legacy)
        cli.unlink()
        with self.assertRaisesRegex(RuntimeError, "secretaire"):
            supervisor.verify(dict(legacy, hashes=new["hashes"]))

    @unittest.skipUnless(sys.platform == "darwin", "requires macOS launcher tools")
    def test_research_launchers_follow_current_only_and_never_fall_back(self):
        supervisor = self.developer()
        root = supervisor.root
        old, new = self.legacy(supervisor), self.legacy(supervisor, "c")
        old["method_cli"] = True
        new["method_cli"] = "fuzukue-server"
        for record, name in [(old, "secretaire"), (new, "fuzukue-server")]:
            path = root / record["id"] / name
            path.write_text(f'#!/bin/sh\n[ "$#" = 3 ] && [ "$1" = research-harness ] && '
                            f'[ "$2" = method ] && [ "$3" = "two words" ] || exit 2\necho {name}\n')
            path.chmod(0o700)
            record["hashes"][name] = dev["digest"](path)
        shell, binary = root / "cli.sh", root / "cli"
        shutil.copy2(scripts / "dev-research-harness.sh", shell)
        sp.run(["sh", scripts / "build-research-launcher.sh", binary], check=True)
        for launcher in (shell, binary):
            def run():
                return sp.run([launcher, "method", "two words"], text=True,
                              env={"PATH": ""}, capture_output=True, timeout=10)
            supervisor.publish(current=old, pending=new)
            result = run()
            result.check_returncode()
            self.assertEqual(result.stdout.strip(), "secretaire")
            supervisor.publish(current=new, previous=old, pending=None)
            self.assertEqual(run().stdout.strip(), "fuzukue-server")
            broken = dict(new, hashes={**new["hashes"], "fuzukue-server": "0" * 64})
            supervisor.publish(current=broken, pending=old)
            self.assertNotEqual(run().returncode, 0)
            supervisor.publish(current=dict(old, method_cli="fuzukue-server"))
            self.assertNotEqual(run().returncode, 0)
            supervisor.publish(current={k: v for k, v in old.items() if k != "method_cli"})
            self.assertEqual(run().stdout.strip(), "secretaire")

    def test_mac_rejects_damaged_cli_and_recovers_current(self):
        supervisor = self.developer()
        old = self.legacy(supervisor)
        supervisor.publish(current=old)
        version = self.package(supervisor)
        cli = supervisor.verify(version) / "fuzukue-server"
        saved = cli.read_bytes()
        self.stub("fuzukue-server")
        cli.chmod(0o600)
        with self.assertRaisesRegex(RuntimeError, "fuzukue-server"):
            supervisor.verify(version)
        cli.chmod(0o700)
        cli.write_bytes(b"modified")
        supervisor.request("pending")
        self.assertIsNone(supervisor.queued)
        self.assertIsNone(supervisor.reusable(supervisor.head))
        cli.unlink()
        decoy = self.bin / "fuzukue-server"
        decoy.write_bytes(saved)
        cli.symlink_to(decoy)
        with self.assertRaisesRegex(RuntimeError, "fuzukue-server"):
            supervisor.verify(version)
        cli.unlink()
        with self.assertRaisesRegex(RuntimeError, "fuzukue-server"):
            supervisor.verify(version)
        hashes = version["hashes"].copy()
        del hashes["fuzukue-server"]
        with self.assertRaisesRegex(RuntimeError, "manifest"):
            supervisor.verify(dict(version, hashes=hashes))

        attempted = []

        def session(candidate, *, background=False):
            attempted.append(candidate)
            supervisor.verify(candidate)

        supervisor.publish(next="pending")
        with patch.object(supervisor, "session", session):
            supervisor.run(None)
        self.assertEqual(attempted, [version, old])
        self.assertEqual(supervisor.state["current"], old)

    def test_other_platforms_do_not_build_a_separate_cli(self):
        for platform in ("linux", "windows"):
            supervisor = self.developer(platform)
            self.assertNotIn("secretaire", supervisor.names)
            self.assertEqual(len(supervisor.names), 5 if platform == "windows" else 4)

    def test_bundle_migrates_only_the_previous_exact_entry(self):
        launcher = self.home / "user's dev" / "fuzukue-dev"
        bundle = desktop["mac_bundle"]
        app = bundle(launcher)
        entry = app / "Contents/MacOS/fuzukue-dev"
        plist = app / "Contents/Info.plist"
        current = plist.read_bytes()
        previous = plistlib.loads(current)
        self.assertIs(previous.pop("LSUIElement"), True)
        previous["CFBundleVersion"] = "1"
        plist.write_bytes(plistlib.dumps(previous))
        self.assertEqual(bundle(launcher), app)
        self.assertEqual(plist.read_bytes(), current)
        old = f"#!/bin/sh\nexec {shlex.quote(str(launcher))}"
        entry.write_text(old + "\n")
        self.assertEqual(bundle(launcher), app)
        self.assertEqual(entry.read_text(), old + " --open\n")
        self.assertTrue(os.access(entry, os.X_OK))
        plist.write_bytes(b"unrelated")
        with self.assertRaises(RuntimeError):
            bundle(launcher)
        self.assertEqual(plist.read_bytes(), b"unrelated")
        plist.write_bytes(plistlib.dumps(previous))
        entry.write_text("other")
        with self.assertRaises(RuntimeError):
            bundle(launcher)
        self.assertEqual(entry.read_text(), "other")
        self.assertEqual(plist.read_bytes(), plistlib.dumps(previous))

    def resident(self):
        root = Path.home() / ".fuzukue-dev"
        root.mkdir(mode=0o700)
        mac = dev["MacLogin"](root)
        mac.launcher.write_text("#!/bin/sh\nexit 1\n")
        mac.launcher.chmod(0o700)
        return mac

    def prepare_plist_fixture(self):
        # Some macOS sandboxes deny even a hard link between two scratch files.
        # Keep the real operation wherever available. Otherwise model exclusive
        # creation and mode preservation only for the disposable LaunchAgent.
        source = self.home / "link-source"
        target = self.home / "link-target"
        source.touch()
        try:
            os.link(source, target)
        except PermissionError as error:
            if error.errno != errno.EPERM:
                raise

            def publish(staged, plist):
                self.assertTrue(plist.is_relative_to(self.home))
                self.assertEqual(plist.parent, Path.home() / "Library/LaunchAgents")
                self.assertEqual(staged.parent.parent, plist.parent)
                self.assertEqual(staged.name, plist.name)
                with plist.open("xb") as stream:
                    stream.write(staged.read_bytes())
                shutil.copymode(staged, plist)

            self.enterContext(patch.object(os, "link", publish))

    def test_login_is_opt_in_scoped_and_never_replaces_an_unrelated_file(self):
        self.prepare_plist_fixture()
        labels = set()
        for name in ("Mac Dev", "開発 & '資料'"):
            home = self.home / name
            home.mkdir()
            with patch.dict(os.environ, HOME=str(home)):
                mac = self.resident()
                agents = home / "Library/LaunchAgents"
                self.assertFalse((mac.root / "resident-server").exists())
                mac.configure(False, combined=True)
                self.assertFalse(agents.exists())
                mac.configure(True, combined=True)
                mac.configure(True, combined=True)
                plist, = agents.glob("*.plist")
                item = plistlib.loads(plist.read_bytes())
                self.assertEqual(item["ProgramArguments"], [str(mac.launcher), "--login"])
                self.assertEqual(plist.stem, item["Label"])
                self.assertEqual(plist.stat().st_mode & 0o777, 0o600)
                labels.add(item["Label"])
                mac.configure(False, combined=True)
                self.assertFalse(plist.exists())
                self.assertFalse((mac.root / "resident-server").exists())
                plist.write_text("unrelated")
                with self.assertRaises(RuntimeError):
                    mac.configure(True, combined=True)
                self.assertEqual(plist.read_text(), "unrelated")
                plist.unlink()
                plist.symlink_to(mac.launcher)
                with self.assertRaises(RuntimeError):
                    mac.configure(True, combined=True)
                self.assertTrue(plist.is_symlink())
                self.assertFalse((mac.root / "resident-server").exists())
        self.assertEqual(len(labels), 2)

    def test_login_registration_rolls_back_failures_in_both_directions(self):
        self.prepare_plist_fixture()
        mac = self.resident()
        agents = self.home / "Library/LaunchAgents"
        with patch.object(os, "link", side_effect=PermissionError), self.assertRaises(PermissionError):
            mac.configure(True, combined=True)
        self.assertFalse(list(agents.glob("*.plist")))
        self.assertFalse((mac.root / "resident-server").exists())
        with patch.object(Path, "touch", side_effect=PermissionError), self.assertRaises(PermissionError):
            mac.configure(True, combined=True)
        self.assertFalse(list(agents.glob("*.plist")))
        self.assertFalse((mac.root / "resident-server").exists())
        mac.configure(True, combined=True)
        plist, = agents.glob("*.plist")
        unlink = Path.unlink

        def fail_agent(path):
            if path == plist:
                raise PermissionError
            unlink(path)

        with patch.object(Path, "unlink", fail_agent), self.assertRaises(PermissionError):
            mac.configure(False, combined=True)
        self.assertTrue((mac.root / "resident-server").exists())
        self.assertTrue(plist.exists())

    def test_bundle_only_upgrades_the_previous_exact_finder_entry(self):
        bundle = runpy.run_path(str(scripts / "dev-launcher.py"))["mac_bundle"]
        launcher = self.home / "Dev & テスト" / "fuzukue-dev"
        app = bundle(launcher)
        executable = app / "Contents/MacOS/fuzukue-dev"
        old = f"#!/bin/sh\nexec {shlex.quote(str(launcher))}"
        executable.write_text(old + " --finder\n")
        bundle(launcher)
        self.assertEqual(executable.read_text(), old + " --open\n")
        self.assertTrue(os.access(executable, os.X_OK))
        executable.write_text("custom")
        with self.assertRaises(RuntimeError):
            bundle(launcher)
        self.assertEqual(executable.read_text(), "custom")

    def test_legacy_login_moves_only_the_expected_profile_registration(self):
        self.prepare_plist_fixture()
        login = self.resident()
        marker = login.root / "resident-server"
        marker.touch()
        login.migrate()
        self.assertFalse(login.path.exists())
        login.legacy.parent.mkdir(parents=True)
        login.legacy.write_bytes(b"other")
        with self.assertRaises(RuntimeError):
            login.migrate()
        self.assertEqual(login.legacy.read_bytes(), b"other")
        login.legacy.write_bytes(login.old_content)
        with patch.object(os, "link", side_effect=PermissionError), self.assertRaises(PermissionError):
            login.migrate()
        self.assertEqual(login.legacy.read_bytes(), login.old_content)
        self.assertFalse(login.path.exists())
        login.migrate()
        login.migrate()
        self.assertFalse(login.legacy.exists())
        self.assertTrue(login.enabled())
        login.configure(False)
        self.assertTrue(marker.exists())

    def test_login_is_independent_private_and_removable_without_launchctl(self):
        self.prepare_plist_fixture()
        root = self.home / "Dev & テスト"
        root.mkdir()
        login = dev["MacLogin"](root)
        login.launcher.write_text("#!/bin/sh\n")
        login.launcher.chmod(0o700)
        marker = root / "resident-server"
        with patch.object(sp, "Popen", side_effect=AssertionError("no launchctl")):
            self.assertFalse(login.enabled())
            login.configure(False)
            marker.touch()
            self.assertFalse(login.path.parent.exists())
            marker.unlink()
            login.configure(True)
            login.configure(True)
            self.assertFalse(marker.exists())
            self.assertTrue(login.enabled())
            self.assertEqual(login.path.parent, self.home / "Library/LaunchAgents")
            self.assertEqual(login.path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(plistlib.loads(login.path.read_bytes()), {
                "Label": login.path.stem, "RunAtLoad": True,
                "ProgramArguments": [str(login.launcher), "--login"],
            })
            self.assertNotEqual(dev["MacLogin"](self.home).path, login.path)
            marker.touch()
            login.configure(False)
            login.configure(False)
            self.assertFalse(login.path.exists())
            self.assertTrue(marker.is_file())

    def test_login_rejects_a_foreign_item_and_does_not_leave_partial_files(self):
        login = dev["MacLogin"](self.home)
        login.launcher.touch(mode=0o700)
        with patch.object(os, "link", side_effect=PermissionError):
            with self.assertRaises(PermissionError):
                login.configure(True)
        self.assertEqual(list(login.path.parent.iterdir()), [])
        login.path.write_bytes(b"unrelated")
        for state in (True, False):
            with self.assertRaises(RuntimeError):
                login.configure(state)
            self.assertEqual(login.path.read_bytes(), b"unrelated")
        login.path.unlink()
        other = self.home / "other.plist"
        other.write_bytes(login.content)
        login.path.symlink_to(other)
        for state in (True, False):
            with self.assertRaises(RuntimeError):
                login.configure(state)
        self.assertTrue(login.path.is_symlink())
        self.assertEqual(other.read_bytes(), login.content)

    def test_cli_selection_and_desktop_config(self):
        for name in ["codex", "node", "claude"]:
            self.stub(name)
        tools = dev["mac_tools"]()
        self.assertEqual(tools["node"], self.bin / "node")
        self.assertEqual(dev["mac_adapter"](tools), "codex")
        self.stub("codex", 1)
        self.assertEqual(dev["mac_adapter"](tools), "claude")
        for adapter in ("codex", "claude"):
            config = tomllib.loads(dev["server_config"]("/tmp/s", "/Users/🌕/owner", adapter, workspace, mac=True))
            route = config["toryo"][0]
            self.assertEqual(config["desk"]["adapter"], adapter)
            self.assertEqual(route["project_adapter"], adapter)
            self.assertEqual(route["project_model"], config["models"]["front"])
            self.assertEqual(route["project_model"], "sonnet" if adapter == "claude" else "gpt-6.3-astra")
            self.assertEqual(route["project_workspace"], workspace)
            self.assertTrue(route["writable"])
            self.assertFalse(route.get("allow_network", False))
            self.assertFalse(route.get("environment_policy_from_project", False))
            self.assertNotIn("default_permission_mode", config)
        self.assertNotIn("project_workspace", dev["server_config"]("/tmp/s", "/key", mac=True))
        other = tomllib.loads(dev["server_config"]("/tmp/s", "/key"))
        self.assertNotIn("desk", other)
        self.assertNotIn("project_adapter", other["toryo"][0])

    def test_launch_only_opens_exact_approved_workspace(self):
        checkout = self.home / "作業 コピー"
        for failure in ("", "path", "Writable", "ReadOnly", "network", "local", "runner", "stale"):
            calls = []

            def owner(client, address, key, kind, *, input, timeout):
                self.assertEqual(kind, "owner")
                body = json.loads(input)
                self.assertEqual(body["workspace"], workspace)
                op = body["op"]
                calls.append(op)
                if op == "get_workspace":
                    root = self.home if failure == "path" else checkout
                    info = dict(id=workspace, root=list(os.fsencode(root)),
                                settings=dict(allow_network=failure == "network",
                                              allow_local_connections=failure == "local"),
                                state="Open" if "open_workspace" in calls else "Closed")
                    return json.dumps(dict(type="workspace_info", value=info))
                if op == "workspace_execution":
                    policy = dict(workspace="other" if failure == "stale" else workspace,
                                  mode=body["mode"], allow_network=False, allow_local_connections=False,
                                  unavailable="unknown" if failure == "runner" else None)
                    return json.dumps(dict(type=op, value=dict(policy=policy, approval_required=True,
                                                               approved=failure != body["mode"])))
                self.assertEqual(op, "open_workspace")
                return '{"type":"workspace","value":{}}'

            launch = dev["open_mac_project"]
            with self.subTest(failure=failure), patch.dict(launch.__globals__, output=owner):
                args = ("toryo", "/socket", "/owner", workspace, checkout)
                if failure:
                    with self.assertRaises(RuntimeError):
                        launch(*args)
                    self.assertNotIn("open_workspace", calls)
                else:
                    launch(*args)
                    self.assertEqual(calls, ["get_workspace", "workspace_execution", "workspace_execution",
                                             "open_workspace", "get_workspace"])

    def doctor(self):
        result = sp.run(["sh", scripts / "doctor-mac.sh"], text=True, capture_output=True, check=True)
        for forbidden in [secret, str(self.home)]:
            self.assertNotIn(forbidden, result.stdout + result.stderr)
        return result.stdout

    def test_doctor_distinguishes_legacy_verified_and_damaged_method_cli(self):
        for tool in ("node", "rustc", "cargo", "codex", "claude", "git"):
            self.stub(tool)
        supervisor = self.developer()
        supervisor.publish(current=self.legacy(supervisor))
        candidate = self.package(supervisor)
        cli = supervisor.verify(candidate) / "fuzukue-server"
        report = self.doctor()
        self.assertIn("current/secretaire legacy (not bundled)", report)
        self.assertIn("pending/fuzukue-server verified", report)
        self.assertIn("pending/fuzukue-server quarantine=", report)
        cli.write_text(secret)
        self.assertIn("pending/fuzukue-server hash mismatch", self.doctor())
        cli.unlink()
        self.assertIn("pending/fuzukue-server missing", self.doctor())

    @unittest.skipUnless(sys.platform == "darwin", "requires macOS extended attributes")
    def test_doctor_checks_quarantine_and_continues_with_an_installed_dev(self):
        for tool in ("node", "rustc", "cargo", "codex", "claude", "git"):
            self.stub(tool)
        app = self.home / "Applications/fuzukue Dev.app"
        app.mkdir(parents=True)
        root = self.home / ".fuzukue-dev"
        root.mkdir(mode=0o700)
        (root / "fuzukue-dev").touch()
        sp.run(["/usr/bin/xattr", "-w", "com.apple.quarantine", f"0081;00000000;{secret};", app],
               check=True)
        report = self.doctor()
        self.assertIn("Dev.app quarantine=yes", report)
        self.assertIn("launcher quarantine=no", report)
        self.assertIn("Toryo socket=not configured", report)
        self.assertIn(b"com.apple.quarantine", sp.check_output(["/usr/bin/xattr", app]).splitlines())

    def test_doctor_never_displays_private_data(self):
        for tool in ("node", "rustc", "cargo", "codex", "claude", "git"):
            self.stub(tool)
        self.assertIn("new thread permission accept_edits", self.doctor())
        root = self.home / ".fuzukue-dev"
        server = root / "server"
        server.mkdir(parents=True)
        (root / "versions.json").write_text(json.dumps({"checkout": secret, "current": {"commit": secret}}))
        (server / "chat-defaults.toml").write_text('default_permission_mode = "plan"')
        config = server / "config.toml"
        config.write_text(dev["server_config"]("/" + secret, secret, workspace=workspace, mac=True))
        report = self.doctor()
        self.assertIn("new thread permission plan", report)
        self.assertIn("socket=unrecognized", report)
        self.assertIn("codex 1.2.3", report)
        self.assertIn("desk CLI codex", report)
        endpoint = "/" + secret + "界" * 50 + "/toryo-ABC123/commands.sock"
        config.write_text(dev["server_config"](endpoint, secret, adapter=secret, mac=True))
        report = self.doctor()
        self.assertIn("desk CLI unspecified", report)
        self.assertIn("Toryo unavailable", report)
        self.assertIn(f"socket bytes {len(os.fsencode(endpoint))}", report)
        (server / "chat-defaults.toml").write_text(f'default_permission_mode = "{secret}"')
        self.assertIn("permission unknown", self.doctor())
        config.write_text("invalid " + secret)
        self.assertIn("config.toml unreadable", self.doctor())

    def test_doctor_probes_unix_socket_without_sending_a_key(self):
        directory = self.home / "toryo-ABC123"
        directory.mkdir(mode=0o700)
        endpoint = str(directory / "commands.sock")
        server = self.home / ".fuzukue-dev/server"
        server.mkdir(parents=True)
        (server / "config.toml").write_text(dev["server_config"](endpoint, secret))
        if len(os.fsencode(endpoint)) > 103:
            self.assertIn("unavailable", self.doctor())
            return
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(endpoint)
            listener.listen(1)
            listener.settimeout(1)
            self.assertIn("Toryo listening", self.doctor())
            with listener.accept()[0] as client:
                self.assertEqual(client.recv(1), b"")
        self.assertIn("Toryo unreachable", self.doctor())

    def test_doctor_needs_no_gnu_tools_or_login_shell(self):
        self.stub("codex")
        with patch.dict(os.environ, PATH=str(self.bin)):
            result = sp.run(["/bin/sh", scripts / "doctor-mac.sh"], text=True,
                            capture_output=True, check=True)
        self.assertIn("codex 1.2.3", result.stdout)
        self.assertNotIn(secret, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
