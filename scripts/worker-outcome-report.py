#!/usr/bin/env python3
"""Summarize finished workers in a self-contained, offline fuzukue SQLite snapshot."""
from collections import Counter, defaultdict
from contextlib import closing
from dataclasses import dataclass, field
from pathlib import Path
import sqlite3
import sys
from typing import Optional

sys.path.insert(0, str(Path(__file__).resolve().parent))  # Also support python3 -I.
from report_common import MODELS, ReportParser, fail, label, number, obj, record, summary


ROLES = ("light", "heavy", "bulk")
STATUSES = ("completed", "failed", "cancelled", "interrupted", "undelivered", "stale", "unreported")
REPORTS = ("succeeded", "failed", "no_change", "cancelled", "unreported")
INTEGRATIONS = ("integrated", "stopped", "needs_rebase", "not_started", "pending", "not_applicable")
RECEIPTS = {"promoted": "integrated", "conflict": "needs_rebase",
            "tests_failed": "stopped", "needs_user": "stopped"}


@dataclass
class History:
    model: Optional[str] = None
    reported: Optional[str] = None
    integration: Optional[str] = None
    artifacts: set = field(default_factory=set)


def history(db):
    # A finished job's compact checkpoint no longer includes input.model.
    # Fold replayed events into one record per local job, in cursor order.
    jobs = defaultdict(History)
    for thread, raw in db.execute("""
        SELECT thread_id, body FROM events
        WHERE CASE WHEN json_valid(body) THEN
            json_extract(body, '$.type') IN ('worker_status', 'result_linked', 'document_created')
            OR (json_extract(body, '$.type') = 'progress'
                AND json_extract(body, '$.worker_report.kind') IN ('outcome', 'file_edits', 'integration'))
        END
        ORDER BY thread_id, cursor
    """):
        event = record(raw)
        kind = event.get("type")
        report = obj(event.get("worker_report"))
        if kind == "progress":
            job_id = report.get("job_id")
        elif kind == "result_linked":
            # job_id here is Toryo's ID. result_id is the local worker ID.
            job_id = event.get("result_id")
        elif kind == "document_created":
            job_id = event.get("operation_id")
        else:
            job_id = event.get("job_id")
        if not isinstance(job_id, str) or not job_id:
            continue
        job = jobs[thread, job_id]
        if kind == "worker_status" and event.get("model"):
            job.model = label(event["model"], MODELS)
        elif kind == "result_linked":
            job.artifacts.add("linked")
        elif kind == "document_created":
            if isinstance(event.get("documents"), list) and event["documents"]:
                job.artifacts.add("published")
        elif kind == "progress":
            if report.get("kind") == "outcome":
                job.reported = label(report.get("outcome"), REPORTS)
                evidence = report.get("evidence")
                if isinstance(evidence, list) and any(obj(e).get("kind") == "artifact" for e in evidence):
                    job.artifacts.add("reported")
            elif report.get("kind") == "file_edits":
                if isinstance(report.get("paths"), list) and report["paths"]:
                    job.artifacts.add("edits")
            elif report.get("kind") == "integration":
                outcome = obj(report.get("event")).get("outcome")
                if isinstance(outcome, str) and outcome in RECEIPTS:
                    job.integration = RECEIPTS[outcome]
    return jobs


@dataclass
class Group:
    duration: list = field(default_factory=list)
    status: Counter = field(default_factory=Counter)
    reported: Counter = field(default_factory=Counter)
    artifacts: Counter = field(default_factory=Counter)
    integration: Counter = field(default_factory=Counter)


def groups(db):
    jobs = history(db)
    result = defaultdict(Group)
    for thread, job_id, spec, remote, status, duration in db.execute("""
        SELECT thread_id, id, spec, remote, outcome, completed_duration_ms
        FROM worker_jobs WHERE outcome IS NOT NULL
    """):
        job = jobs[thread, job_id]
        spec, remote = record(spec), record(remote)
        model = obj(remote.get("input")).get("model") or job.model or spec.get("model")
        group = result[label(model, MODELS), label(spec.get("role"), ROLES)]
        group.status[label(status, STATUSES)] += 1
        if number(duration) is not None:
            group.duration.append(duration)

        # Never infer a report from completion, a link, or a successful integration.
        reported = remote.get("reported_outcome")
        if reported is None:
            reported = job.reported or "unreported"
        group.reported[label(reported, REPORTS)] += 1

        integration = obj(remote.get("integration"))
        state = integration.get("status", job.integration)
        if state == "stopped" and integration.get("needs_rebase") is True:
            state = "needs_rebase"
        group.integration[label(state, INTEGRATIONS)] += 1

        if remote.get("has_saved_worker_output") is True:
            job.artifacts.add("saved")
        git = obj(integration.get("result")) or obj(remote.get("git_result"))
        if git.get("commit"):
            job.artifacts.add("git")
        if isinstance(git.get("changed_paths"), list) and git["changed_paths"]:
            job.artifacts.add("changed")
        group.artifacts.update(job.artifacts)
    return result


def counts(counter):
    return ",".join(f"{name}={count}" for name, count in sorted(counter.items())) or "-"


def main():
    parser = ReportParser(prog="worker-outcome-report.py", description=__doc__)
    parser.add_argument("snapshot", type=Path, help="Standalone database file without a WAL or journal")
    args = parser.parse_args()
    try:
        path = args.snapshot.resolve(strict=True)
        if not path.is_file() or any(Path(str(path) + suffix).exists() for suffix in ("-wal", "-journal")):
            fail("Expected a standalone SQLite snapshot.")
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)) as db:
            db.execute("PRAGMA trusted_schema=OFF")
            db.execute("PRAGMA query_only=ON")
            db.execute("PRAGMA temp_store=MEMORY")
            rows = groups(db)
    except (OSError, ValueError, RuntimeError, sqlite3.Error):
        fail("Cannot read worker snapshot.")
    if not rows:
        fail("No finished workers found.")
    print("model role jobs duration_count median_ms p95_ms max_ms status reported artifacts integration")
    for (model, role), group in sorted(rows.items()):
        print(model, role, sum(group.status.values()), *summary(group.duration),
              counts(group.status), counts(group.reported),
              counts(group.artifacts), counts(group.integration))


if __name__ == "__main__":
    main()
