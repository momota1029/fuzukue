"""Isolated, inert fixtures. No publication, signing, Windows processes or real installs."""
import base64
import hashlib
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch
import re

import bootstrap as b
from package import HELPERS, package


def digest(data):
    return hashlib.sha256(data).hexdigest()


def fixture(feed, sequence):
    revision = f"{sequence:040x}"
    directory = feed / "releases" / revision
    release = dict(schema=1, revision=revision, protocol=dict(min=1, current=3, max=3),
                   artifacts=[], windows_enrollment=[])

    def asset(system, role, name):
        path = directory / "artifacts" / role / (system + "-x64") / name
        path.parent.mkdir(parents=True, exist_ok=True)
        data = ("INERT FIXTURE " + name).encode()
        path.write_bytes(data)
        return dict(platform=dict(os=system, arch="x64"), role=role, file=name,
                    sha256=digest(data), size=len(data))

    for system, suffix in (("linux", ""), ("windows", ".exe")):
        for role, files in b.FILES.items():
            for name in files:
                release["artifacts"].append(asset(system, role, name + suffix))
    release["windows_launcher"] = asset("windows", "server", "dogfood-windows.ps1")
    for name in ("fuzukue-launcher.exe", "fuzukue.ico"):
        release["windows_enrollment"].append(asset("windows", "server", name))
    data = json.dumps(release).encode()
    (directory / "manifest.json").write_bytes(data)
    payload = json.dumps(dict(schema=1, revision=revision, name="dogfood", sequence=sequence,
                              manifest_sha256=digest(data))).encode()
    (feed / b.HEAD).parent.mkdir(parents=True, exist_ok=True)
    (feed / b.HEAD).write_text(json.dumps(dict(payload=base64.b64encode(payload).decode(),
                                              signature=base64.b64encode(bytes(64)).decode())))


def fake_init(root, feed, suffix):
    _, offer = b.channel(feed, bytes(32))
    install = root / "update-install"
    revision = offer["revision"]
    install.mkdir()
    (install / "update-feed-source").write_text(str(feed))
    (install / "trusted-public-key").write_bytes(bytes(32))
    (install / "state.json").write_text(json.dumps(dict(channel="dogfood", sequence=offer["sequence"],
        channel_revision=revision, channel_digest=offer["manifest_sha256"])))
    if suffix:
        shutil.copytree(feed / "releases" / revision / "artifacts/server/windows-x64",
                        install / "versions" / revision / "server")


