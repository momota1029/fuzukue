"""WSL handoff logic only. No Windows calls, real process probes or app starts."""
from contextlib import closing, redirect_stdout
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("handoff", Path(__file__).with_name("dev-history-handoff.py"))
h = importlib.util.module_from_spec(spec)
spec.loader.exec_module(h)


class Handoff(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.home = self.base / "home"
        self.local = self.base / "local"
        self.root = self.local / "fuzukue"
        self.server = self.root / "server"
        self.dev = self.home / ".fuzukue-dev"
        self.desktop = self.local / "fuzukue-dev"
        self.profile = self.desktop / "profile"
        for path in self.server, self.dev, self.desktop:
            path.mkdir(parents=True)
        (self.local / "launcher").write_text("original")
        (self.server / "config.toml").write_text('''[[toryo]]
name="wsl"
project_workspace="sample"
[[toryo]]
name="windows"
''')
        for launcher, path in h.PROFILES.items():
            client = self.root / path
            client.mkdir(parents=True)
            (client / "appearance.json").write_text('"dark"' if launcher == "native" else '"light"')
            (client / "connections.json").write_text("private")
        self.file = self.server / "attachments/photo.png"
        self.file.parent.mkdir()
        self.file.write_bytes(b"abc")
        # Freeze a committed WAL pair before SQLite removes the fixture WAL.
        with closing(sqlite3.connect(self.base / h.DB)) as db:
            db.executescript("""PRAGMA journal_mode=WAL;
                CREATE TABLE memory_items(id,scope);
                INSERT INTO memory_items VALUES(1,'workspace:wsl'),(2,'workspace:windows');""")
            for name in h.DB, h.DB + "-wal":
                shutil.copyfile(self.base / name, self.server / name)
        self.original = h.manifest(self.root)
        self.edit = lambda result: None

    def importer(self, args, capture_output):
        _, mode, backup, stage, mapping = args
        self.assertEqual(mapping, "wsl")
        self.assertEqual(backup.parent.parent, self.home)
        self.assertFalse((backup / "client-state/connections.json").exists())
        self.assertFalse((backup / "server/config.toml").exists())
        staged = mode == "--import"
        fields = {"source_" + name: 0 for name in h.SOURCE}
        fields.update({"selected_" + name: 0 for name in h.SELECTED})
        fields.update(schema=24, marker=14, wal="true", database_bytes=(backup / "server" / h.DB).stat().st_size,
                      wal_bytes=(backup / "server" / (h.DB + "-wal")).stat().st_size,
                      source_threads=1, selected_threads=1, source_memory=2, selected_memory=2,
                      source_attachments=1, selected_attachments=1, selected_unmapped=1,
                      excluded_events=0, interrupted_closed=0, verified_attachment_bytes=3,
                      pending_work=0, staged=str(staged).lower())
        fields.update({p: str((backup / "client-state" / p).exists()).lower() for p in h.PREFS})
        if staged:
            data = stage / "data"
            shutil.copytree(backup / "server", data / "server")
            shutil.copytree(backup / "client-state", data / "profile")
            with closing(sqlite3.connect(data / "server" / h.DB)) as db:
                db.execute("UPDATE memory_items SET scope='workspace:developer' WHERE id=1")
                db.commit()
            self.edit(fields)
        output = " ".join(f"{k}={v}" for k, v in fields.items())
        return subprocess.CompletedProcess(args, 0, output.encode())

    def exercise(self, launcher="native", workspace="sample", answers=None):
        output = io.StringIO()
        with (patch.object(h.subprocess, "run", self.importer), redirect_stdout(output),
              patch("builtins.input", side_effect=answers or
                    [h.PROFILES[launcher], "wsl=developer,windows=windows", "PLACE"])):
            h.handoff("fake", self.home, self.local, launcher, workspace, lambda: None)
        self.assertNotIn("private", output.getvalue())

    def test_place(self):
        self.exercise()
        self.assertEqual(self.original, h.manifest(self.root))
        self.assertEqual((self.local / "launcher").read_text(), "original")
        self.assertEqual((self.profile / "appearance.json").read_text(), '"dark"')
        self.assertEqual(h.scopes(self.dev / "server"), {1: "workspace:developer", 2: "workspace:windows"})
        run, = self.home.glob("history-141-*")
        self.assertEqual(run.stat().st_mode & 0o777, 0o700)
        receipt = json.loads((run / "verified.json").read_text())
        self.assertEqual(receipt["backup"], h.manifest(run / "backup"))
        self.assertEqual(receipt["backup"]["server"], {k: v for k, v in self.original["server"].items()
                                                      if k != "config.toml"})
        self.assertRaises(h.Stop, self.exercise)

    def test_importer_diagnostics(self):
        for mode in ("--dry-run", "--import"):
            for stderr, suffix in (
                (b"Import stopped (source schema)\n", " (source schema)"),
                (b"Import stopped (source tables)\n", " (source tables)"),
                (b"Import stopped (source columns)\n", " (source columns)"),
                (b"Import stopped (events or referenced attachment)\n", " (events or referenced attachment)"),
                (b"Import stopped (source schema)\nprivate", ""),
                (b"Import stopped (private)\n", ""),
                (b"private\xff", ""),
            ):
                result = subprocess.CompletedProcess([], 1, b"private", stderr)
                with self.assertRaises(h.Stop) as error:
                    h.importer_inventory(result, mode, mode == "--import")
                self.assertEqual(str(error.exception), mode + " failed" + suffix)
            result = subprocess.CompletedProcess([], 0, b"private\xff")
            with self.assertRaises(h.Stop) as error:
                h.importer_inventory(result, mode, mode == "--import")
            self.assertEqual(str(error.exception), mode + " invalid inventory")

    def test_inventory_versions(self):
        fields = {f"source_{key}": 0 for key in h.SOURCE}
        fields.update({f"selected_{key}": 0 for key in h.SELECTED})
        fields.update({p: "false" for p in h.PREFS})
        fields.update(wal="false", staged="false", database_bytes=512, wal_bytes=0,
                      source_threads=1, selected_threads=1, excluded_events=0,
                      interrupted_closed=0, verified_attachment_bytes=0, pending_work=0)
        for schema, marker, subscriptions in ((23, 23, 0), (24, 14, 2), (24, 24, 1),
                                               (23, 23, 1), (23, 24, 0), (24, 23, 0),
                                               (23, 14, 0), (23, 14, 1), (22, 22, 0), (25, 25, 0), (26, 26, 0)):
            fields.update(schema=schema, marker=marker, source_subscriptions=subscriptions)
            output = " ".join(f"{k}={v}" for k, v in fields.items())
            if (schema, marker, subscriptions) in {(23, 23, 0), (24, 14, 2), (24, 24, 1), (25, 25, 0)}:
                self.assertEqual(h.inventory(output, False)["schema"], schema)
            else:
                self.assertRaises(h.Stop, h.inventory, output, False)
            if (schema, marker, subscriptions) in {(23, 23, 0), (23, 14, 0)}:
                self.assertEqual(h.inventory(output, False, True)["schema"], schema)
            else:
                self.assertRaises(h.Stop, h.inventory, output, False, True)

    def test_dogfood_revision(self):
        state = self.root / "update-install/state.json"
        self.assertIsNone(h.server_revision(self.root))
        current = {"server": {"revision": h.DOGFOOD_V23}}
        state.write_text(json.dumps({"current": current, "transaction": {}}))
        self.assertRaises(h.Stop, h.server_revision, self.root)
        state.write_text(json.dumps({"current": current}))
        self.assertEqual(h.server_revision(self.root), h.DOGFOOD_V23)
        state.write_text(json.dumps({"current": {"server": {"revision": h.DOGFOOD_V23[:8]}},
                                     "previous": current}))
        self.assertNotEqual(h.server_revision(self.root), h.DOGFOOD_V23)
        state.unlink()
        state.symlink_to(self.local / "launcher")
        self.assertRaises(h.Stop, h.server_revision, self.root)

    def test_revision_change_before_placement(self):
        def change(word):
            if word == "PLACE":
                state = {"current": {"server": {"revision": h.DOGFOOD_V23}}}
                (self.root / "update-install/state.json").write_text(json.dumps(state))

        with patch.object(h, "confirm", change):
            with self.assertRaisesRegex(h.Stop, "Windows server version changed"):
                self.exercise("self-update")
        self.assertFalse(self.profile.exists())
        self.assertFalse((self.dev / "server").exists())

    def test_route(self):
        self.assertRaises(h.Stop, self.exercise, workspace="wrong")
        self.assertRaises(h.Stop, self.exercise, answers=["client-state"])
        self.exercise("self-update")
        self.assertEqual((self.profile / "appearance.json").read_text(), '"light"')

    def test_writers(self):
        proc = self.base / "proc/123"
        proc.mkdir(parents=True)
        (proc / "comm").write_text("toryo-server\n")
        self.assertRaises(h.Stop, h.quiet_linux, proc.parent)
        (proc / "comm").write_text("bash\n")
        (proc / "cmdline").write_bytes(b"bash\0/tmp/dogfood-wsl.sh\0start\0")
        self.assertRaises(h.Stop, h.quiet_linux, proc.parent)
        (proc / "cmdline").write_bytes(b"bash\0")
        h.quiet_linux(proc.parent)
        for code, reason in ((20, "writer"), (21, "supervisor"), (22, "reparse point"),
                             (1, "inspection failure")):
            result = subprocess.CompletedProcess([], code, b"private", b"private")
            with patch.object(h.subprocess, "run", return_value=result):
                with self.assertRaises(h.Stop) as error:
                    h.quiet_windows()
                self.assertEqual(str(error.exception), "Windows " + reason)
        for failure in (OSError("private"), subprocess.TimeoutExpired("private", 60)):
            with patch.object(h.subprocess, "run", side_effect=failure):
                with self.assertRaisesRegex(h.Stop, "^Windows inspection failure$"):
                    h.quiet_windows()

    def test_refusals(self):
        for path in self.dev / "server", self.dev / "toryo", self.profile:
            path.mkdir()
            self.assertRaises(h.Stop, self.exercise)
            path.rmdir()
        self.profile.symlink_to(self.base / "missing")
        self.assertRaises(h.Stop, self.exercise)
        self.profile.unlink()
        self.file.unlink()
        self.file.symlink_to(self.local / "launcher")
        self.assertRaises(h.Stop, self.exercise)

    def test_changed_input(self):
        def source():
            return h.inputs(self.root, "client-state", "sample")
        self.assertRaises(h.Stop, h.snapshot, source, self.base / "backup",
                          lambda: self.file.write_bytes(b"bad"))

    def test_wal_disappears_before_placement(self):
        def change(word):
            if word == "PLACE":
                (self.server / (h.DB + "-wal")).unlink()

        with patch.object(h, "confirm", change):
            self.assertRaises(h.Stop, self.exercise)
        self.assertFalse(self.profile.exists())

    def test_counts_and_cancel(self):
        for self.edit in (lambda f: f.update(pending_work=1), lambda f: f.pop("pending_work"),
                          lambda f: f.update(staged="false"), lambda f: f.update(source_jobs=2),
                          lambda f: f.update(selected_unmapped=0)):
            self.assertRaises(h.Stop, self.exercise)
        self.edit = lambda f: None
        self.assertRaises(h.Stop, self.exercise, answers=[h.PROFILES["native"], "wsl=developer,windows=windows", ""])
        self.assertFalse(self.profile.exists())
        self.assertFalse((self.dev / "server").exists())

    def test_tampered_stage(self):
        def tamper(word):
            if word == "PLACE":
                stage, = self.home.glob("history-141-*/stage/data")
                (stage / "server/attachments/photo.png").write_bytes(b"bad")

        with patch.object(h, "confirm", tamper):
            self.assertRaises(h.Stop, self.exercise)
        self.assertFalse(self.profile.exists())

    def test_wrong_mapping(self):
        def remap(fields):
            stage, = self.home.glob("history-141-*/stage/data")
            with closing(sqlite3.connect(stage / "server" / h.DB)) as db:
                db.execute("UPDATE memory_items SET scope='workspace:wsl' WHERE id=2")
                db.commit()

        self.edit = remap
        self.assertRaises(h.Stop, self.exercise)
        self.assertFalse(self.profile.exists())

    def test_partial_placement(self):
        move = h.move_new

        def race(src, dst):
            dst.mkdir()
            move(src, dst)

        with patch.object(h, "move_new", race):
            self.assertRaises(h.Stop, self.exercise)
        self.assertEqual(list((self.dev / "server").iterdir()), [])
        self.assertTrue(self.profile.is_dir())
        self.assertEqual(h.manifest(self.root), self.original)
        self.assertRaises(h.Stop, self.exercise)
        # Only retire the new profile. The racing directory belongs to someone else.
        self.profile.rename(self.desktop / "retired")
        self.assertRaises(h.Stop, self.exercise)


if __name__ == "__main__":
    os.umask(0o077)
    unittest.main()
