import importlib.util
from contextlib import redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"
SPEC = importlib.util.spec_from_file_location("state_root_migration", SCRIPTS / "migrate-state-root.py")
migration = importlib.util.module_from_spec(SPEC)
if os.name != "nt":
    SPEC.loader.exec_module(migration)


class OfflineStateRootTest(unittest.TestCase):
    @unittest.skipIf(os.name == "nt", "WSL fixture")
    def test_default_and_fallback(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory)

            def resolve():
                return subprocess.run(
                    ["bash", "-c", 'source "$1"; resolve_self_update_state "$2"',
                     "resolve", SCRIPTS / "self-update-state.sh", parent],
                    check=True, text=True, capture_output=True,
                )

            self.assertEqual(resolve().stdout.strip(), str(parent / "fuzukue"))
            (parent / "fuzukue-self-update").mkdir()
            fallback = resolve()
            self.assertEqual(fallback.stdout.strip(), str(parent / "fuzukue-self-update"))
            self.assertIn("migrate-state-root.sh", fallback.stderr)
            (parent / "fuzukue").mkdir()
            self.assertEqual(resolve().stdout.strip(), str(parent / "fuzukue-self-update"))
            (parent / "fuzukue" / migration.MARKER).touch()
            current = resolve()
            self.assertEqual(current.stdout.strip(), str(parent / "fuzukue"))
            self.assertEqual(current.stderr, "")

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux worker cache")
    def test_worker_cache_follows_resolved_state_root(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory)
            repo = SCRIPTS.parent
            cache = f"repo-{hashlib.sha256(os.fsencode(repo)).hexdigest()}/target"
            old = parent / "fuzukue-self-update"
            new = parent / "fuzukue"
            saved_management = old / "toryo-workspaces/registered"
            old_cache = saved_management / "build-cache" / cache
            old_cache.mkdir(parents=True)
            (old / "environment-management").write_text(str(saved_management) + "\n")
            env = {**os.environ, "XDG_STATE_HOME": directory}
            for key in ("FUZUKUE_WORKER_TARGET_DIR", "CARGO_TARGET_DIR", "TORYO_MANAGEMENT_DIR"):
                env.pop(key, None)

            def target():
                return subprocess.run(
                    ["bash", SCRIPTS / "worker-cargo.sh", "--target-path"], cwd=parent,
                    env=env, check=True, text=True, capture_output=True,
                )

            legacy = target()
            self.assertEqual(legacy.stdout.strip(), str(old_cache))
            self.assertIn("migrate-state-root.sh", legacy.stderr)
            old.rename(new)
            (new / "environment-management").write_text(str(new / saved_management.relative_to(old)) + "\n")
            current = target()
            self.assertEqual(current.stdout.strip(), str(new / old_cache.relative_to(old)))
            self.assertEqual(current.stderr, "")

    @unittest.skipIf(os.name == "nt", "WSL fixture")
    def test_preview_apply_and_rollback(self):
        self.check_migration(merge=False)

    @unittest.skipIf(os.name == "nt", "WSL fixture")
    def test_merge_and_rollback(self):
        self.check_migration(merge=True)

    def check_migration(self, merge):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory)
            old = parent / "fuzukue-self-update"
            new = parent / "fuzukue"
            server_log = new / "server.log"
            existing_config = new / "client/config.toml"
            if merge:
                existing_config.parent.mkdir(parents=True)
                existing_config.write_text(str(old))
                server_log.write_text("server state")
            repo = parent / "repo"
            enrollment = repo / "target/self-update/dogfood.toml"
            enrollment.parent.mkdir(parents=True)
            enrollment.write_text(f'wsl_state = "{old}"\n')
            job = old / "toryo/jobs/job-example/record.json"
            job.parent.mkdir(parents=True)
            payload = {"encoded": list(os.fsencode(old / "socket")), "unrelated": f"{old}-other"}
            original = json.dumps(payload)
            job.write_text(original)
            skill = old / "server/skills/fuzukue-local-self-update/SKILL.md"
            skill.parent.mkdir(parents=True)
            skill.write_text(f"Open {old}/server.\n")
            chat_defaults = old / "server/chat-defaults.toml"
            chat_defaults.write_text(f'root = "{old}/server"\n')
            cache = old / "toryo/build-cache/repo-sample/target/build.json"
            cache.parent.mkdir(parents=True)
            cache.write_text(f'"{old}/stale-build-input"')
            old.chmod(0o700)
            link = old / "environment-bridge"
            link.symlink_to(old / "toryo", target_is_directory=True)
            arguments = ["--state-parent", str(parent), "--repository", str(repo)]
            output = io.StringIO()
            with patch.object(migration, "assert_closed") as checked, patch.dict(
                os.environ, XDG_CONFIG_HOME=str(parent / "config")
            ), patch.object(sys, "argv", ["migrate", *arguments, "--dry-run"]), redirect_stdout(output):
                migration.main()
                checked.assert_called_once()
            preview = output.getvalue()
            if merge:
                self.assertIn(f"Move {old / 'toryo'} -> {new / 'toryo'}", preview)
                self.assertIn(f"Rewrite {existing_config}", preview)
            else:
                self.assertIn(f"Rename {old} -> {new}", preview)
            for path in (job, link, enrollment, skill, chat_defaults):
                self.assertIn(f"Rewrite {path}", preview)
            self.assertNotIn(str(cache), preview)
            self.assertEqual(job.read_text(), original)
            self.assertEqual(new.exists(), merge)
            self.assertFalse((new / migration.MARKER).exists())
            self.assertFalse((parent / "fuzukue.wsl-root-migration").exists())

            with patch.object(migration, "assert_closed"), patch.dict(
                os.environ, XDG_CONFIG_HOME=str(parent / "config")
            ):
                with patch.object(sys, "argv", ["migrate", *arguments]):
                    migration.main()
                migrated = new / job.relative_to(old)
                self.assertEqual(json.loads(migrated.read_text()), {
                    **payload, "encoded": list(os.fsencode(new / "socket")),
                })
                self.assertEqual((new / link.name).readlink(), new / "toryo")
                self.assertFalse(old.exists())
                self.assertTrue((new / migration.MARKER).is_file())
                self.assertEqual((new / skill.relative_to(old)).read_text(), f"Open {new}/server.\n")
                self.assertEqual((new / chat_defaults.relative_to(old)).read_text(), f'root = "{new}/server"\n')
                self.assertEqual((new / cache.relative_to(old)).read_text(), f'"{old}/stale-build-input"')
                if merge:
                    self.assertEqual(existing_config.read_text(), str(new))
                    self.assertEqual(server_log.read_text(), "server state")
                with patch.object(sys, "argv", ["migrate", *arguments, "--rollback"]):
                    migration.main()
            self.assertEqual(job.read_text(), original)
            self.assertEqual(link.readlink(), old / "toryo")
            self.assertEqual(old.stat().st_mode & 0o777, 0o700)
            self.assertEqual(enrollment.read_text(), f'wsl_state = "{old}"\n')
            self.assertEqual(new.exists(), merge)
            self.assertFalse((new / migration.MARKER).exists())

            if merge:
                self.assertEqual(set(new.iterdir()), {server_log, new / "client"})
                self.assertEqual(existing_config.read_text(), str(old))
                self.assertEqual(server_log.read_text(), "server state")

    @unittest.skipIf(os.name == "nt", "WSL fixture")
    def test_collisions_refused_in_preview_and_apply(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory)
            old = parent / "fuzukue-self-update"
            new = parent / "fuzukue"
            old.mkdir()
            new.mkdir()
            for name in ("bin", "socket"):
                (old / name).write_text("legacy")
            (new / "bin").write_text("existing")
            (new / "socket").symlink_to(new / "missing")
            with patch.object(migration, "assert_closed") as assert_closed:
                for action in (["--dry-run"], []):
                    arguments = ["migrate", "--state-parent", directory, *action]
                    with patch.object(sys, "argv", arguments):
                        with self.assertRaisesRegex(RuntimeError, "name collisions: bin, socket"):
                            migration.main()
                self.assertEqual(assert_closed.call_count, 2)
            self.assertEqual((old / "bin").read_text(), "legacy")
            self.assertEqual((old / "socket").read_text(), "legacy")
            self.assertEqual((new / "bin").read_text(), "existing")
            self.assertTrue((new / "socket").is_symlink())
            self.assertFalse((parent / "fuzukue.wsl-root-migration").exists())

    @unittest.skipUnless(shutil.which("pwsh") or shutil.which("powershell"), "PowerShell unavailable")
    def test_windows_plain_rename_and_resolver(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory)
            old = parent / "Fuzukue-SelfUpdate"
            old.mkdir()
            (old / "self-update.json").write_text("{}")
            (old / "fixture").write_text("dogfood")
            shell = shutil.which("pwsh") or shutil.which("powershell")
            subprocess.run(
                [shell, "-NoProfile", "-NonInteractive", "-Command", """
                $ErrorActionPreference = 'Stop'
                . (Join-Path $env:FIXTURE_SCRIPTS 'self-update-state.ps1')
                . (Join-Path $env:FIXTURE_SCRIPTS 'migrate-self-update-windows.ps1')
                $old = Join-Path $env:LOCALAPPDATA 'Fuzukue-SelfUpdate'
                $root = Join-Path $env:LOCALAPPDATA 'fuzukue'
                $retired = "$root.retired"
                $null = New-Item -ItemType Directory -Path $root
                if ((Resolve-SelfUpdateRoot) -ne $old) { throw 'Expected legacy root' }
                Remove-Item -LiteralPath $root
                Move-SelfUpdateRoot $old $root $retired
                if ((Resolve-SelfUpdateRoot) -ne $root) { throw 'Expected migrated root' }
                """],
                env={**os.environ, "FUZUKUE_MIGRATION_SKIP_PROCESS_SCAN": "1", "LOCALAPPDATA": directory, "FIXTURE_SCRIPTS": str(SCRIPTS)},
                check=True, capture_output=True, text=True,
            )
            self.assertFalse(old.exists())
            self.assertFalse((parent / "fuzukue.retired").exists())
            self.assertEqual((parent / "fuzukue/fixture").read_text(), "dogfood")


if __name__ == "__main__":
    unittest.main()
