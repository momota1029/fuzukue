#!/usr/bin/env python3
"""Offline only. No signing, live services, user state or executable payloads."""
import base64
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
import package_v2 as pack
import github_v2 as gh
import activate_v2 as activate
import test_bootstrap as fixtures
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

HERE = Path(__file__).resolve().parent
INDEX = "11" * 32
FEED = "22" * 32
TAG = "v2.10.0"
COMMIT = f"{10:040x}"


def executable(platform, commit):
    prefix = {"windows-x64": b"MZ" + bytes(58) + b"@\0\0\0PE\0\0\x64\x86",
              "linux-x64": b"\x7fELF\x02\x01" + bytes(12) + b">\0",
              gh.MACS[0]: b"\xcf\xfa\xed\xfe\x0c\0\0\x01",
              gh.MACS[1]: b"\xcf\xfa\xed\xfe\x07\0\0\x01"}
    return prefix[platform] + commit.encode()


def cohort(head):
    return {role: dict(revision=head["revision"], digest=head["manifest_sha256"])
            for role in pack.bootstrap.FILES}


def windows(feed, sequence):
    fixtures.fixture(feed, sequence)
    head = feed / pack.bootstrap.HEAD
    envelope = json.loads(head.read_bytes())
    payload = json.loads(base64.b64decode(envelope["payload"]))
    revision = payload["revision"]
    directory = feed / "releases" / revision
    manifest = directory / "manifest.json"
    data = json.loads(manifest.read_bytes())
    supervisor = directory / "artifacts/server/windows-x64/dogfood-windows.ps1"
    shutil.copyfile(pack.ROOT / "scripts/dogfood-windows.ps1", supervisor)
    data["windows_launcher"].update(gh.digest(supervisor))
    for item in data["artifacts"] + data["windows_enrollment"]:
        target = item["platform"]["os"] + "-x64"
        path = directory / "artifacts" / item["role"] / target / item["file"]
        path.write_bytes(executable(target, revision))
        item.update(gh.digest(path))
    manifest.write_text(json.dumps(data))
    payload["manifest_sha256"] = gh.digest(manifest)["sha256"]
    raw = json.dumps(payload).encode()
    envelope["payload"] = base64.b64encode(raw).decode()
    head.write_text(json.dumps(envelope))
    return raw


def mac(directory, platform):
    resources = {p.name: p.read_bytes() for p in
                 (HERE / "macos/start-v2.sh", HERE / "activate_v2.py", HERE / "github_v2.py", pack.ROOT / "install.sh")}
    resources.update({"bin/git": b"fixture", "fuzukue.icns": b"fixture"})
    files = {"Resources/" + name: data for name, data in resources.items()}
    files["Info.plist"] = plistlib.dumps(dict(FuzukueReleaseTag=TAG, FuzukueReleaseCommit=COMMIT,
        CFBundleIdentifier="com.fuzukue.v2", CFBundleExecutable="fuzukue-client", LSMinimumSystemVersion="15.0"))
    files["_CodeSignature/CodeResources"] = b"fixture"
    files.update({"MacOS/" + binary: executable(platform, COMMIT) for binary in gh.BINARIES})
    pack.archive(directory / gh.assets(TAG)[platform],
                 (("fuzukue.app/Contents/" + name, True, data) for name, data in files.items()))