class Bootstrap(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        translator = patch("bootstrap.windows", side_effect=str)
        translator.start()
        self.addCleanup(translator.stop)
        self.base = Path(tmp.name)
        self.win = self.base / "Windows With Spaces"
        self.linux = self.base / "Linux"
        self.feed = self.base / "feed"
        self.key = self.base / "public"
        self.key.write_bytes(bytes(32))
        self.pin = digest(bytes(32))
        self.output = self.base / "fixture" / "Install.ps1"
        self.kit = self.base / "temporary helpers"
        self.kit.mkdir()
        self.profile = {"distro": "Fixture"}
        fixture(self.feed, 1)

    def build(self):
        script = Path(tempfile.mkdtemp(dir=self.base)) / "Install.ps1"
        package(script, self.feed, self.key, self.pin)
        self.output = script
        text = script.read_text()
        self.assertIn("$pinned = '" + self.key.read_bytes().hex() + "'", text)
        self.extract_helpers(text)

    def extract_helpers(self, text):
        entries = dict(re.findall(r"^        '([^']+)' = @'\n(.*?)\n'@$", text, re.M | re.S))
        self.assertEqual(set(entries), {path.name for path in HELPERS})
        for source in HELPERS:
            self.assertEqual(entries[source.name], source.read_text())
            (self.kit / source.name).write_text(entries[source.name])

    def test_standalone_script(self):
        package(self.output)
        self.assertEqual(list(self.output.parent.iterdir()), [self.output])
        text = self.output.read_text()
        self.assertEqual(self.output.read_bytes(), (Path(__file__).resolve().parents[3] / "dist/Install.ps1").read_bytes())
        self.assertIn("$pinned = ''", text)
        self.assertIn("if (!$PublicKeyHex) { throw", text)
        self.assertIn("$script $root $mode $Feed $PublicKeyHex", text)
        self.extract_helpers(text)

    def install(self):
        b.install(self.kit, self.win, self.linux, self.profile, self.output.parent / "feed", self.key.read_bytes())

    def test_prerequisites(self):
        with patch("bootstrap.os.getuid", return_value=0):
            with self.assertRaisesRegex(ValueError, "non-root"):
                b.main()
        with patch("bootstrap.os.getuid", return_value=1000), patch("bootstrap.platform.release", return_value="WSL2"), \
                patch.dict(b.os.environ, WSL_INTEROP="fixture"), patch("bootstrap.shutil.which", return_value=None):
            with self.assertRaisesRegex(ValueError, "jq"):
                b.main()

    @patch("bootstrap.subprocess.run")
    def test_native_init_arguments(self, run):
        for root, suffix in ((self.win, ".exe"), (self.linux, "")):
            root.mkdir()
            b.initialize(root, self.feed, suffix)
            command = run.call_args.args[0]
            self.assertEqual(list(map(str, command)), [
                str(root / "update-bootstrap" / ("toryo" + suffix)), "update", "init",
                str(root / "update-install"), str(self.feed), str(root / "trusted-public-key"), "dogfood"])
            self.assertTrue(run.call_args.kwargs["check"])

    def test_bad_signature_and_pin(self):
        with self.assertRaisesRegex(ValueError, "signature"):
            self.build()
        with self.assertRaisesRegex(ValueError, "fingerprint"):
            package(self.output, self.feed, self.key, "wrong")
        self.assertFalse(self.output.exists())

    @patch("cryptography.hazmat.primitives.asymmetric.ed25519.Ed25519PublicKey")
    def test_allowlist_and_determinism(self, verifier):
        for name in ("signing.pk8", "conversations.sqlite3", "self-update.json", ".env"):
            (self.feed / name).write_text("secret")
        self.build()
        first = self.output.read_bytes()
        with self.assertRaisesRegex(ValueError, "overwrite"):
            package(self.output)
        self.build()
        self.assertEqual(first, self.output.read_bytes())
        self.assertEqual(sorted(p.name for p in self.output.parent.iterdir()), ["Install.ps1", "feed"])
        self.assertFalse((self.output.parent / "feed/signing.pk8").exists())
        self.assertEqual(sum(p.is_file() for p in (self.output.parent / "feed").rglob("*")), 15)
        next(self.feed.rglob("toryo.exe")).write_bytes(b"wrong")
        with self.assertRaisesRegex(ValueError, "size"):
            self.build()
        self.assertEqual(first, self.output.read_bytes())

    @patch("cryptography.hazmat.primitives.asymmetric.ed25519.Ed25519PublicKey")
    @patch("bootstrap.initialize", side_effect=fake_init)
    def test_install_alongside_classic_state(self, init, verifier):
        old = self.base / "fuzukue"
        project = old / "home%example%notes"
        project.mkdir(parents=True)
        timeline = project / "thread-timeline.jsonl"
        timeline.write_bytes(b"history")
        self.assertEqual(b.installation_root(old), self.base / "fuzukue-v2")
        (old / "server-builds").mkdir()
        binary = old / "server-builds/secretaire"
        binary.write_bytes(b"old binary")
        database = old / "history.sqlite3"
        database.write_bytes(b"keep")
        self.linux = b.installation_root(old)
        self.assertEqual(self.linux, self.base / "fuzukue-v2")
        self.build()
        self.install()
        self.assertEqual(self.linux, b.installation_root(old))
        self.install()
        self.assertEqual(database.read_bytes(), b"keep")
        self.assertEqual(binary.read_bytes(), b"old binary")
        self.assertEqual(timeline.read_bytes(), b"history")
        self.assertFalse((old / "bootstrap-v2").exists())
        (old / "update-install").mkdir()
        self.assertEqual(b.installation_root(old), old)
        alias = self.base / "alias"
        alias.symlink_to(old)
        self.assertEqual(b.installation_root(alias), alias)

    @patch("cryptography.hazmat.primitives.asymmetric.ed25519.Ed25519PublicKey")
    @patch("bootstrap.initialize", side_effect=fake_init)
    def test_install_upgrade_and_downgrade(self, init, verifier):
        self.build()
        self.install()
        self.assertEqual(init.call_count, 2)
        self.assertTrue((self.win / "update-bootstrap/fuzukue-launcher.exe").exists())
        sentinel = self.win / "workspace/notes"
        sentinel.write_text("keep")
        self.install()
        fixture(self.feed, 2)
        self.build()
        self.install()
        self.assertEqual(b.channel(self.win / "update-feed", bytes(32))[1]["sequence"], 2)
        self.assertEqual(init.call_count, 2)
        with (self.linux / "worker.lock").open("rb") as worker:
            b.fcntl.flock(worker, b.fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                self.install()
        fixture(self.feed, 1)
        self.build()
        with self.assertRaisesRegex(ValueError, "conflicting"):
            self.install()
        self.assertEqual(sentinel.read_text(), "keep")
        self.assertEqual(b.channel(self.win / "update-feed", bytes(32))[1]["sequence"], 2)
        self.profile["distro"] = "Other"
        with self.assertRaisesRegex(ValueError, "profile"):
            self.install()

    @patch("cryptography.hazmat.primitives.asymmetric.ed25519.Ed25519PublicKey")
    def test_failure_and_existing_root(self, verifier):
        self.build()
        with patch("bootstrap.initialize", side_effect=lambda *args: fake_init(*args)
                   if not args[-1] else b.require(False, "Windows init failed")):
            with self.assertRaisesRegex(ValueError, "Windows init"):
                self.install()
        self.assertFalse(self.win.exists())
        self.assertFalse(self.linux.exists())
        self.linux.mkdir()
        with self.assertRaisesRegex(ValueError, "preserved"):
            self.install()
        self.assertTrue(self.linux.exists())
        next(self.output.parent.rglob("toryo.exe")).unlink()
        self.linux.rmdir()
        with self.assertRaisesRegex(ValueError, "size"):
            self.install()
        self.assertFalse(self.win.exists())


if __name__ == "__main__":
    unittest.main()
