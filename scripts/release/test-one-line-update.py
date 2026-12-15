#!/usr/bin/env python3
"""Exercise the real one-line update transaction with offline macOS tool fixtures."""

import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
OLD = "v0.1.0-beta.3"
NEW = "v0.1.0-beta.4"
OLD_COMMIT = "a" * 40
NEW_COMMIT = "b" * 40
PLATFORM = "macos-aarch64"
LABEL = "com.fuzukue.desktop.server"
BASE = "Library/Application Support/fuzukue/desktop-install"
TOOLS = ("codesign","lsof","id","launchctl","plutil","shlock","sleep","sw_vers","sysctl","uname")


def command(tool, args):
    home = Path(os.environ["HOME"])
    base = home / BASE
    state_file = base / "fixture-state"
    plist = home / f"Library/LaunchAgents/{LABEL}.plist"
    state = json.loads(state_file.read_text())

    def record(event, **fields):
        state.update(fields)
        state["events"].append(event)
        state_file.write_text(json.dumps(state))

    if tool in {"sw_vers", "id", "uuidgen", "sysctl"}:
        print({"sw_vers": "15.2", "id": "501", "uuidgen": "fixture-nonce", "sysctl": state.get("arm64", "1")}[tool])
    elif tool == "uname":
        print("Darwin" if args == ["-s"] else state.get("arch", "arm64"))
    elif tool == "plutil":
        path = Path(args[-1])
        if args[0] == "-create":
            path.write_bytes(plistlib.dumps({}))
            return 0
        value = plistlib.loads(path.read_bytes())
        if args[0] == "-lint":
            return 0
        if args[0] in {"-replace", "-insert"}:
            parts = args[1].split(".")
            obj = value
            for part in parts[:-1]:
                obj = obj[part]
            key = int(parts[-1]) if isinstance(obj, list) else parts[-1]
            obj[key] = {"-json": json.loads, "-integer": int, "-bool": lambda x: x == "YES",
                        "-string": str}[args[2]](args[3])
            path.write_bytes(plistlib.dumps(value))
            return 0
        for part in args[1].split("."):
            value = value[part]
        print(value)
    elif tool == "shlock":
        with Path(args[-1]).open("x") as lock:
            lock.write(args[1])
    elif tool == "codesign":
        assert Path(args[-1]).exists()
        record("sign")
    elif tool == "sleep":
        import time
        time.sleep(0.03)
    elif tool == "lsof":
        if "-p" not in args or state["failure"] == "v2":
            return 1
        assert args[args.index("-p") + 1] == "903"
        print(903)
    elif tool == "launchctl":
        action, service = args[:2]
        v2 = home / "Library/LaunchAgents/com.fuzukue.v2.server.plist"
        if action == "bootstrap" and args[2] == str(v2):
            record("start-v2", v2=True)
            return 0
        if service == "gui/501/com.fuzukue.v2.server":
            if not state.get("v2"):
                return 1
            if action == "bootout":
                record("stop-v2", v2=False)
                return 0
            print(f"path = {v2}\npid = 903")
            return 0
        if action == "print":
            if service == "gui/501":
                return 0
            if service != f"gui/501/{LABEL}" or not state["loaded"]:
                return 1
            print(f"path = {plist}")
            if state["pid"]:
                print(f"pid = {state['pid']}")
        elif action == "bootout" and service == f"gui/501/{LABEL}":
            record("stop-old", loaded=False)
        elif action == "bootstrap" and args[2] == str(plist):
            record("restore-old", loaded=True)
        else:
            return 1
    return 0


