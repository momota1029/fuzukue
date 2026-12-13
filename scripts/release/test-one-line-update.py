#!/usr/bin/env python3
"""Exercise the real one-line update transaction with offline macOS tool fixtures."""

import ctypes
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import signal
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
TOOLS = ("codesign", "lsof", "curl", "id", "launchctl", "osascript", "plutil", "shlock",
         "sleep", "stat", "sw_vers", "sysctl", "uname", "uuidgen")


def command(tool, args):
    home = Path(os.environ["HOME"])
    base = home / BASE
    state_file = base / "fixture-state"
    app = home / "Applications/fuzukue.app"
    marker = base / "package-update-trial"
    plist = home / f"Library/LaunchAgents/{LABEL}.plist"
    state = json.loads(state_file.read_text())

    def record(event, **fields):
        state.update(fields)
        state["events"].append(event)
        state_file.write_text(json.dumps(state))

    def app_version():
        return plistlib.loads((app / "Contents/Info.plist").read_bytes())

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
    elif tool == "osascript":
        source = sys.stdin.read()
        # Keep the installer's parser and release/manifest rules. Replace just
        # Apple's host file API so the same JSON code runs offline on Linux.
        start = source.index("ObjC.import")
        end = source.index("const number", start)
        source = source[:start] + (
            'const readJSON = path => JSON.parse(require("fs").readFileSync(path));\n'
        ) + source[end:]
        source += "\nconsole.log(run(process.argv.slice(1)));"
        return subprocess.run([os.environ["FIXTURE_NODE"], "-e", source, *args[3:]], check=False).returncode
    elif tool == "stat":
        print(Path(args[-1]).stat().st_size)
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
        elif action == "bootout":
            assert marker.exists(), "Never terminate a server that admitted work"
            record("bootout", pid=None, loaded=False)
        elif action in {"kickstart", "bootstrap"}:
            current = app_version()["FuzukueReleaseTag"]
            record(action, loaded=True, pid=901 if current == NEW else 902)
        else:
            raise AssertionError(args)
    elif tool == "curl":
        if args[-1] == "http://127.0.0.1:7878/self-update/package-shutdown":
            request = json.load(sys.stdin)
            assert request == {"pid": state["pid"], "token": marker.read_text().strip()}
            if state["failure"] == "busy":
                record("refused")
                print("409")
            else:
                record("clean-exit", pid=None)
                print("204")
        elif args[-1] == "http://127.0.0.1:7878/self-update/health":
            if not state["pid"]:
                return 22
            commit = app_version()["FuzukueReleaseCommit"]
            if state["failure"] == "server" and commit == NEW_COMMIT:
                commit = OLD_COMMIT
            if "--dump-header" in args:
                header = args[args.index("--dump-header") + 1]
                Path(header).write_bytes(f"x-fuzukue-build-id: {commit}\r\n".encode())
            print(state["pid"], end="")
        else:
            raise AssertionError(f"Network request outside fixture: {args}")
    elif tool == "fuzukue":
        if args[0] == "--package-swap":
            assert state["pid"] is None and marker.exists()
            renameat2 = ctypes.CDLL(None, use_errno=True).renameat2
            assert renameat2(-100, os.fsencode(args[1]), -100, os.fsencode(args[2]), 2) == 0
            record("swap")
        elif args[0] == "--package-trial":
            assert marker.exists() and app_version()["FuzukueReleaseCommit"] == args[2]
            if state["failure"] == "app":
                return 1
            child = os.getpid()
            record("app-ready", child=child)
            (Path(args[1]) / "app-ready").write_text(f"{child} {args[2]}\n")
            signal.pause()
        else:
            raise AssertionError(args)
    else:
        raise AssertionError(tool)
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
        # Invoke only the offline fixture installer. Its PATH starts with our
        # substitutes, and curl above refuses requests beyond the fake service.
        self.script = work / "install.sh"
        self.script.write_text((ROOT / "install.sh").read_text().replace(
            "PATH=/usr/bin:/bin:/usr/sbin:/sbin", 'PATH="$FIXTURE_TOOLS:/usr/bin:/bin:/usr/sbin:/sbin"'
        ))
        self.env = {
            "HOME": str(self.home), "PATH": os.environ["PATH"],
            "FIXTURE_TOOLS": str(tools), "FIXTURE_NODE": shutil.which("node"),
            "LC_ALL": "C", "TMPDIR": str(work),
        }
        self.base = self.home / BASE
        self.base.mkdir(parents=True)
        self.state_file = self.base / "fixture-state"
        self.state_file.write_text(json.dumps(dict(loaded=True, pid=900, events=[], failure=None)))
        self.addCleanup(self.stop_fixture_app)
        self.app = self.home / "Applications/fuzukue.app"
        self.write_app(self.app, OLD, OLD_COMMIT)
        self.shipped = self.app / "Contents/MacOS/secretaire"
        (self.base / "secretaire").symlink_to(self.shipped)
        (self.base / "release").write_text(OLD + "\n")
        self.data = self.home / "user-settings-and-data"
        self.data.write_text("preserve\n")
        (self.home / "Library/Logs/fuzukue").mkdir(parents=True)
        unit = self.home / f"Library/LaunchAgents/{LABEL}.plist"
        unit.parent.mkdir(parents=True)
        unit.write_bytes(plistlib.dumps(dict(
            FuzukueInstaller="one-line",
            EnvironmentVariables={
                "FUZUKUE_MACOS_PACKAGE_TRIAL": str(self.base / "package-update-trial"),
            },
        )))
        self.fixture = work / "fixtures"
        api = self.fixture / "api"
        api.mkdir(parents=True)
        self.assets = self.fixture / "assets" / NEW
        self.assets.mkdir(parents=True)
        payload = work / "fuzukue.app"
        self.write_app(payload, NEW, NEW_COMMIT)
        artifacts = []
        for kind, asset_name, source in [
            ("macos-app", "fuzukue-app", payload),
            ("server", "secretaire", payload / "Contents/MacOS/secretaire"),
        ]:
            name = f"{asset_name}-{NEW}-{PLATFORM}.tar.gz"
            archive = self.assets / name
            with tarfile.open(archive, "w:gz") as output:
                output.add(source, arcname=source.name)
            artifacts.append(dict(
                kind=kind, platform=PLATFORM, name=name,
                size=archive.stat().st_size, sha256=hashlib.sha256(archive.read_bytes()).hexdigest(),
            ))
        manifest = self.assets / "macos-release-manifest.json"
        manifest.write_text(json.dumps(dict(
            schema_version=1, version=NEW[1:], commit=NEW_COMMIT,
            channel="beta", protocol=3, min_client_protocol=2, min_server_protocol=2, artifacts=artifacts,
        )))
        (self.assets / "SHA256SUMS-macos").write_text("".join(
            f"{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n"
            for file in sorted(self.assets.iterdir())
        ))
        (api / "releases-1.json").write_text(json.dumps([dict(
            tag_name=NEW, draft=False, prerelease=True,
            assets=[dict(name=file.name) for file in self.assets.iterdir()],
        )]))
        (api / f"ref-{NEW}.json").write_text(json.dumps(dict(
            ref=f"refs/tags/{NEW}", object=dict(type="commit", sha=NEW_COMMIT),
        )))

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
        shutil.copyfile(Path(__file__), binaries / "fuzukue")
        (binaries / "fuzukue").chmod(0o700)

    def state(self):
        return json.loads(self.state_file.read_text())

    def stop_fixture_app(self):
        if child := self.state().get("child"):
            try:
                os.kill(child, signal.SIGKILL)
            except ProcessLookupError:
                pass

    def run_installer(self, mode, *args, consent=""):
        return subprocess.run(
            ["/bin/sh", self.script, mode, *args, "--fixture", self.fixture],
            env=self.env, input=consent, text=True, capture_output=True, timeout=180,
        )

    def apply(self, failure=None, consent="apply\n"):
        self.state_file.write_text(json.dumps(dict(self.state(), failure=failure)))
        return self.run_installer("--apply-package", NEW, consent=consent)

    def assert_pair(self, tag):
        self.assertEqual((self.base / "release").read_text().strip(), tag)
        self.assertEqual(plistlib.loads((self.app / "Contents/Info.plist").read_bytes())["FuzukueReleaseTag"], tag)
        self.assertIn(tag, (self.base / "secretaire").read_text())
        self.assertEqual(self.data.read_text(), "preserve\n")
        self.assertFalse((self.base / "package-update-trial").exists())
        self.assertFalse((self.base / "install.lock").exists())

    def package_v2(self, bad_id=False):
        payload = self.assets.parent.parent / "fuzukue.app"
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
            for name in ("fuzukue", "secretaire", "fuzukue-app"):
                path = self.assets / f"{name}-{NEW}-{platform}.tar.gz"
                if not path.exists():
                    path.write_bytes(b"legacy")
        git = Path(self.env["FIXTURE_TOOLS"]) / "git"
        git.write_text(f"#!/bin/sh\necho {NEW_COMMIT}\necho 2026-01-01T00:00:00Z\n")
        git.chmod(0o700)
        subprocess.run([sys.executable, ROOT / "scripts/release/make-manifest.py", NEW,
                        "example/fuzukue", self.assets, "--macos", "--with-app", "--with-v2", "--include-intel"],
                       env=dict(self.env, PATH=str(git.parent) + ":" + self.env["PATH"]), check=True)
        (self.fixture / "api/releases-1.json").write_text(json.dumps([dict(
            tag_name=NEW, draft=False, prerelease=True, assets=[dict(name=f.name) for f in self.assets.iterdir()],
        )]))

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
        self.assertEqual(self.state()["events"][-2:], ["start-v2", "stop-v2"])
        self.assertFalse((self.home / "Applications/fuzukue-v2.app").exists())
        self.assert_pair(OLD)

    def test_discovery_and_scheduled_checks_do_not_install(self):
        check = self.run_installer("--check-package")
        self.assertEqual((check.returncode, check.stdout), (0, NEW + "\n"), check.stderr)
        scheduled = self.run_installer("--update")
        self.assertEqual(scheduled.returncode, 0, scheduled.stderr)
        self.assertEqual(self.state()["events"], [])
        self.assert_pair(OLD)

    def test_stable_installation_ignores_a_newer_beta(self):
        (self.base / "release").write_text("v0.0.9\n")
        check = self.run_installer("--check-package")
        self.assertEqual((check.returncode, check.stdout), (0, ""), check.stderr)
        self.assertEqual(self.state()["events"], [])

    def test_success_switches_the_pair_after_both_checks(self):
        result = self.apply()
        self.assertEqual(result.returncode, 0, (result.stdout, result.stderr))
        self.assertTrue(result.stdout.endswith("complete\n"))
        self.assertEqual(self.state()["events"], [
            "sign", "sign", "sign", "clean-exit", "swap", "kickstart", "app-ready",
        ])
        self.assert_pair(NEW)

    def test_busy_refuses_without_terminating_or_swapping(self):
        result = self.apply("busy")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("busy\n", result.stdout)
        self.assertEqual(self.state()["events"], ["sign", "sign", "sign", "refused"])
        self.assertEqual(self.state()["pid"], 900)
        self.assert_pair(OLD)

    def test_verification_failure_has_no_server_side_effects(self):
        archive = self.assets / f"secretaire-{NEW}-{PLATFORM}.tar.gz"
        original = archive.read_bytes()
        archive.write_bytes(bytes([original[0] ^ 1]) + original[1:])
        result = self.apply()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("downloading\nverification-error\n", result.stdout)
        self.assertEqual(self.state()["events"], [])
        self.assert_pair(OLD)

    def assert_startup_rollback(self, part):
        result = self.apply(part)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(f"{part}-start-error\n", result.stdout)
        self.assertIn("rolled-back\n", result.stdout)
        self.assertEqual(self.state()["events"][-6:], [
            "clean-exit", "swap", "kickstart", "bootout", "swap", "bootstrap",
        ])
        self.assert_pair(OLD)

    def test_server_with_wrong_build_id_restores_both_programs(self):
        self.assert_startup_rollback("server")

    def test_app_startup_failure_restores_both_programs(self):
        self.assert_startup_rollback("app")

    def test_opt_out_and_withdrawn_consent(self):
        preference = self.base / "auto-update-off"
        preference.touch()
        self.assertEqual(self.run_installer("--check-package").stdout, "")
        self.assertIn("opted-out\n", self.apply().stdout)
        self.assertEqual(self.state()["events"], [])
        preference.unlink()
        result = self.apply(consent="")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("staged\n", result.stdout)
        self.assertEqual(self.state()["events"], ["sign", "sign", "sign"])
        self.assert_pair(OLD)


if __name__ == "__main__":
    name = Path(sys.argv[0]).name
    if name in {*TOOLS, "fuzukue"}:
        sys.exit(command(name, sys.argv[1:]))
    unittest.main()
