"""Run the autonomous desktop workflow with a local scripted model."""
from contextlib import contextmanager
import json
from pathlib import Path
import runpy
import subprocess as sp
import sys
import tempfile

office = runpy.run_path(str(Path(__file__).with_name("test-v3-office.py")))
agents = runpy.run_path(str(Path(__file__).with_name("test-v3-agents.py")))
v3 = office["v3"]
REPO = agents["REPO"]


def model(cli):
    cli.write_text(r'''#!/usr/bin/env python3
import json, sys
from pathlib import Path
args = sys.argv[1:]
if args == ["exec", "--help"]:
    print("--json\n--output-last-message\n--no-subagents")
    sys.exit()
if args[0] == "app-server":
    for line in sys.stdin:
        call = json.loads(line)
        if call["method"] == "initialized":
            continue
        if call["method"] == "initialize":
            result = {}
        else:
            assert call["method"] == "account/rateLimits/read"
            assert call["params"] == dict(excludeResetCreditDetails=True)
            used = int(Path(__file__).with_name("limit").read_text())
            if used < 0:
                sys.exit(1)
            result = dict(ordinaryUsageAllowed=used < 100,
                          rateLimits=dict(primary=dict(usedPercent=used, resetsAt=2100000000)))
        print(json.dumps(dict(id=call["id"],result=result)), flush=True)
    sys.exit()
def arg(key):
    return args[args.index(key)+1]
msg = json.loads(sys.stdin.read().splitlines()[-1])
if arg("--sandbox") == "read-only":
    stage = msg["stage"]["phase"]
    data = json.loads(msg["input"]["message"])
    if stage == "survey":
        goal = data["goal"]
        if "absent" in goal:
            assert not data["team_context"]
        else:
            assert "prefer examples" in data["team_context"]
        if "skill" in goal:
            assert "境界条件" in data["team_context"]
        if "cheap" in goal:
            assert arg("--model") == "small"
        if not data["files"]:
            result = dict(read=["answer.py"], report="")
        else:
            result = dict(read=[], report=data["files"]["answer.py"].strip())
    elif stage == "dispatch":
        request = data["request"]
        goal = request["message"]
        assert request["autonomous"]
        if "choose" in goal and "続けて" not in goal:
            result = dict(reply="[decision] どの値を使う？", tasks=[])
        else:
            if "続けて" in goal:
                assert "42" in goal and goal.startswith("[answer.py]")
                assert "choose" in str(request["history"])
            if "continue" in goal:
                assert request["survey"]["report"] == "answer = 42"
            result = dict(reply="計画",tasks=[dict(task="change",choice=0,paths=["answer.py"])])
    elif stage == "consult":
        if "with-peer" in data["goal"]:
            assert any("public report" in p["report"] for p in data["peers"])
            assert "PRIVATE" not in str(data["peers"])
            result = dict(to=1,question="Which value?")
        else:
            if "private" in data["goal"]:
                assert not data["peers"]
            result = dict(to=0,question="")
    elif stage == "respond" and "peer_report" in data:
        assert "goal" not in data and "team_context" not in data
        result = dict(reply="Use 42.")
    elif stage == "rework":
        assert data["consultation"]["answer"] == "Use 42."
        result = dict(task="")
    else:
        assert stage == "respond" and "worker_reports" in data
        result = dict(reply="complete")
    response = json.dumps(result)
else:
    assert arg("--sandbox") == "workspace-write"
    p = Path("answer.py")
    value = int(p.read_text().split()[-1])
    p.write_text(f"answer = {value+1}\n")
    response = "public report"
Path(arg("--output-last-message")).write_text(response)
print(json.dumps(dict(type="turn.completed", usage=dict(input_tokens=7, output_tokens=3))))
''')


def task(key, text, *, file="", share=False, after=()):
    return dict(id=key, message="[answer.py] " + text, file=file,
                permission="auto", workspaces=[REPO], after=after,
                agents=dict(model="processor", workers=1, autonomous=True,
                            cooperate=share, candidates=["small"]))


def expect(board, key, status):
    def ready():
        nonlocal current
        current = next(j for j in board()["jobs"] if j["id"] == key)
        if current["status"] == "attention" and status != "attention":
            raise AssertionError(current)
        return current["status"] == status
    current = None
    try:
        office["wait"](ready, key)
    except AssertionError:
        print("Latest job:", current)
        raise
    return current


