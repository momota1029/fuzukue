#!/usr/bin/env python3
"""Compare finished worker jobs by final model and role, one JSON row per group.

Dates use the originating turn's start time (local time unless an offset is
given). Jobs with no timestamp are excluded when a time bound is specified.
Report, job and integration counts describe separate outcomes. Duration is
the median of recorded completed_duration_ms values. Sent counts server
dispatches, not worker reads. Only aggregates and allowlisted labels leave
the read-only database connection.
"""
import argparse
from collections import Counter, defaultdict
from contextlib import closing
from datetime import datetime
import json
from pathlib import Path
import re
import sqlite3
from statistics import median

MODEL = re.compile(r"gpt-[0-9]{1,2}(?:\.[0-9]{1,2})?-(?:astra|sol|terra|luna|mini|codex)")
DEFAULT_DB = Path.home() / ".fuzukue-dev/server/conversations.sqlite3"

# The draft spec.model and queued status can both contain a suggestion.
# Match only the terminal status. Rank reports independently so duplicate
# progress events and multiple follow-ups never multiply the job count.
QUERY = """
WITH jobs AS (
    SELECT w.id, w.thread_id, w.origin, w.outcome, w.completed_duration_ms,
           CASE WHEN json_valid(w.spec) THEN json_extract(w.spec, '$.role') END AS role,
           CASE WHEN json_valid(w.remote) THEN json_extract(w.remote, '$.integration.status') END AS integration
    FROM worker_jobs w LEFT JOIN turns t ON t.thread_id=w.thread_id AND t.cursor=w.origin
    WHERE w.outcome IS NOT NULL
      AND (:since IS NULL OR t.started_at_ms >= :since)
      AND (:until IS NULL OR t.started_at_ms < :until)
), records AS (
    SELECT thread_id, cursor,
           json_extract(body, '$.type') AS kind,
           json_extract(body, '$.status') AS status,
           json_extract(body, '$.model') AS model,
           json_extract(body, '$.worker_report.outcome') AS report,
           CASE json_extract(body, '$.type')
             WHEN 'worker_status' THEN json_extract(body, '$.job_id')
             WHEN 'progress' THEN json_extract(body, '$.worker_report.job_id')
           END AS job_id
    FROM events
    WHERE CASE WHEN json_valid(body) THEN
        json_extract(body, '$.type')='worker_status' OR
        (json_extract(body, '$.type')='progress' AND json_extract(body, '$.worker_report.kind')='outcome')
    END
), latest AS (
    SELECT j.id, r.kind, r.model, r.report,
           row_number() OVER (PARTITION BY j.id, r.kind ORDER BY r.cursor DESC) AS seq
    FROM records r JOIN jobs j ON j.id=r.job_id AND j.thread_id=r.thread_id
    WHERE r.cursor >= j.origin AND (r.kind='progress' OR r.status=j.outcome)
), messages AS (
    SELECT job_id, sum(sent=1) AS sent, sum(sent=0) AS unsent
    FROM worker_messages GROUP BY job_id
)
SELECT s.model, j.role, r.report, j.outcome, j.integration, j.completed_duration_ms,
       coalesce(m.sent,0), coalesce(m.unsent,0)
FROM jobs j
LEFT JOIN latest s ON s.id=j.id AND s.kind='worker_status' AND s.seq=1
LEFT JOIN latest r ON r.id=j.id AND r.kind='progress' AND r.seq=1
LEFT JOIN messages m ON m.job_id=j.id
"""


def report(path, since=None, until=None):
    groups = defaultdict(lambda: dict(jobs=0, report=Counter(), job=Counter(), integration=Counter(),
                                      durations=[], sent=0, unsent=0))
    uri = path.expanduser().resolve().as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        db.execute("PRAGMA query_only=ON")
        db.execute("PRAGMA trusted_schema=OFF")
        for model, role, result, status, integration, duration, sent, unsent in db.execute(
            QUERY, dict(since=since, until=until)
        ):
            if not isinstance(model, str) or not MODEL.fullmatch(model):
                model = "unknown"
            role = role if role in ("light", "heavy", "bulk") else "unknown"
            group = groups[model, role]
            group["jobs"] += 1
            for field, label, allowed in [
                ("report", result, ("succeeded", "no_change", "failed", "blocked", "cancelled", "unreported")),
                ("job", status, ("completed", "failed", "cancelled", "interrupted")),
                ("integration", integration, ("integrated", "stopped", "pending")),
            ]:
                group[field][label if label in allowed else "missing" if label is None else "unknown"] += 1
            if type(duration) is int and duration >= 0:
                group["durations"].append(duration)
            group["sent"] += sent
            group["unsent"] += unsent
    for (model, role), group in sorted(groups.items()):
        samples = group.pop("durations")
        yield dict(model=model, role=role, **group, duration_samples=len(samples),
                   median_duration_ms=median(samples) if samples else None)


def timestamp(value):
    return round(datetime.fromisoformat(value.replace("Z", "+00:00")).timestamp() * 1000)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        self.exit(2, "Invalid arguments. See --help.\n")


if __name__ == "__main__":
    parser = Parser(description=__doc__)
    parser.add_argument("--db", type=Path, default=DEFAULT_DB)
    parser.add_argument("--since", type=timestamp, help="Inclusive ISO date or timestamp")
    parser.add_argument("--until", type=timestamp, help="Exclusive ISO date or timestamp")
    try:
        args = parser.parse_args()
        if args.since is not None and args.until is not None and args.since >= args.until:
            parser.error("invalid interval")
        for row in report(args.db, args.since, args.until):
            print(json.dumps(row, sort_keys=True))
    except (sqlite3.Error, OSError, ValueError, OverflowError, RuntimeError):
        parser.exit(1, "Cannot read worker history. Check the database and schema.\n")