class GitHubRelease(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.base = self.home / "state"
        self.base.mkdir()
        self.out = self.home / "release"
        self.inputs = self.home / "feed"
        self.allowed = {(FEED, windows(self.inputs, 10), bytes(64))}
        # Only the exact fixture bytes are admitted. Real rejection tested separately.
        def public(key):
            def verify(signature, raw):
                if (key.hex(), raw, signature) not in self.allowed:
                    raise InvalidSignature
            return type("Verifier", (), {"verify": staticmethod(verify)})
        verifier = patch.object(Ed25519PublicKey, "from_public_bytes", side_effect=public)
        verifier.start()
        self.addCleanup(verifier.stop)
        for platform in gh.MACS:
            mac(self.home, platform)
        self.identity = (TAG, COMMIT, INDEX, FEED)
        pack.prepare(self.out, self.home, self.inputs, *self.identity)
        self.allowed.add((INDEX, (self.out / gh.INDEX).read_bytes(), bytes(64)))
        (self.out / gh.SIG).write_bytes(bytes(64))
        self.response = dict(tag_name=TAG, draft=False, prerelease=False,
                             assets=[dict(name=p.name, state="uploaded", size=p.stat().st_size) for p in self.out.iterdir()])
        self.requests = []
        network = patch.object(gh, "fetch", side_effect=self.fetch)
        network.start()
        self.addCleanup(network.stop)

    def fetch(self, url, path, limit):
        self.requests.append(url)
        if "/releases/download/" in url:
            self.assertIn("/download/" + TAG + "/", url)
            raw = (self.out / path.name).read_bytes()
        elif url.endswith("git/ref/tags/" + TAG):
            raw = json.dumps(dict(ref="refs/tags/" + TAG, object=dict(type="tag", sha="c"*40))).encode()
        elif url.endswith("git/tags/" + "c"*40):
            raw = json.dumps(dict(sha="c"*40, object=dict(type="commit", sha=COMMIT))).encode()
        else:
            self.assertTrue(url.endswith(("releases/latest", "releases/tags/" + TAG)))
            raw = json.dumps(self.response).encode()
        self.assertLessEqual(len(raw), limit)
        path.write_bytes(raw)

    def discover(self, platform=gh.WIN, **kwargs):
        with tempfile.TemporaryDirectory(dir=self.home) as work:
            return gh.discover(Path(work), platform, INDEX, FEED, **kwargs)

    def test_reproducible_and_preflight(self):
        pack.preflight(self.out, *self.identity)
        again = self.home / "again"
        pack.prepare(again, self.home, self.inputs, *self.identity)
        for item in again.iterdir():
            self.assertEqual(item.read_bytes(), (self.out / item.name).read_bytes())
        subprocess.run(["sh", "-n", again / "install.sh"], check=True)
        for script in ("Install.ps1", "install.sh"):
            self.assertIn(INDEX, (again / script).read_text())
        with self.assertRaises(ValueError):
            pack.preflight(self.out, TAG, "a" * 40, INDEX, FEED)
        with self.assertRaises(InvalidSignature):
            pack.preflight(self.out, TAG, COMMIT, "33" * 32, FEED)
        with self.assertRaises(ValueError):
            pack.prepare(self.home / "wrong", self.home, self.inputs, TAG, COMMIT, INDEX, "33" * 32)

    def test_generated_installer_helpers(self):
        kit = self.home / "kit"
        kit.mkdir()
        powershell = (self.out / "Install.ps1").read_text()
        self.assertIn(f"$tag = '{TAG}'", powershell)
        entries = re.findall(r"^        '([^']+)' = @'\n(.*?)\n'@$", powershell, re.M | re.S)
        for name, data in entries:
            (kit / name).write_text(data)
        shell = (self.out / "install.sh").read_text()
        self.assertIn((kit / "github_v2.py").read_text(), shell)
        self.assertIn("github_v2.py", (kit / "dogfood-wsl.sh").read_text())
        win = self.home / "windows"
        linux = self.home / "linux"
        def initialize(root, feed, suffix):
            target = root / "update-install"
            target.mkdir()
            (target / "trusted-public-key").write_bytes(bytes.fromhex(FEED))
            head = pack.bootstrap.channel(feed, bytes.fromhex(FEED))[1]
            (target / "state.json").write_text(json.dumps(dict(channel="dogfood", sequence=10,
                current=cohort(head), transaction=None, channel_revision=COMMIT, channel_digest=head["manifest_sha256"])))
            (target / "update-feed-source").write_text(str(feed))
            if suffix:
                shutil.copytree(feed / "releases" / COMMIT / "artifacts/server/windows-x64",
                                target / "versions" / COMMIT / "server")
        work = self.home / "download"
        work.mkdir()
        config = gh.discover(work, gh.WIN, INDEX, FEED, requested=TAG)
        with patch.object(pack.bootstrap, "initialize", side_effect=initialize):
            pack.bootstrap.install(kit, win, linux, {}, work / "feed", bytes.fromhex(FEED), config)
        self.assertEqual(json.loads((linux / "github-v2.json").read_bytes()), config)
        self.assertEqual((linux / "update-bootstrap/github_v2.py").read_bytes(),
                         (HERE / "github_v2.py").read_bytes())
        gh.stage(linux)
        self.assertFalse((linux / "github-staging/pending.json").exists())

    def test_pair_attach_and_missing_component(self):
        release = self.inputs / "releases" / COMMIT
        for os_name in ("linux", "windows"):
            path = self.home / os_name
            shutil.copytree(release, path)
            data = json.loads((path / "manifest.json").read_bytes())
            data["artifacts"] = [item for item in data["artifacts"] if item["platform"]["os"] == os_name]
            (path / "manifest.json").write_text(json.dumps(data))
        paired = self.home / "paired"
        args = (self.home / "linux", self.home / "windows", COMMIT, 10)
        pack.pair(paired, *args)
        self.allowed.add((FEED, (paired / "channel.payload").read_bytes(), bytes(64)))
        with self.assertRaises(InvalidSignature):
            pack.attach(paired, bytes(64), INDEX)
        pack.attach(paired, bytes(64), FEED)
        pack.prepare(self.home / "complete", self.home, paired, *self.identity)
        (args[0] / "artifacts/toryo/linux-x64/toryo").unlink()
        with self.assertRaises(FileNotFoundError):
            pack.pair(self.home / "bad", *args)
        self.assertFalse((self.home / "bad").exists())

    def test_selection_and_no_update(self):
        for platform in (gh.WIN, *gh.MACS):
            self.assertEqual(self.discover(platform, requested=TAG)["commit"], COMMIT)
        self.requests.clear()
        self.assertIsNone(self.discover(current=dict(tag=TAG)))
        self.assertEqual(len(self.requests), 1)
        for change in [dict(draft=True), dict(prerelease=True), dict(tag_name="v3.0.0-beta.1"),
                       dict(assets=self.response["assets"][1:])]:
            with patch.dict(self.response, change), self.assertRaises(ValueError):
                self.discover()
        with self.assertRaises(ValueError):
            gh.keys("", FEED)

    def test_tamper_and_rollback(self):
        for tag, seq in [("v2.11.0", 9), ("v2.9.0", 10)]:
            with self.assertRaises(ValueError):
                self.discover(current=dict(tag=tag, sequence=seq, commit="b"*40))
        for name in (gh.INDEX, gh.SIG, *gh.assets(TAG).values()):
            file = self.out / name
            original = file.read_bytes()
            file.write_bytes(b"!" + original[1:])
            platform = next((p for p, n in gh.assets(TAG).items() if name == n), gh.WIN)
            with self.assertRaises((InvalidSignature, ValueError)):
                self.discover(platform)
            file.write_bytes(original)
        with self.assertRaises(ValueError):
            gh.binary(executable(gh.MACS[0], COMMIT), "toryo", gh.MACS[1], COMMIT)
        with self.assertRaises(ValueError):
            gh.binary(executable("linux-x64", "a"*40), "toryo", "linux-x64", COMMIT)

    def mac_fixture(self):
        app = self.home / "Applications/fuzukue-v2.app/Contents"
        app.mkdir(parents=True)
        (app / "MacOS").mkdir()
        (app / "MacOS/fuzukue-client").write_bytes(executable(gh.MACS[0], "a"*40))
        info = app / "Info.plist"
        info.write_bytes(plistlib.dumps(dict(FuzukueReleaseTag="v2.9.0", FuzukueReleaseCommit="a"*40)))
        before = info.read_bytes()
        (self.base / "release").write_text("v2.9.0")
        with patch.object(Path, "home", return_value=self.home):
            self.stage(gh.MACS[0], "a"*40)
        self.assertEqual(before, info.read_bytes())

    def test_stage_macos_preserves_pending_and_current(self):
        self.mac_fixture()
        self.assertFalse((self.base / "github-restart").exists())

    def stage(self, platform, commit):
        config = dict(platform=platform, index=INDEX, feed=FEED, tag="v2.9.0", sequence=9, commit=commit)
        (self.base / "github-v2.json").write_text(json.dumps(config))
        pointer = self.base / "github-staging/pending.json"
        with patch.object(Path, "replace", side_effect=OSError("disk full")), self.assertRaises(OSError):
            gh.stage(self.base)
        self.assertFalse(pointer.exists())
        self.assertFalse(list(pointer.parent.glob("verified-*")))
        gh.stage(self.base)
        before = pointer.read_bytes()
        pending = json.loads(before)
        self.assertEqual(pending["tag"], TAG)
        archive = pointer.parent / pending["directory"] / gh.assets(TAG)[platform]
        self.assertEqual(archive.read_bytes(), (self.out / archive.name).read_bytes())
        gh.stage(self.base)
        self.response["tag_name"] = "v2.9.1"
        with self.assertRaises(ValueError):
            gh.stage(self.base)
        self.assertEqual(pointer.read_bytes(), before)

    def windows_fixture(self):
        win = self.home / "win"
        feed = win / "update-feed"
        payload = windows(feed, 9)
        self.allowed.add((FEED, payload, bytes(64)))
        before = (feed / pack.bootstrap.HEAD).read_bytes()
        for root in (win, self.base):
            install = root / "update-install"
            install.mkdir()
            (install / "trusted-public-key").write_bytes(bytes.fromhex(FEED))
            (install / "update-feed-source").write_text(str(feed))
            head = json.loads(payload)
            (install / "state.json").write_text(json.dumps(dict(channel="dogfood", sequence=9,
                current=cohort(head), transaction=None, channel_revision=head["revision"], channel_digest=head["manifest_sha256"])))
        self.stage(gh.WIN, head["revision"])
        self.assertEqual(before, (feed / pack.bootstrap.HEAD).read_bytes())
        self.assertFalse((feed / "releases" / COMMIT).exists())


    def test_stage_windows_preserves_live_feed(self):
        self.windows_fixture()
        self.assertFalse((self.home / "win/github-restart").exists())

    def test_windows_normal_launch_commit(self):
        self.windows_fixture()
        win = self.home / "win"
        activate.windows(self.base, "begin")
        _, head = pack.bootstrap.channel(win / "update-feed", bytes.fromhex(FEED))
        self.assertEqual(head["revision"], COMMIT)
        (win / "update-startup.json").write_text("10")
        for root in (win, self.base):
            state = root / "update-install/state.json"
            activate.save(state, dict(activate.read(state), sequence=10, current=cohort(head),
                channel_revision=COMMIT, channel_digest=head["manifest_sha256"]))
        activate.windows(self.base, "commit", "10")
        self.assertEqual(activate.read(self.base / activate.CONFIG)["tag"], TAG)
        self.assertFalse((win / activate.READY).exists())

    def test_windows_restart_defer_and_interrupted_recovery(self):
        self.windows_fixture()
        win = self.home / "win"
        head = win / "update-feed" / pack.bootstrap.HEAD
        old = head.read_bytes()
        with activate.locked(self.base / "worker.lock"), self.assertRaises(BlockingIOError):
            activate.windows(self.base, "begin", "10")
        with self.assertRaises(ValueError):
            activate.windows(self.base, "begin", "11")
        self.assertEqual(head.read_bytes(), old)
        activate.windows(self.base, "begin", "10")
        with self.assertRaises(ValueError):
            activate.windows(self.base, "commit", "10")  # neither native cohort switched
        activate.windows(self.base, "recover")
        self.assertEqual(head.read_bytes(), old)
        self.assertFalse((win / activate.READY).exists())
        self.assertTrue((self.base / "github-failed.json").exists())

    def test_reverify_at_launch(self):
        self.windows_fixture()
        pointer = self.base / "github-staging/pending.json"
        archive = pointer.parent / activate.read(pointer)["directory"] / gh.assets(TAG)[gh.WIN]
        archive.write_bytes(b"tamper after staging")
        with self.assertRaisesRegex(ValueError, "Damaged"):
            activate.windows(self.base, "begin")
        self.assertFalse((self.base / activate.TRIAL).exists())

    def mac_coordinator(self):
        self.mac_fixture()
        home = patch.object(Path, "home", return_value=self.home)
        home.start()
        self.addCleanup(home.stop)
        def exchange(app, other):
            third = self.home / "temp"
            app.rename(third)
            other.rename(app)
            third.rename(other)
        coordinator = activate.Mac(self.base)
        for mock in (patch.object(activate, "exchange", side_effect=exchange),
                     patch.object(subprocess, "run"), patch.object(subprocess, "check_output", return_value=COMMIT),
                     patch.object(coordinator, "running", return_value=123),
                     patch.object(coordinator, "stop"), patch.object(coordinator, "start")):
            mock.start()
            self.addCleanup(mock.stop)
        return coordinator

    def test_mac_background_busy_then_normal_launch(self):
        mac = self.mac_coordinator()
        mac.apply()
        mac.stop.assert_not_called()
        self.assertTrue((self.base / activate.READY).exists())
        with patch.object(activate, "idle", return_value=True):
            mac.apply()
        mac.stop.assert_called_once()
        mac.start.assert_called_once()
        self.assertEqual(activate.read(self.base / activate.CONFIG)["commit"], COMMIT)
        self.assertFalse(mac.previous.exists())

    def test_mac_button_and_failed_health_rollback(self):
        mac = self.mac_coordinator()
        with patch.object(activate, "idle", return_value=True), self.assertRaises(ValueError):
            mac.apply("9")
        mac.start.side_effect = [ValueError("unhealthy"), None]
        with patch.object(activate, "idle", return_value=True), self.assertRaisesRegex(ValueError, "unhealthy"):
            mac.apply("10")
        self.assertEqual((self.base / "release").read_text().strip(), "v2.9.0")
        self.assertEqual((mac.bin / "fuzukue-client").read_bytes(), executable(gh.MACS[0], "a"*40))
        self.assertEqual(mac.start.call_count, 2)
        self.assertFalse((self.base / activate.TRIAL).exists())

    def test_mac_launch_waits_for_button_before_relaunch(self):
        mac = self.mac_coordinator()
        request = self.base / "github-restart"
        def close_after_click():
            request.write_text("10")
            return 0
        with patch.object(mac, "apply", return_value=None) as apply, patch.object(subprocess, "Popen") as spawn:
            spawn.return_value.wait.return_value = 0
            # A request left behind before a launch is stale.
            request.write_text("10")
            mac.launch([])
            self.assertEqual(spawn.call_count, 1)
            self.assertEqual(apply.call_count, 1)
            apply.reset_mock()
            def exit_client():
                if spawn.call_count == 2:
                    return close_after_click()
                return 0
            spawn.return_value.wait.side_effect = exit_client
            mac.launch([])
            self.assertEqual([call.args[0] for call in apply.call_args_list], [None, "10"])

    def test_idle_requires_fresh_positive_evidence(self):
        with patch.object(activate.time, "time", return_value=101), patch.object(activate.os, "kill") as probe:
            for name in ("server", "toryo"):
                path = self.base / f"github-{name}.idle"
                path.write_text("1234")
                os.utime(path, (100, 100))
            self.assertTrue(activate.idle(self.base))
            probe.assert_called_with(1234, 0)
            self.assertFalse(activate.idle(self.base, ("server", "toryo", "wsl")))
            probe.side_effect = ProcessLookupError
            self.assertFalse(activate.idle(self.base))
            probe.side_effect = None
            os.utime(self.base / "github-toryo.idle", (1, 1))
            self.assertFalse(activate.idle(self.base))

    def test_mac_failed_gui_probe_restores_pair(self):
        mac = self.mac_coordinator()
        with patch.object(subprocess, "Popen") as spawn, patch.object(activate, "idle", return_value=True):
            spawn.return_value.poll.return_value = 1
            with self.assertRaisesRegex(ValueError, "before connecting"):
                mac.apply("10", spawn)
            spawn.return_value.wait.assert_called_once()
        self.assertEqual(activate.read(self.base / activate.CONFIG)["tag"], "v2.9.0")

    def test_mac_recovery_after_process_loss(self):
        mac = self.mac_coordinator()
        mac.start.side_effect = [KeyboardInterrupt, None]
        with patch.object(activate, "idle", return_value=True), self.assertRaises(KeyboardInterrupt):
            mac.apply()
        self.assertTrue(mac.previous.exists())
        mac.apply()
        self.assertEqual(activate.read(self.base / activate.CONFIG)["tag"], "v2.9.0")
        self.assertFalse(mac.previous.exists())


class SignatureFailure(unittest.TestCase):
    def test_real_verifier_rejects_unsigned_index(self):
        with self.assertRaises(InvalidSignature):
            gh.verify_index(b"{}", bytes(64), TAG, INDEX, FEED)


def one_line(home):
    script = HERE / "test-one-line-update.py"
    if shutil.which("node"):
        subprocess.run([sys.executable, script], check=True)
        return
    # Toryo's minimal Linux image lacks Node. Substitute the installer's
    # equivalent Python metadata parser only in the temporary osascript stub.
    print("No Node.js: testing shell transactions with Python metadata fixtures", flush=True)
    parser = (pack.ROOT / "install.sh").read_text().split("<<'PYTHON'\n", 1)[1].split("\nPYTHON\n", 1)[0]
    parser = parser.replace('("secretaire", "fuzukue")]', 'binaries]').replace(
        '("server", "linux-client")', 'kinds').replace("linux-release", "macos-release").replace(
        "SHA256SUMS-linux", "SHA256SUMS-macos")
    adapter = Path(home) / "metadata"
    adapter.write_text("import sys\nv2 = sys.argv.pop() == 'true'\n"
        "binaries = ['fuzukue-v2'] if v2 else ['secretaire','fuzukue-app']\n"
        "kinds = ['macos-v2'] if v2 else ['server','macos-app']\n" + parser)
    copy = Path(home) / script.name
    source = script.read_text().replace("ROOT = Path(__file__).resolve().parents[2]",
                                        f"ROOT = Path({str(pack.ROOT)!r})")
    source = source.replace('shutil.which("node")', 'sys.executable').replace(
        '"-e", source, *args[3:]', f'{str(adapter)!r}, *args[3:]')
    copy.write_text(source)
    copy.chmod(0o700)
    subprocess.run([sys.executable, copy], check=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as home:
        os.environ.update(HOME=home, TMPDIR=home, PYTHONDONTWRITEBYTECODE="1")
        tempfile.tempdir = home
        if not unittest.main(exit=False, verbosity=2).result.wasSuccessful():
            sys.exit(1)
        for shell, path in (("bash", "scripts/dogfood-wsl.sh"), ("bash", "scripts/release/package-macos.sh"),
                            ("sh", "scripts/release/macos/start-v2.sh")):
            subprocess.run([shell, "-n", pack.ROOT / path], check=True)
        for script in ("windows/test_bootstrap.py", "test-macos-update.py"):
            subprocess.run([sys.executable, HERE / script], check=True)
        one_line(home)