class OneLineUpdate(unittest.TestCase):
    def setUp(self):
        job = tempfile.TemporaryDirectory()
        self.addCleanup(job.cleanup)
        work = Path(job.name)
        self.home = work / "Fixture Home"
        tools = work / "bin"
        tools.mkdir()
        for tool in TOOLS:
            (tools / tool).symlink_to(Path(__file__).resolve())
        self.script = work / "install.sh"
        self.script.write_text((ROOT / "install.sh").read_text().replace(
            "PATH=/usr/bin:/bin:/usr/sbin:/sbin", 'PATH="$FIXTURE_TOOLS:/usr/bin:/bin:/usr/sbin:/sbin"'
        ))
        self.env = {
            "HOME": str(self.home), "PATH": os.environ["PATH"],
            "FIXTURE_TOOLS": str(tools),
            "LC_ALL": "C", "TMPDIR": str(work),
        }
        self.base = self.home / BASE
        self.base.mkdir(parents=True)
        self.state_file = self.base / "fixture-state"
        self.state_file.write_text(json.dumps(dict(loaded=True, pid=900, events=[], failure=None)))
        self.app = self.home / "Applications/fuzukue.app"
        self.write_app(self.app, OLD, OLD_COMMIT)
        self.shipped = self.app / "Contents/MacOS/secretaire"
        (self.base / "secretaire").symlink_to(self.shipped)
        (self.base / "release").write_text(OLD + "\n")
        self.data = self.base / "conversations.sqlite3"
        self.data.write_text("preserve\n")
        (self.home / "Library/Logs/fuzukue").mkdir(parents=True)
        unit = self.home / f"Library/LaunchAgents/{LABEL}.plist"
        unit.parent.mkdir(parents=True)
        self.old_unit = unit
        unit.write_bytes(plistlib.dumps(dict(Label=LABEL, FuzukueInstaller="one-line")))
        self.assets = self.fixture = work / "fixtures"
        self.assets.mkdir()

    def write_app(self, app, tag, commit):
        contents = app / "Contents"
        binaries = contents / "MacOS"
        resources = contents / "Resources"
        binaries.mkdir(parents=True)
        (resources / "bin").mkdir(parents=True)
        (contents / "Info.plist").write_bytes(plistlib.dumps(dict(
            CFBundleIdentifier="com.fuzukue.desktop",
            CFBundleIconFile="fuzukue.icns",
            FuzukueReleaseTag=tag,
            FuzukueReleaseCommit=commit,
        )))
        for path in (binaries / "secretaire", resources / "bin/git"):
            path.write_text(f"#!/bin/sh\n# {tag}\nexit 0\n")
            path.chmod(0o700)
        for name in ("install.sh", "fuzukue.icns"):
            (resources / name).write_text("fixture\n")
    def state(self):
        return json.loads(self.state_file.read_text())

    def run_installer(self, mode, *args, consent=""):
        return subprocess.run(
            ["/bin/sh", self.script, mode, *args, "--fixture", self.fixture],
            env=self.env, input=consent, text=True, capture_output=True, timeout=180,
        )

    def assert_pair(self, tag):
        self.assertEqual((self.base / "release").read_text().strip(), tag)
        self.assertEqual(plistlib.loads((self.app / "Contents/Info.plist").read_bytes())["FuzukueReleaseTag"], tag)
        self.assertIn(tag, (self.base / "secretaire").read_text())
        self.assertEqual(self.data.read_text(), "preserve\n")
        self.assertFalse((self.base / "package-update-trial").exists())
        self.assertFalse((self.base / "install.lock").exists())

    def package_v2(self, bad_id=False):
        payload = self.assets.parent / "fuzukue.app"
        if payload.exists():
            shutil.rmtree(payload)
        self.write_app(payload, NEW, NEW_COMMIT)
        contents = payload / "Contents"
        info = contents / "Info.plist"
        info.write_bytes(plistlib.dumps(dict(plistlib.loads(info.read_bytes()),
            CFBundleIdentifier="com.fuzukue.v2", CFBundleExecutable="fuzukue-client")))
        shutil.copy(ROOT / "scripts/release/macos/start-v2.sh", contents / "Resources")
        binaries = contents / "MacOS"
        shutil.rmtree(binaries)
        binaries.mkdir()
        for name in ("fuzukue-client", "fuzukue-server", "toryo-server", "toryo", "fuzukue-git-watch"):
            commit = OLD_COMMIT if bad_id and name == "fuzukue-server" else NEW_COMMIT
            (binaries / name).write_text(f'#!/bin/sh\n[ "$1" = --build-id ] || exit 1\necho {commit}\n')
            (binaries / name).chmod(0o700)
        for platform in (PLATFORM, "macos-x86_64"):
            (contents / "Resources/platform").write_text(platform)
            archive = self.assets / f"fuzukue-v2-{NEW}-{platform}.tar.gz"
            with tarfile.open(archive, "w:gz") as tar:
                tar.add(payload, arcname=payload.name)
        git = Path(self.env["FIXTURE_TOOLS"]) / "git"
        git.write_text(f"#!/bin/sh\necho {NEW_COMMIT}\necho 2026-01-01T00:00:00Z\n")
        git.chmod(0o700)
        subprocess.run([sys.executable, ROOT / "scripts/release/make-manifest.py", NEW,
                        "example/fuzukue", self.assets, "--include-intel"],
                       env=dict(self.env, PATH=str(git.parent) + ":" + self.env["PATH"]), check=True)
        (self.fixture / "release").write_text(f"{NEW} {NEW_COMMIT}\n")

    def test_cleanup_only_removes_owned_launch_agents(self):
        self.package_v2()
        other = self.old_unit.with_name("com.fuzukue.secretaire.plist")
        other.write_bytes(plistlib.dumps(dict(Label=other.stem)))
        result = self.run_installer("--v2", "--skip-agents")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(other.exists())
        self.assertFalse(self.old_unit.exists())
        self.assertIn("stop-old", self.state()["events"])
        self.assert_pair(OLD)

    def test_default_install_retires_managed_release_agent(self):
        self.package_v2()
        unit = self.old_unit.with_name("com.fuzukue.secretaire.plist")
        header = b"<!-- Managed by fuzukue release installer -->"
        unit.write_bytes(plistlib.dumps(dict(Label=unit.stem)).replace(b"<plist ", header + b"\n<plist "))
        result = self.run_installer("--skip-agents")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(unit.exists())
        self.assert_pair(OLD)

    def test_v2_both_architectures_and_rosetta(self):
        self.package_v2()
        app = self.home / "Applications/fuzukue-v2.app"
        unit = self.home / "Library/LaunchAgents/com.fuzukue.v2.server.plist"
        for arch, arm64, platform in [("arm64", "1", PLATFORM), ("x86_64", "0", "macos-x86_64"),
                                      ("x86_64", "1", PLATFORM)]:
            self.state_file.write_text(json.dumps(dict(self.state(), arch=arch, arm64=arm64)))
            result = self.run_installer("--v2", "--skip-agents")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((app / "Contents/Resources/platform").read_text(), platform)
            base = self.base.parent / "v2"
            self.assertEqual(plistlib.loads(unit.read_bytes())["ProgramArguments"],
                             ["/bin/sh", str(app / "Contents/Resources/start-v2.sh"), str(base)])
            self.assertEqual((base / "release").read_text().strip(), NEW)
            self.assertTrue(self.state()["v2"])
            self.assertEqual(self.run_installer("--v2", "--uninstall").returncode, 0)
            self.assertTrue((base / "config.toml").exists())
            self.assertFalse(app.exists())
            self.assert_pair(OLD)

    def test_v2_no_legacy_fallback_and_bad_packages(self):
        result = self.run_installer("--v2", "--stage-only", "--skip-agents")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("No eligible v2", result.stderr)
        self.package_v2(bad_id=True)
        result = self.run_installer("--v2", "--stage-only", "--skip-agents")
        self.assertIn("could not be verified", result.stderr)
        self.package_v2()
        archive = self.assets / f"fuzukue-v2-{NEW}-{PLATFORM}.tar.gz"
        archive.write_bytes(b"x" * archive.stat().st_size)
        result = self.run_installer("--v2", "--stage-only", "--skip-agents")
        self.assertIn("could not be verified", result.stderr)
        self.assertFalse((self.home / "Applications/fuzukue-v2.app").exists())
        self.assert_pair(OLD)

    def test_v2_failed_listener_rolls_back(self):
        self.package_v2()
        self.state_file.write_text(json.dumps(dict(self.state(), failure="v2")))
        result = self.run_installer("--v2", "--skip-agents")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.state()["events"][-3:], ["start-v2", "stop-v2", "restore-old"])
        self.assertFalse((self.home / "Applications/fuzukue-v2.app").exists())
        self.assert_pair(OLD)

if __name__ == "__main__":
    name = Path(sys.argv[0]).name
    if name in TOOLS:
        sys.exit(command(name, sys.argv[1:]))
    unittest.main()
