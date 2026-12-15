"""Offline Mac Dev launch, policy and redaction fixtures. No real CLI or profile."""
import json
import os
from pathlib import Path
import plistlib
import runpy
import shlex
import socket
import subprocess as sp
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

scripts = Path(__file__).resolve().parent
dev = runpy.run_path(str(scripts / "dev-self-build.py"))
workspace = "workspace-0000000000000001"
secret = "PRIVATE_FIXTURE_DO_NOT_PRINT"


class MacDev(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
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

    def test_bundle_only_upgrades_the_previous_exact_finder_entry(self):
        bundle = runpy.run_path(str(scripts / "dev-launcher.py"))["mac_bundle"]
        launcher = self.home / "Dev & テスト" / "fuzukue-dev"
        app = bundle(launcher)
        executable = app / "Contents/MacOS/fuzukue-dev"
        old = f"#!/bin/sh\nexec {shlex.quote(str(launcher))}"
        self.assertEqual(executable.read_text(), old + " --finder\n")
        executable.write_text(old + "\n")
        bundle(launcher)
        self.assertEqual(executable.read_text(), old + " --finder\n")
        self.assertTrue(os.access(executable, os.X_OK))
        executable.write_text("custom")
        with self.assertRaises(RuntimeError):
            bundle(launcher)
        self.assertEqual(executable.read_text(), "custom")

    def test_login_is_independent_private_and_removable_without_launchctl(self):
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
