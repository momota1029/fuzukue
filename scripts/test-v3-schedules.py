"""Local-only desktop schedule RPC test, using a private fake Claude CLI."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
from unittest.mock import patch


office = runpy.run_path(str(Path(__file__).with_name("test-v3-office.py")))
v3 = office["v3"]
job = office["job"]
wait = office["wait"]


def test(server):
    with tempfile.TemporaryDirectory() as folder:
        directory = Path(folder)
        root, home = directory / "root", directory / "home"
        root.mkdir()
        cli = office["fixture"](directory)

        @contextmanager
        def launch():
            keys = {}
            with (patch.dict(os.environ, FUZUKUE_SERVER_CLAUDE=str(cli),
                             FUZUKUE_SERVER_CODEX=str(directory / "missing"),
                             OPENROUTER_API_KEY=""),
                  v3["server"](server, root, home, desktop=keys, agents=True) as address,
                  v3["client"](address) as api):
                yield api, office["office"](api, keys)

        def done(board, id):
            return any(j["id"] == id and j["status"] == "done" for j in board["jobs"])

        event = dict(id="template", trigger=dict(kind="after", id="gate"), limit=1)
        timer = dict(id="daily", trigger=dict(kind="daily", hour=8, minute=30), limit=2)
        with launch() as (api, board):
            board("enqueue", jobs=[job("template", "review", held=True),
                                   job("daily", "summary", held=True),
                                   job("gate", held=True)])
            api("office", "error", key="", action=dict(kind="schedule", **event))
            board("schedule", **(event | dict(limit=2)), fails=True)
            board("schedule", **(event | dict(id="gate")), fails=True)
            board("schedule", id="daily", trigger=dict(kind="changed", path="src"),
                  limit=2, fails=True)
            board("enqueue", jobs=[job("scheduled/reserved")], fails=True)
            assert not board()["schedules"]
            board("schedule", **event)
            token=board()["schedules"][0]["generation"]
            board("schedule_control", generation="stale",control="delete",fails=True)
            board("schedule_control", generation=token, control="pause")
            board("schedule", **event)
            board("change", id="gate", change="resume")
            wait(lambda: done(board(), "gate"), "gate completion")
            [rule] = board()["schedules"]
            assert rule["paused"] and rule["issued"] == 0

        with launch() as (_, board):
            assert board()["schedules"][0]["paused"]
            board("schedule_control", generation=token, control="resume")
            wait(lambda: done((b := board()), b["schedules"][0]["last_job"]),
                 "dependency should fire once")
            [rule] = board("schedule", **event)["schedules"]
            assert rule["issued"] == rule["limit"] == 1
            jobs = {j["id"]: j for j in board()["jobs"]}
            assert jobs["template"]["status"] == "held"
            copy = jobs[rule["last_job"]]
            assert copy["file"] == jobs["template"]["file"] and copy["after"] == ["gate"]
            board("schedule_control", generation=token, control="resume", fails=True)
            board("schedule", **timer)

        # Simulate a long shutdown without waiting overnight. Change the
        # persisted deadline only in this stopped, isolated fixture.
        state = home / "office.json"
        data = json.loads(state.read_text())
        data["schedules"][1]["state"]["next_at"] = 1
        state.write_text(json.dumps(data))
        with launch() as (_, board):
            wait(lambda: done((b := board()), b["schedules"][1]["last_job"]),
                 "overdue schedule should wake on startup")
            event_rule, timer_rule = board()["schedules"]
            assert event_rule["issued"] == timer_rule["issued"] == 1
            assert timer_rule["next_at"] > 1
            for rule in (event_rule, timer_rule):
                board("schedule_control", generation=rule["generation"], control="delete")
            assert not board()["schedules"]
        assert (directory / "calls").read_text().splitlines() == ["gate", "review", "summary"]
        print("office schedules: owner, pause, dependencies, replay, restart and overdue timer passed")


if __name__ == "__main__":
    test(sys.argv[1])
