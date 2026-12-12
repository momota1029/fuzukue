import fcntl
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "scripts/migrate-self-update-wsl.sh"


class SelfUpdateRootMigrationTest(unittest.TestCase):
    def test_wsl_migration_refuses_active_worker_and_preserves_backups_on_retry(self):
        with tempfile.TemporaryDirectory() as directory:
            fixture = Path(directory)
            enrollment = fixture / "repo/target/self-update"
            install = fixture / "state/update-install"
            for path in enrollment, install:
                path.mkdir(parents=True)
            wslpath = fixture / "wslpath"
            wslpath.write_text('#!/bin/sh\nprintf "%s\\n" "$2"\n', encoding="utf-8")
            wslpath.chmod(0o700)
            old = "/mnt/c/Users/test user/AppData/Local/dogfood"
            new = "/mnt/c/Users/test user/AppData/Local/fuzukue"
            stamp = "20261209T1200001234567Z"
            config = enrollment / "dogfood.toml"
            source = install / "update-feed-source"
            original = (
                f"windows_root = {json.dumps(old)}\n"
                f"feed = {json.dumps(old + '/update-feed')}\n"
                f"unrelated = {json.dumps(old + '-other')}\n"
            )
            config.write_text(original, encoding="utf-8")
            source.write_text(old + "/update-feed\n", encoding="utf-8")

            def migrate(action, *args):
                return subprocess.run(
                    ["bash", SCRIPT, fixture / "repo", fixture / "state",
                     old, new, action, *args],
                    env={**os.environ, "FUZUKUE_MIGRATION_SKIP_PROCESS_SCAN": "1", "PATH": f"{fixture}:{os.environ['PATH']}",
                         "XDG_CONFIG_HOME": str(fixture / "config")},
                    text=True, capture_output=True,
                )

            with (fixture / "state/worker.lock").open("w") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                blocked = migrate("check")
                self.assertNotEqual(blocked.returncode, 0)
                self.assertIn("Close Fuzukue", blocked.stderr)
                self.assertNotEqual(migrate("dry-run").returncode, 0)
            checked = migrate("check")
            self.assertEqual(checked.returncode, 0, checked.stderr)
            self.assertEqual(config.read_text(), original)
            preview = migrate("dry-run")
            self.assertEqual(preview.returncode, 0, preview.stderr)
            self.assertIn(f"Rewrite {config}", preview.stdout)
            self.assertIn(f"Rewrite {source}", preview.stdout)
            self.assertEqual(config.read_text(), original)
            self.assertEqual(source.read_text(), old + "/update-feed\n")

            for _ in range(2):
                result = migrate("apply", stamp)
                self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f'windows_root = "{new}"', config.read_text())
            self.assertIn(f'feed = "{new}/update-feed"', config.read_text())
            self.assertIn(f'unrelated = "{old}-other"', config.read_text())
            self.assertEqual(source.read_text(), new + "/update-feed\n")
            self.assertEqual(config.with_name(f"{config.name}.root-migration-{stamp}").read_text(), original)
            self.assertEqual(source.with_name(f"{source.name}.root-migration-{stamp}").read_text(), old + "/update-feed\n")


if __name__ == "__main__":
    unittest.main()
