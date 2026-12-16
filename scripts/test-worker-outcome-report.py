#!/usr/bin/env python3
"""Exercise the worker report CLI with synthetic data only."""
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

SCRIPT = Path(__file__).with_name("worker-outcome-report.py")
ASTRA = "gpt-6.3-astra"
SOL = "gpt-6-sol"


class ReportTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "secret ?#test.sqlite3"
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        db.executescript("""
            CREATE TABLE worker_jobs(id, thread_id, origin, spec, outcome, remote, completed_duration_ms);
            CREATE TABLE turns(thread_id, cursor, started_at_ms);
            CREATE TABLE events(thread_id, cursor, body);
            CREATE TABLE worker_messages(job_id, sent, text);
        """)
        for n, (stamp, duration, outcome, model, role, integration) in enumerate([
            (1000, 300, "completed", ASTRA, "heavy", "integrated"),
            (2000, 500, "failed", ASTRA, "heavy", "stopped"),
            (3000, None, "cancelled", SOL, "light", None),
            (None, -1, "secret", "gpt-6.3-astra-secret", "secret", "secret"),
            (3000, None, None, ASTRA, "heavy", "pending"),
            (4000, None, "failed", None, "bulk", None),
        ]):
            job = f"secret-{n}"
            thread = f"secret-thread-{n}"
            spec = json.dumps(dict(role=role, model=SOL, instruction="/secret/path"))
            remote = json.dumps(dict(integration=dict(status=integration)))
            db.execute("INSERT INTO worker_jobs VALUES(?,?,?,?,?,?,?)",
                       (job, thread, 1, spec, outcome, remote, duration))
            db.execute("INSERT INTO turns VALUES(?,?,?)", (thread, 1, stamp))
            events = [
                dict(type="worker_status", job_id=job, status="queued", model=SOL),
                dict(type="progress", worker_report=dict(kind="outcome", job_id=job, outcome="failed")),
                dict(type="progress", worker_report=dict(kind="outcome", job_id=job,
                     outcome=["succeeded", "succeeded", "cancelled", "secret", "succeeded", "unreported"][n])),
                dict(type="progress", worker_report=dict(kind="activity", job_id=job, outcome="failed")),
                dict(type="worker_status", job_id=job, status=outcome, model=model),
            ]
            for cursor, event in enumerate(events, 2):
                db.execute("INSERT INTO events VALUES(?,?,?)", (thread, cursor, json.dumps(event)))
        db.execute("INSERT INTO events VALUES('secret-thread-0', 7, 'bad json')")
        db.executemany("INSERT INTO worker_messages VALUES('secret-0',?,'secret')", [(1,), (1,), (0,)])
        db.commit()

    def invoke(self, *args, ok=True):
        result = subprocess.run([sys.executable, str(SCRIPT), "--db", str(self.path), *args],
                                capture_output=True, text=True)
        self.assertNotIn("secret", result.stdout + result.stderr)
        self.assertEqual(result.returncode == 0, ok, result.stderr)
        return [json.loads(line) for line in result.stdout.splitlines()]

    def test_splits_reports_from_integration_and_redacts(self):
        original = self.path.read_bytes()
        rows = self.invoke()
        self.assertEqual(self.path.read_bytes(), original)
        self.assertEqual(sum(row["jobs"] for row in rows), 5)
        groups = {(row["model"], row["role"]): row for row in rows}
        heavy = groups[ASTRA, "heavy"]
        self.assertEqual(heavy["job"], {"completed": 1, "failed": 1})
        self.assertEqual(heavy["report"], {"succeeded": 2})
        self.assertEqual(heavy["integration"], {"integrated": 1, "stopped": 1})
        self.assertEqual((heavy["sent"], heavy["unsent"]), (2, 1))
        self.assertEqual((heavy["median_duration_ms"], heavy["duration_samples"]), (400, 2))
        self.assertEqual(groups[SOL, "light"]["report"], {"cancelled": 1})
        self.assertEqual(groups["unknown", "bulk"]["report"], {"unreported": 1})
        self.assertIsNone(groups["unknown", "unknown"]["median_duration_ms"])

    def test_bounds_use_turn_start_and_exclude_unknown_dates(self):
        [row] = self.invoke("--since", "1970-01-01T00:00:02Z", "--until", "1970-01-01T09:00:03+09:00")
        self.assertEqual(row["job"], {"failed": 1})
        self.assertEqual(row["median_duration_ms"], 500)
        self.invoke("--since", "secret-invalid", ok=False)

    def test_missing_database_is_never_created(self):
        self.path = self.path.with_name("secret-missing.sqlite3")
        self.invoke(ok=False)
        self.assertFalse(self.path.exists())


if __name__ == "__main__":
    unittest.main()
