"""Offline front desk, parallel Git jobs, cancellation and turn boundaries."""
import json
import os
from pathlib import Path
import runpy
import subprocess as sp
import sys
import tempfile
import time
from unittest.mock import patch

v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
ROOM = ":dialogue"
REPO = "原稿/example"


def fixture(d, root):
    repo = root / "example"
    repo.mkdir(parents=True, exist_ok=True)
    (repo / "answer.py").write_text("answer = 41\n")
    for args in (["init", "-q"], ["add", "answer.py"],
                 ["-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                  "-c", "commit.gpgSign=false", "commit", "-qm", "start"]):
        sp.run(["git", *args], cwd=repo, check=True)
    fake = d / "codex"
    fake.write_text(r'''#!/usr/bin/env python3
from pathlib import Path
import json, os, sys, time
args = sys.argv
if args[1:] == ["exec", "--help"]:
    print("--no-subagents")
    sys.exit()
if args[1] == "app-server":
    sys.exit()
assert "OPENROUTER_API_KEY" not in os.environ
d = Path(__file__).parent
def option(name):
    return args[args.index(name)+1]
def emit(**obj):
    print(json.dumps(obj))
model = option("--model") if "--model" in args else ""
prompt = sys.stdin.read()
if Path(__file__).name == "claude":
    assert option("--tools") == "" and "--restricted" in args
    if "isolated Git checkout using" in prompt:
        assert model == "haiku"
        result = json.dumps(dict(reply="仕様を README に追記したよ。", edits=[
            dict(path="README.md", before="", after="The answer is 42.")]))
    elif "worker_reports" in prompt:
        assert "やさしく" in prompt and ("結果" in prompt or "外部だけ" in prompt)
        result = "計算と説明をそろえたよ。検査結果も確認できたよ。"
    elif "front desk" in prompt:
        assert model == "sonnet" and "やさしく" in prompt
        data = json.loads(prompt.splitlines()[-1])
        message = data["request"]["message"]
        if message == "外部だけ":
            assert data["models"] == ["claude:haiku"]
            answer = dict(reply="説明をそろえるよ。", tasks=[dict(task="README の追記", choice=0)])
        elif message == "相談":
            answer = dict(reply="一緒に考えよう。", tasks=[])
        elif not data["git"]:
            answer = dict(reply="計算を確認するよ。", tasks=[dict(task="計算", choice=0)])
        else:
            answer = dict(reply="計算と説明を分担して進めるよ。", tasks=[
                dict(task="計算の修正と検査", choice=0), dict(task="README の追記", choice=1)])
        result = json.dumps(answer)
    else:
        result = "Claude からの回答"
    emit(is_error=False, result=result, usage=dict(input_tokens=11, output_tokens=2))
    sys.exit()
if "read-only" in args:
    packet = json.loads(prompt.splitlines()[-1])
    phase = packet["stage"]["phase"]
    if phase == "dispatch":
        payload = json.loads(packet["input"]["message"])
        msg = payload["request"]["message"]
        if msg == "不正な選択":
            emit(reply="", tasks=[dict(task="bad",choice=12)])
        elif msg == "競合":
            emit(reply="", tasks=[dict(task="A", choice=0),dict(task="B", choice=0)])
        else:
            emit(reply="応対役の回答", tasks=[])
    elif phase == "respond":
        assert model == "worker"
        emit(reply="計算の結果は 42")
    else:
        assert model == "override" and 'model_reasoning_effort="high"' in args
        emit(reply="Codex", tasks=[])
    sys.exit()
assert "workspace-write" in args and "--no-subagents" in args
assert "sandbox_workspace_write.network_access=false" in args
assert "--add-dir" not in args and not any("mcp_servers" in arg for arg in args)
assert Path.cwd() == Path(option("--cd")) and Path.cwd().name.startswith("fuzukue-job-")
assert model in ("worker", "gpt-5.4")
packet = json.loads(prompt.splitlines()[-1])
msg = packet["message"]
name = json.loads(msg)["assignment"] if msg.startswith("{") else msg
assert Path("answer.py").read_text() == "answer = 41\n"
Path("answer.py").write_text("answer = 42\n" if name != "B" else "answer = 43\n")
(d / ("started-" + name)).touch()
if name in ("A", "B"):
    for _ in range(200):
        if (d/"started-A").exists() and (d/"started-B").exists():
            break
        time.sleep(.025)
    else:
        sys.exit(3)
if name in ("待機", "別の実装を検証中"):
    time.sleep(30 if name == "待機" else 90)
Path(option("--output-last-message")).write_text("検査結果は 42 だよ。")
emit(type="turn.completed",usage=dict(input_tokens=20,output_tokens=5))
''')
    fake.chmod(0o700)
    (d / "claude").symlink_to(fake)
    return fake


def bind(api, keys, file=ROOM):
    key = next(iter(keys.values()))
    api("develop", "thread", file=file, key=key, previous=None, workspaces=[REPO])
    return dict(file=file, commands=dict(workspaces=[REPO]), permission="auto",
                desktop=dict(key=key, peers=[]))


def test(server):
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        root, state = d / "documents", d / "home"
        fake = fixture(d, root)
        repo = root / "example"
        keys = {}
        with patch.dict(os.environ, FUZUKUE_SERVER_CODEX=str(d / "missing"),
                        FUZUKUE_SERVER_CLAUDE=str(d / "missing"), OPENROUTER_API_KEY=""):
            def check():
                return sp.check_output([server, "--check-agents"]).strip()
            assert check() == b"missing"
            os.environ["OPENROUTER_API_KEY"] = "fixture-only"
            assert check() == b"local"
            del os.environ["OPENROUTER_API_KEY"]
            os.environ["FUZUKUE_SERVER_CLAUDE"] = str(d / "claude")
            assert check() == b"local"
            assert sp.check_output([server, "--check-codex"]).strip() == b"missing"
            with (v3["server"](server, root, d / "external", desktop=keys, agents=True) as addr,
                  v3["client"](addr) as api):
                assert api("list", "files")["agents"]
                api("ask", "accepted", file=ROOM, message="質問", id="external",
                    agents=dict(model="claude:sonnet"))
                turn = v3["until_complete"](api, "external", ROOM)["chat"][-1]
                assert turn["reply"] == "Claude からの回答", turn
                api("ask", "accepted", **bind(api, keys), message="外部だけ", id="filtered",
                    agents=dict(front="claude:sonnet", guidance="やさしく", workers=2,
                                candidates=["openrouter:missing/model", "claude:haiku"]))
                turn = v3["until_complete"](api, "filtered", ROOM)["chat"][-1]
                assert turn["phase"] == "done" and turn["tasks"][0]["model"] == "claude:haiku", turn
                assert (repo / "README.md").read_text() == "The answer is 42."
                (repo / "README.md").unlink()
            keys.clear()
        with (patch.dict(os.environ, FUZUKUE_SERVER_CLAUDE=str(d / "claude"),
                         OPENROUTER_API_KEY="fixture-only", FUZUKUE_AGENT_SLOTS="2"),
              v3["server"](server, root, state, desktop=keys, codex=fake) as addr,
              v3["client"](addr) as api):
            def ask(msg, settings, **kwargs):
                args = dict(file=ROOM, message=msg, id=msg, agents=settings)
                args.update(kwargs)
                api("ask", "accepted", **args)
                return v3["until_complete"](api, msg, args["file"])["chat"][-1]

            assert api("list", "files")["agents"]
            auth = bind(api, keys)
            simple = dict(model="worker", workers=1)
            front = dict(front="claude:sonnet", front_effort="medium", model="worker",
                         guidance="やさしく、必要な作業まで進める")
            for invalid in [dict(workers=5), dict(model="claude:--bad"), dict(front_effort="high"),
                            dict(candidates=["x"]), dict(guidance="bad"), dict(front="openrouter:other")]:
                api("ask", "error", message="bad", id="bad", agents=invalid, **auth)
            api("ask", "error", message="bad", id="bad", file=ROOM, agents=simple)
            api("ask", "error", message="bad", id="bad", agents=simple, **dict(auth, desktop=None))
            direct = ask("相談", front)
            assert direct["reply"] == "一緒に考えよう。" and direct["tasks"] == [], direct
            assert direct["input_tokens"] == 11
            api("ask", "error", file=ROOM, message="相談", id="相談", agents=dict(model="other"))
            reply = ask("見直して", front)
            assert "計算と説明" in reply["reply"] and reply["tasks"][0]["model"] == "worker", reply
            assert ask("指定", dict(model="override", effort="high"))["reply"] == "Codex"
            assert ask("質問", dict(model="claude:sonnet"))["reply"] == "Claude からの回答"
            assert ask("応対", dict(front="codex-front"))["reply"] == "応対役の回答"
            for msg, hint in [("不正な選択", "候補"), ("競合", "競合")]:
                turn = ask(msg, dict(model="worker", workers=2), **auth)
                assert turn["phase"] == "failed" and hint in turn["reply"], turn
                assert (repo / "answer.py").read_text() == "answer = 41\n"
            api("ask", "accepted", message="待機", id="wait", agents=simple, **auth)
            for _ in range(200):
                if (d / "started-待機").exists():
                    break
                time.sleep(.05)
            assert (d / "started-待機").exists()
            second = api("create_thread", "thread")["thread"]["key"]
            assert ask("相談", front, file=second)["phase"] == "done"
            running = [t["key"] for t in api("list", "files")["threads"] if t.get("running")]
            assert running == [ROOM]
            api("cancel_turn", "accepted", file=ROOM, id="wait", app_id="")
            assert v3["until_complete"](api, "wait", ROOM)["chat"][-1]["stopped"]
            assert (repo / "answer.py").read_text() == "answer = 41\n"
            team = dict(front, workers=3, candidates=["claude:haiku"])
            turn = ask("計算と説明を直して", team, **auth)
            assert turn["phase"] == "done" and "未ステージ" in turn["reply"], turn
            assert [task["model"] for task in turn["tasks"]] == ["worker", "claude:haiku"]
            assert turn["input_tokens"] == 53 and turn["output_tokens"] == 11, turn
            assert (repo / "answer.py").read_text() == "answer = 42\n"
            assert (repo / "README.md").read_text() == "The answer is 42."
            sp.run(["git", "diff", "--cached", "--exit-code"], cwd=repo, check=True)
            assert ask("変更あり", simple, **auth)["phase"] == "failed"
        with (v3["server"](server, root, state, codex=fake) as addr, v3["client"](addr) as api):
            turns = api("sync", "snapshot", file=ROOM)["chat"]
            assert turns[-2] == turn
            assert "fixture-only" not in json.dumps(turns)
        print("agents: front desk, direct reply, delegation, credentials, overlap, cancel, routing, merge and usage passed")


if __name__ == "__main__":
    test(sys.argv[1])
