"""Offline worker reports against a synthetic subset of the server schema."""
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("worker-outcome-report.py")
PRIVATE = "synthetic-private-marker"


def run(*args):
    return subprocess.run([sys.executable, "-IB", str(SCRIPT), *args],
                          text=True, capture_output=True)


class WorkerReport(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / (PRIVATE + " #%.sqlite3")
        self.db = sqlite3.connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript("""
            CREATE TABLE worker_jobs(
                id TEXT PRIMARY KEY, thread_id TEXT, spec TEXT, remote TEXT,
                outcome TEXT, completed_duration_ms INTEGER
            );
            CREATE TABLE events(thread_id TEXT, cursor INTEGER, body TEXT);
        """)

    def worker(self, job, status="completed", duration=None, role="heavy",
               model="gpt-6-luna", **remote):
        spec = {"model": model, "role": role, "instruction": PRIVATE}
        self.db.execute("INSERT INTO worker_jobs VALUES(?,?,?,?,?,?)",
                        (job, PRIVATE, json.dumps(spec), json.dumps(remote), status, duration))

    def event(self, cursor, kind, thread=PRIVATE, **body):
        self.db.execute("INSERT INTO events VALUES(?,?,?)",
                        (thread, cursor, json.dumps(dict(type=kind, text=PRIVATE, **body))))

    def report(self):
        self.db.commit()
        self.db.close()
        before = self.path.read_bytes()
        result = run(self.path)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        self.assertNotIn(PRIVATE, result.stdout)
        self.assertEqual(self.path.read_bytes(), before)
        self.assertEqual(list(self.path.parent.iterdir()), [self.path])
        rows = result.stdout.splitlines()
        self.assertEqual(rows[0], "model role jobs duration_count median_ms p95_ms max_ms "
                                  "status reported artifacts integration")
        return rows[1:]

    def test_checkpoint_is_independent_of_status_and_replayed_history(self):
        self.worker(PRIVATE, "failed", 120, reported_outcome="succeeded",
                    integration={"status": "stopped", "needs_rebase": True,
                                 "reason": PRIVATE, "result": {"commit": PRIVATE,
                                                               "changed_paths": [PRIVATE]}})
        self.event(1, "worker_status", job_id=PRIVATE, status="queued", model="gpt-5")
        self.event(5, "worker_status", job_id=PRIVATE, status="failed", model="gpt-6.2-sol")
        self.event(7, "worker_status", job_id=PRIVATE, thread="other", model="gpt-5")
        for i in (10, 20):
            self.event(i, "progress", worker_report=dict(
                kind="outcome", job_id=PRIVATE, outcome="succeeded", summary=PRIVATE,
                evidence=[dict(kind="artifact", id=PRIVATE), dict(kind=PRIVATE, id=PRIVATE)]))
            self.event(i + 1, "progress", worker_report=dict(
                kind="integration", job_id=PRIVATE, event=dict(outcome="promoted")))
            self.event(i + 2, "result_linked", result_id=PRIVATE, job_id="remote", toryo_host=PRIVATE)
            self.event(i + 3, "progress", worker_report=dict(
                kind="file_edits", job_id=PRIVATE, paths=[PRIVATE, PRIVATE]))
        self.assertEqual(self.report(), [
            "gpt-6.2-sol heavy 1 1 120.000 120.000 120.000 failed=1 succeeded=1 "
            "changed=1,edits=1,git=1,linked=1,reported=1 needs_rebase=1",
        ])

    def test_model_role_and_coverage_no_success_inferred_from_link(self):
        self.worker("a", duration=0, role="light")
        self.event(1, "result_linked", job_id="b", result_id="a")
        self.worker("b", duration=25, role="light", reported_outcome="no_change",
                    integration={"status": "not_applicable"})
        self.worker("c", "cancelled", -1, role="light", reported_outcome="cancelled")
        self.worker("d", role="bulk", reported_outcome="failed", has_saved_worker_output=True,
                    integration={"status": "pending"})
        self.worker("e", role="bulk", input={"model": "sonnet"}, reported_outcome="unreported",
                    integration={"status": "integrated"})
        self.worker("ongoing", status=None)
        self.assertEqual(self.report(), [
            "gpt-6-luna bulk 1 0 - - - completed=1 failed=1 saved=1 pending=1",
            "gpt-6-luna light 3 2 12.500 25.000 25.000 cancelled=1,completed=2 "
            "cancelled=1,no_change=1,unreported=1 linked=1 not_applicable=1,unknown=2",
            "sonnet bulk 1 0 - - - completed=1 unreported=1 - integrated=1",
        ])

    def test_unresolved_jobs_keep_their_status_separate_from_worker_reports(self):
        self.worker("a", "undelivered", reported_outcome="succeeded")
        self.worker("b", "stale", reported_outcome="no_change")
        self.worker("c", "unreported")
        self.assertEqual(self.report(), [
            "gpt-6-luna heavy 3 0 - - - stale=1,undelivered=1,unreported=1 "
            "no_change=1,succeeded=1,unreported=1 - unknown=3",
        ])

    def test_structured_fallback_for_older_jobs_and_document_replay(self):
        self.worker("legacy")
        self.db.execute("UPDATE worker_jobs SET remote=NULL")
        self.event(1, "progress", worker_report=dict(kind="outcome", job_id="legacy",
                                                     outcome="succeeded"))
        self.event(2, "progress", worker_report=dict(kind="integration", job_id="legacy",
                                                     event={"outcome": "tests_failed"}))
        self.event(3, "progress", worker_report=dict(kind="integration", job_id="legacy",
                                                     event={"outcome": "promoted"}))
        for i in (4, 5):
            self.event(i, "document_created", operation_id="legacy", documents=[{"id": PRIVATE}])
        self.event(6, "progress", thread="other", worker_report=dict(
            kind="outcome", job_id="legacy", outcome="failed"))
        self.assertEqual(self.report(), [
            "gpt-6-luna heavy 1 0 - - - completed=1 succeeded=1 published=1 integrated=1",
        ])

    def test_unknown_fields_and_malformed_json_are_never_echoed(self):
        self.worker(PRIVATE, PRIVATE, PRIVATE, role=PRIVATE, model="gpt-5-" + PRIVATE,
                    reported_outcome=[PRIVATE], integration={"status": PRIVATE})
        self.event(1, "progress", worker_report=dict(kind="integration", job_id=PRIVATE,
                                                     event={"outcome": [PRIVATE]}))
        self.event(2, "worker_status", job_id=[PRIVATE], model=PRIVATE)
        self.db.execute("INSERT INTO events VALUES(?,?,?)", (PRIVATE, 3, PRIVATE))
        self.db.execute("INSERT INTO worker_jobs VALUES(?,?,?,?,?,?)",
                        ("bad", PRIVATE, PRIVATE, PRIVATE, "interrupted", None))
        self.assertEqual(self.report(), [
            "unknown unknown 2 0 - - - interrupted=1,unknown=1 unknown=1,unreported=1 - unknown=2",
        ])

    def test_fixed_errors_and_no_database_creation(self):
        self.db.close()
        missing = self.path.with_name(PRIVATE)
        invalid = self.path.with_suffix(".invalid")
        invalid.write_text(PRIVATE)
        wrong = self.path.with_suffix(".wrong")
        with closing(sqlite3.connect(wrong)) as db:
            db.execute("CREATE TABLE unrelated(content)")
        for args, message in [
            ((), "Invalid arguments. See --help."),
            (("--" + PRIVATE,), "Invalid arguments. See --help."),
            ((self.path,), "No finished workers found."),
            ((missing,), "Cannot read worker snapshot."),
            ((invalid,), "Cannot read worker snapshot."),
            ((wrong,), "Cannot read worker snapshot."),
        ]:
            result = run(*args)
            self.assertEqual((result.returncode, result.stdout, result.stderr), (2, "", message + "\n"))
        self.assertFalse(missing.exists())
        Path(str(self.path) + "-wal").write_text(PRIVATE)
        result = run(self.path)
        self.assertEqual((result.returncode, result.stdout, result.stderr),
                         (2, "", "Expected a standalone SQLite snapshot.\n"))


if __name__ == "__main__":
    unittest.main()
