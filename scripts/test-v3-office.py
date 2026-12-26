"""Private work board, queue recovery and front-desk tests without paid calls."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
import time
from unittest.mock import patch

v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))


def fixture(d):
    cli = d / "claude"
    cli.write_text(r'''#!/usr/bin/env python3
import json, sys, time
from pathlib import Path
d = Path(__file__).parent
s = sys.stdin.read()
assert "--restricted" in sys.argv and sys.argv[sys.argv.index("--tools")+1] == ""
if "zero-based title index" in s:
    info = json.loads(s.splitlines()[-1])
    assert "do not share" not in s
    result = json.dumps(dict(topics=[info["titles"].index("数式"),None]))
elif "front desk" in s:
    result = json.dumps(dict(reply="[decision] どちらの記法にする？",tasks=[]))
else:
    info = json.loads(s.splitlines()[-1])
    msg = info["message"]
    with (d / "calls").open("a") as f:
        print(msg, file=f)
    if msg == "slow" or (d / "hold").exists():
        for _ in range(400):
            if (d / "go").exists():break
            time.sleep(.05)
    if msg == "fail":
        sys.exit(1)
    result = "確認結果　" + msg
print(json.dumps(dict(is_error=False,result=result,usage=dict(input_tokens=13,output_tokens=7))))
''')
    cli.chmod(0o700)
    return cli


def office(api, keys):
    key = next(iter(keys.values()))

    def request(kind="list", *, fails=False, **body):
        reply = api("office", "error" if fails else "office", key=key,
                    action=dict(kind=kind, **body))
        if not fails:
            return reply["board"]
    return request


def job(name, message=None, **kwargs):
    return dict(id=name, message=message or name, file="", permission="plan",
                agents=dict(model="claude:worker")) | kwargs


def wait(ready, why):
    end = time.monotonic() + 16
    while not ready():
        assert time.monotonic() < end, why
        time.sleep(.05)


def git_fixture(d, root):
    agents = runpy.run_path(str(Path(__file__).with_name("test-v3-agents.py")))
    fake = agents["fixture"](d, root)
    fake.write_text(r'''#!/usr/bin/env python3
import json, sys, time
from pathlib import Path
d = Path(__file__).parent
if sys.argv[1:] == ["exec", "--help"]:
    print("--no-subagents")
    sys.exit()
assert "workspace-write" in sys.argv
prompt = json.loads(sys.stdin.read().splitlines()[-1])
payload = json.loads(prompt["message"])
office = payload["office"]
[area] = office["areas"]
role = payload["assignment"].split()[-1]
(d / ("board-" + role)).write_text(json.dumps(office))
if role.startswith("concurrent") or role in ("構文解析の改善", "使い方の例を追加"):
    for _ in range(1800):
        if (d / "release").exists():
            break
        time.sleep(.05)
    else:
        sys.exit(1)
if role == "outside":
    Path("wrong-file").write_text("must never be published")
Path(sys.argv[sys.argv.index("--output-last-message")+1]).write_text("範囲を確認したよ")
print(json.dumps(dict(type="turn.completed",usage=dict(input_tokens=9,output_tokens=3))))
''')
    return fake


def scoped(name, area, role):
    return job(name, f"[{area}] {role}", agents=dict(model="worker",workers=1),
               permission="auto",workspaces=["原稿/example"])


def claims(server):
    with tempfile.TemporaryDirectory() as folder:
        d = Path(folder)
        root, home = d / "root", d / "home"
        root.mkdir()
        cli = git_fixture(d, root)
        keys = {}
        with (v3["server"](server,root,home,desktop=keys,codex=cli) as addr,
              v3["client"](addr) as api):
            board=office(api,keys)
            board("enqueue",jobs=[
                scoped("a","src/core","secret-text concurrent1"),
                scoped("b","src/core/a.rs","after"),
                scoped("c","docs","concurrent2"),
            ])
            def states():
                return {j["id"]:j["status"] for j in board()["jobs"]}
            wait(lambda: (d/"board-concurrent1").exists() and (d/"board-concurrent2").exists(),
                 "independent paths run concurrently")
            assert states()=={"a":"running","b":"queued","c":"running"},states()
            notice=(d/"board-concurrent2").read_text()
            assert "src/core" in notice and "secret-text" not in notice,notice
            assert not (d/"board-after").exists()
            (d/"release").touch()
            wait(lambda:all(s=="done" for s in states().values()),"release overlapping claim")
            assert "done" in (d/"board-after").read_text()
            board("enqueue",jobs=[scoped("d","docs","outside")])
            wait(lambda:states()["d"]=="attention","out-of-area edits must stop before apply")
            assert not (root/"example/wrong-file").exists()
            assert list((home/"agent-recovery").rglob("*.patch"))
        print("office: disjoint Git jobs, overlapping claims, private bulletin and patch recovery passed")


def stop_retried_job(board, d):
    def jobs():
        return {j["id"]: j for j in board()["jobs"]}

    def calls():
        return (d / "calls").read_text().splitlines()

    gate = d / "go"
    gate.unlink(missing_ok=True)
    (d / "hold").touch()
    board("enqueue", jobs=[job("slow-a"), job("slow-b"),
                           job("after-a", after=["slow-a"]), job("after-b", after=["slow-b"])])
    wait(lambda: {"slow-a", "slow-b"}.issubset(calls()), "both workers started")
    first = jobs()
    a, b = first["slow-a"], first["slow-b"]
    assert a["status"] == b["status"] == "running"
    assert a.get("generation", 0) == b.get("generation", 0) == 0
    board("change", id="slow-a", change="cancel")
    wait(lambda: jobs()["slow-a"]["status"] == "cancelled", "first attempt stopped")
    board("change", id="slow-a", change="retry")
    wait(lambda: calls().count("slow-a") == 2, "retry started")
    retried = jobs()["slow-a"]
    assert retried["generation"] == 1 and retried["turn"] != a["turn"]

    # A delayed click from the first attempt, including a pre-generation client.
    for stale in ({"generation": 0}, {}):
        board("change", id="slow-a", change="cancel", fails=True, **stale)
    current = jobs()
    for expected in (retried, b):
        active = current[expected["id"]]
        assert active["status"] == "running" and active["turn"] == expected["turn"]
    assert current["after-a"]["status"] == current["after-b"]["status"] == "blocked"

    board("change", id="slow-a", change="cancel", generation=retried["generation"])
    wait(lambda: jobs()["slow-a"]["status"] == "cancelled", "retry stopped")
    assert jobs()["slow-b"]["status"] == "running"
    (d / "hold").unlink()
    gate.touch()
    wait(lambda: jobs()["after-b"]["status"] == "done", "independent successor completed")
    final = jobs()
    assert final["slow-b"]["turn"] == b["turn"] and final["slow-b"]["status"] == "done"
    assert final["after-a"]["status"] == "blocked" and "after-a" not in calls()
    assert calls().count("slow-a") == 2 and calls().count("slow-b") == 1


def test(server):
    with tempfile.TemporaryDirectory() as folder:
        d = Path(folder)
        root, home = d / "root", d / "home"
        root.mkdir()
        cli = fixture(d)

        @contextmanager
        def launch():
            keys = {}
            with (patch.dict(os.environ, FUZUKUE_SERVER_CLAUDE=str(cli),
                             FUZUKUE_SERVER_CODEX=str(d / "missing"), OPENROUTER_API_KEY=""),
                  v3["server"](server, root, home, desktop=keys, agents=True) as address,
                  v3["client"](address) as api):
                yield address, api, keys

        with launch() as (address, api, keys):
            key = next(iter(keys.values()))
            board = office(api, keys)
            assert api("list", "files")["office"]
            api("office", "error", key="", action={"kind": "list"})
            api("rename_thread", "thread", file=":dialogue", previous="", title="数式")
            source = board("import", title="例", turns=[
                dict(message="do not share",reply="回答"),
                dict(message="次の依頼",reply="次の回答")])["opened"]
            before = api("sync","snapshot",file=source)["chat"]
            threads = api("list", "files")["threads"]
            assert threads[0] == dict(key=source, title="Codex · 例")
            pair = dict(message="確認した依頼", reply="確認した回答")
            board("import_claude", title=" ", turns=[pair], fails=True)
            board("import_claude", title="例", turns=[pair, dict(pair, reply="\0")], fails=True)
            assert api("list", "files")["threads"] == threads
            claude = board("import_claude", title="例", turns=[pair])["opened"]
            assert api("list", "files")["threads"] == [dict(key=claude, title="Claude · 例"), *threads]
            [copied] = api("sync", "snapshot", file=claude)["chat"]
            assert copied["phase"] == "done" and copied["id"] == "copy-0"
            assert (copied["message"], copied["reply"]) == (pair["message"], pair["reply"])
            assert not {"agents", "permission", "attachments", "workspaces"}.intersection(copied)
            branch = board("fork",file=source,through=before[0]["id"])["opened"]
            turns = api("sync","snapshot",file=branch)["chat"]
            assert len(turns)==1 and turns[0]["reply"]=="回答"
            for _ in range(2):
                board("adopt",file=branch,**{"from":source},turn=before[1]["id"])
            assert len(api("sync","snapshot",file=branch)["chat"])==2
            assert api("sync","snapshot",file=source)["chat"]==before
            plan = board("plan", message="昨日の積分の続き。新しい例を作って。",agents={"front":"claude:sonnet"})
            assert [r["file"] for r in plan["routes"]]==[":dialogue",""],plan
            assert plan["input_tokens"]==13 and plan["output_tokens"]==7
            [explicit] = board("plan", message="@数式 [src] 修正。範囲は厳守。")["routes"]
            assert explicit["file"] == ":dialogue" and explicit["message"] == "[src] 修正。範囲は厳守。"
            assert not (d / "calls").exists()
            board("enqueue",jobs=[job("a",after=["b"]),job("b",after=["a"])],fails=True)
            board("enqueue",jobs=[job("a",permission="auto")],fails=True)
            jobs = [job("slow",file=":dialogue"),job("next",file=":dialogue"),
                    job("independent"),job("later",after=["slow"]),job("held",held=True)]
            board("enqueue", jobs=jobs)
            board("enqueue", jobs=jobs)
            board("enqueue", jobs=[job("slow","changed")],fails=True)
            board("change",id="held",change="up")
            board("change",id="slow",change={"after":["later"]},fails=True)

            def state():
                return {j["id"]:j["status"] for j in board()["jobs"]}
            wait(lambda:state()["independent"]=="done", "parallel dialogue")
            assert state()["slow"]=="running" and state()["next"]=="queued", state()
            assert state()["later"]=="blocked" and state()["held"]=="held"
            api("desktop_idle","error",key=key)
            routes = board("plan",message="数式はどうなった？\n誤字を記録だけ。")["routes"]
            assert "作業中" in routes[0]["answer"] and routes[1]["held"], routes
            (d / "go").touch()
            wait(lambda:state()["later"]==state()["next"]=="done","wake after completion")
            calls=(d/"calls").read_text().splitlines()
            assert calls.count("slow")==1 and calls.index("next")>calls.index("slow")
            assert state()["held"]=="held"
            board("enqueue", jobs=[job("ask",agents=dict(front="claude:sonnet",model="claude:worker")),
                                   job("depend",after=["ask"])])
            wait(lambda:state()["ask"]=="attention","explicit decision")
            pending = next(j for j in board()["jobs"] if j["id"]=="ask")
            assert pending["needs_input"] and "[decision]" not in pending["detail"]
            board("change",id="ask",change="resolve",fails=True)
            api("ask","accepted",file=pending["file"],message="Aにする",id="answer",
                permission="plan",agents=dict(model="claude:worker"))
            v3["until_complete"](api,"answer",pending["file"])
            board("change",id="ask",change="resolve")
            wait(lambda:state()["depend"]=="done","resolution")
            board("enqueue",jobs=[job("broken","fail"),job("stalled",after=["broken"])])
            wait(lambda:state()["broken"]=="attention","failure")
            assert state()["stalled"]=="blocked"
            board("change",id="stalled",change="cancel")
            stop_retried_job(board, d)
            (d/"go").unlink()
            board("enqueue",jobs=[job("interrupted","slow")])
            wait(lambda:(d/"calls").read_text().splitlines().count("slow")==2,"about to interrupt")
            assert key not in (home/"office.json").read_text()
            totals=board()["input_tokens"]
        (d/"go").touch()
        with launch() as (address, api, keys):
            board = office(api, keys)
            assert api("sync", "snapshot", file=claude)["chat"] == [copied]
            assert state()["interrupted"]=="attention"
            assert state()["slow-a"] == "cancelled" and state()["after-a"] == "blocked"
            board("change", id="slow-a", change="dismiss", fails=True)
            assert state()["held"]=="held"
            assert board()["input_tokens"]==totals
            assert (d/"calls").read_text().splitlines().count("slow")==2
            board("change",id="held",change="resume")
            board("change",id="interrupted",change="retry")
            with v3["client"](address) as observer:
                watch=office(observer,keys)
                wait(lambda:all(j["status"]=="done" for j in watch()["jobs"]
                                if j["id"] in ("interrupted","held")), "reconnect")
            assert (d/"calls").read_text().splitlines().count("slow")==3
            assert board()["input_tokens"]==totals+26
        print("office: private planning, history, decisions, parallel queue, restart and usage passed")


if __name__ == "__main__":
    test(sys.argv[1])
    claims(sys.argv[1])