def test(binary):
    with tempfile.TemporaryDirectory() as folder:
        d = Path(folder)
        root, home = d / "projects", d / "home"
        root.mkdir()
        cli = agents["fixture"](d, root)
        model(cli)
        repo = root / "example"
        code = repo / "answer.py"
        parent = sp.check_output(["git", "rev-parse", "HEAD"], cwd=repo)

        @contextmanager
        def launch():
            keys = {}
            with (v3["server"](binary, root, home, desktop=keys, codex=cli) as addr,
                  v3["client"](addr) as api):
                yield office["office"](api, keys), api

        with launch() as (board, api):
            board("remember", workspace=REPO, skill=False, text="prefer examples")
            board("budget", budget=dict(tokens=0, hours=24, parallel=2))
            board("enqueue", jobs=[task("first", "test PRIVATE", share=True)])
            first = expect(board, "first", "done")
            assert first["can_integrate"] and first["activity"] and first["branch"].startswith("fuzukue/team-")
            assert code.read_text() == "answer = 41\n"
            api("ask", "error", file=first["file"], message="not queued", id="no",
                permission="auto", agents=task("no","no")["agents"], commands=dict(workspaces=[REPO]))
            board("enqueue", jobs=[task("second", "test with-peer", share=True)])
            second = expect(board, "second", "done")
            assert first["branch"] != second["branch"]
            assert any("Use 42" in line for line in second["activity"]), second
            state = board()["team"]
            assert state["used"] > 0 and "完了 2" in state["report"], state
            [suggestion] = state["suggestions"]
            assert suggestion["count"] == 2 and "境界条件" in suggestion["text"]
            board("remember", workspace=REPO, text=suggestion["text"], skill=True)
            assert not board()["team"]["suggestions"]
            saved = board()["team"]["used"]
        with launch() as (board, api):
            assert board()["team"]["used"] == saved and len(board()["team"]["notes"]) == 2
            board("enqueue", jobs=[task("next", "continue skill private", file=first["file"])])
            latest = expect(board, "next", "done")
            assert latest["branch"] == first["branch"] and latest["can_integrate"]
            board("integrate", id="first", turn=first["turn"], fails=True)
            assert code.read_text() == "answer = 41\n"
            code.write_text("owner change\n")
            board("integrate", id="next", turn=latest["turn"], fails=True)
            assert code.read_text() == "owner change\n"
            code.write_text("answer = 41\n")
            result = board("integrate", id="next", turn=latest["turn"])
            assert result["notice"] and code.read_text() == "answer = 43\n", result
            assert sp.check_output(["git", "rev-parse", "HEAD"], cwd=repo) == parent
            assert not sp.check_output(["git", "diff", "--cached"], cwd=repo)
            board("integrate", id="next", turn=latest["turn"], fails=True)
            print("team: memory, approved skill, peer exchange, topic continuity and checked import passed")
            board("enqueue", jobs=[task("a","choose"), task("b","choose"),
                                   task("follows","next",after=["a","b"])])
            waiting = [expect(board, key, "attention") for key in ("a","b")]
            assert all(job["needs_input"] for job in waiting)
            replies = [dict(id=job["id"], turn=job["turn"], message="42") for job in waiting]
            board("answers", answers=[replies[0],dict(replies[1], turn="stale")], fails=True)
            assert expect(board,"a","attention")["turn"] == replies[0]["turn"]
            assert expect(board,"follows","blocked")
            board("answers", answers=replies)
            board("answers", answers=replies, fails=True)
            expect(board,"follows","done")
            assert all(expect(board,k,"done")["paths"] == ["answer.py"] for k in ("a","b"))
            assert code.read_text() == "answer = 43\n"
            usage = board()["team"]["used"]
            board("budget",budget=dict(tokens=usage, hours=24, parallel=2))
            board("enqueue",jobs=[task("low", "cheap")])
            blocked = expect(board,"low","blocked")
            assert "予算" in blocked["detail"]
        with launch() as (board, api):
            assert expect(board,"low","blocked")["turn"] == ""
            board("budget",budget=dict(tokens=usage+1, hours=24, parallel=2))
            cheap = expect(board,"low","done")
            assert cheap["workers"][0]["model"] == "small", cheap
            board("budget",budget=dict(tokens=0, hours=24, parallel=2))
            for note in board()["team"]["notes"]:
                board("forget",id=note["id"])
            board("enqueue",jobs=[task("forgotten","absent private")])
            expect(board,"forgotten","done")
            assert not board()["team"]["notes"]
            print("team: batch decisions, scope, dependency resume, budget, model selection and forgetting passed")
            assert not board()["team"]["codex"]["enabled"]
            (d / "limit").write_text("100")
            board("codex_limits",enabled=True)
            def limits():
                return board()["team"]["codex"]
            office["wait"](lambda:limits()["blocked"],"stop when no Codex allowance remains")
            assert limits()["remaining"] == 0
            board("enqueue",jobs=[task("wait","cheap absent")])
            assert "Codex" in expect(board,"wait","blocked")["detail"]
            (d / "limit").write_text("-1")
            board("codex_limits",enabled=True)
            office["wait"](lambda:limits()["unavailable"],"a failed read preserves an existing stop")
            assert limits()["blocked"] and expect(board,"wait","blocked")
            (d / "limit").write_text("80")
            board("codex_limits",enabled=True)
            assert expect(board,"wait","done")["workers"][0]["model"] == "small"
            assert limits()["remaining"] == 20 and not limits()["blocked"]
            board("codex_limits",enabled=False)
            assert not limits()["enabled"]
            print("team: opt-in Codex quota, explicit recovery and low-allowance routing passed")


if __name__ == "__main__":
    test(sys.argv[1])
