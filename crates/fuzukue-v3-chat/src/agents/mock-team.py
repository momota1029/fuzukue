#!/usr/bin/env python3
"""Deterministic autonomous-turn protocol fixture, no external requests."""
import json
import os
import subprocess
import sys
from pathlib import Path

args = sys.argv[1:]
if args == ["exec", "--help"]:
    print("--json\n--output-last-message\n--no-subagents")
    sys.exit()


def opt(name):
    return args[args.index(name) + 1]


def log(message):
    with Path(__file__).with_name("log").open("a") as out:
        print(message, file=out)


assert not {"OPENROUTER_API_KEY", "ANTHROPIC_API_KEY"} & os.environ.keys()
code = Path("answer.py")
if args[0] == "sandbox":
    argv = args[args.index("--") + 1:]
    assert Path(argv[0]).is_absolute() and "unittest" in argv
    log("test " + code.read_text().strip())
    sys.exit(subprocess.run(argv).returncode)

assert "--json" in args and not any("mcp_servers" in a for a in args)
packet = json.loads(sys.stdin.read().splitlines()[-1])
model = opt("--model")
if opt("--sandbox") == "read-only":
    assert not code.exists() and "features.shell_tool=false" in args
    phase = packet["stage"]["phase"]
    log(phase + " " + model)
    data = json.loads(packet["input"]["message"])
    if phase == "survey":
        assert model == "processor" and data["team_context"] == "prior preference"
        assert "answer.py" in data["paths"] and "test_answer.py" not in data["paths"]
        if data["goal"] == "escape":
            result = dict(read=["../answer.py"], report="")
        elif not data["files"]:
            result = dict(read=["answer.py"], report="")
        else:
            assert data["files"]["answer.py"] == "answer = 0\n"
            result = dict(read=[], report="initial value is zero")
    elif phase == "dispatch" and data["request"]["message"] == "solo":
        assert model == "processor" and data["request"]["survey"]["inspected"] == ["answer.py"]
        result = dict(reply="solo", tasks=[dict(task="impl", choice=0, paths=["answer.py"])])
    elif phase == "dispatch":
        assert model == "planner" and data["request"]["survey"]["report"] == "initial value is zero"
        result = dict(reply="split by file", tasks=[
            dict(task="impl", choice=0, paths=["answer.py"]),
            dict(task="note", choice=1, paths=["other"]),
        ])
    elif phase == "consult" and data["goal"] == "solo":
        result = dict(to=0, question="")
    elif phase == "consult":
        assert model == "processor" and len(data["reports"]) == 2
        assert "other" in data["pending_git_changes"]
        if data["goal"] == "peer":
            assert data["peers"] == [dict(id=2, model="helper", report="shared result")]
        else:
            assert not data["peers"]
        result = dict(to=2 if data["goal"] in ("peer", "not-authorized") else 1,
                      question="Which value does the note require?")
    elif phase == "respond" and data.get("request", {}).get("message") == "solo":
        assert model == "processor" and "consultation" not in data
        assert "Git の差分検査に合格" in str(data["worker_reports"])
        result = dict(reply="solo done")
    elif phase == "respond" and "worker_reports" in data:
        assert model == "planner" and data["consultation"]["answer"] == "Use exactly 42."
        assert "検査合格" in str(data["worker_reports"]) and "承認" in str(data["worker_reports"])
        result = dict(reply="answer and note aligned")
    elif phase == "respond":
        assert model == "helper" and data["consultation"]["question"] == "Which value does the note require?"
        if data["consultation"]["to"] == 2:
            assert data["peer_report"] == "shared result"
            assert not any(k in data for k in ("goal", "workers", "reports", "team_context", "survey"))
        result = dict(reply="Use exactly 42.")
    elif phase == "rework":
        assert model == "processor" and data["consultation"]["answer"] == "Use exactly 42."
        result = dict(task="align the answer")
    else:
        assert phase == "review" and model == "inspector"
        assert "+answer = 42" in data["diff"]
        result = dict(approved=True, findings="")
    response = json.dumps(result)
else:
    assert opt("--sandbox") == "workspace-write" and "--add-dir" not in args
    assert "sandbox_workspace_write.network_access=false" in args
    data = json.loads(packet["message"])
    task = data["assignment"]
    log(task + " " + model)
    assert data["survey"]["inspected"] == ["answer.py"] and data["team_context"] == "prior preference"
    if task == "impl":
        code.write_text("answer = 2\n")
    elif task == "note":
        Path("other").write_text("value: 42\n")
    else:
        assert task == "相談後の再作業"
        assert data["issue"] == "align the answer" and data["consultation"]["answer"] == "Use exactly 42."
        assert code.read_text() == "answer = 2\n" and Path("other").read_text() == "value: 42\n"
        code.write_text("answer = 42\n")
    response = "done"
Path(opt("--output-last-message")).write_text(response)
print(json.dumps(dict(type="turn.completed", usage=dict(input_tokens=7, output_tokens=3))))
