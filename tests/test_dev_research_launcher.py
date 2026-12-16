"""The native macOS Dev launcher validates the active release on every call."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


@unittest.skipUnless(sys.platform == "darwin", "macOS Dev launcher")
class Launcher(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.root = Path(tmp.name).resolve() / "Dev directory"
        cls.root.mkdir()
        cls.launcher = cls.root / "research-harness"
        script = Path(__file__).resolve().parents[1] / "scripts/build-research-launcher.sh"
        subprocess.run([script, cls.launcher], check=True)

    def invoke(self, expected=None):
        result = subprocess.run([self.launcher, "method", "a b", "--root", "資料"],
                                cwd=self.root, env={"PATH": ""}, capture_output=True, text=True)
        if expected is None:
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, "")
        else:
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines(),
                             [expected, "research-harness", "method", "a b", "--root", "資料"])

    def test_rechecks_release_and_never_follows_redirects(self):
        path = self.root / "versions.json"
        path.write_text('{"current":[]}')
        self.invoke()
        for name in ("a", "b"):
            key = name * 32
            release = self.root / key
            release.mkdir()
            cli = release / "secretaire"
            cli.write_text(f"""#!/bin/sh
printf '%s\\n' {name} "$@"
""")
            cli.chmod(0o700)
            digest = hashlib.sha256(cli.read_bytes()).hexdigest()
            manifest = {"current": {"id": key, "hashes": {"secretaire": digest}}}
            path.write_text(json.dumps(manifest))
            self.invoke(name)
            cli.write_text(cli.read_text().replace(name + ' "$@"', 'x "$@"'))
            self.invoke()
        cli.write_text(cli.read_text().replace('x "$@"', 'b "$@"'))
        self.invoke("b")
        for item in (path, cli, release):
            original = item.rename(item.with_suffix(".saved"))
            item.symlink_to(original)
            self.invoke()
            item.unlink()
            original.rename(item)
        manifest["current"]["id"] = "../" + key
        path.write_text(json.dumps(manifest))
        self.invoke()


if __name__ == "__main__":
    unittest.main()
