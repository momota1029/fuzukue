"""Exercise a desktop development conversation and its Codex CLI boundary offline."""
from pathlib import Path
import runpy
import subprocess as sp
import sys
import tempfile
import time

v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
APP = Path(__file__).resolve().parents[1] / "crates/fuzukue/src/v3/apps/development.yu"
source = APP.read_text(encoding="utf-8")
folders = ["原稿/example", "原稿/notes"]


def fixture(d, root, *, unified=False):
    repo = root / "example"
    repo.mkdir(parents=True, exist_ok=True)
    (root / "notes").mkdir()
    (repo / "answer.py").write_text("def answer(): return 41\n")
    for args in (
        ["init", "-q"],
        ["add", "."],
        ["-c", "user.name=Test", "-c", "user.email=test@example.invalid",
         "-c", "commit.gpgSign=false", "commit", "-qm", "base"],
    ):
        sp.run(["git", *args], cwd=repo, check=True)
    (repo / "answer.py").write_text("# local edit\ndef answer(): return 41\n")
    fake = d / "codex"
    fake.write_text(r'''#!/usr/bin/env python3
import json, sys, subprocess as sp
from pathlib import Path
args=sys.argv
if args[1:]==["exec","--help"]:
    print("--no-subagents")
    sys.exit()
prompt=sys.stdin.read()
if "read-only" in args:
    assert "features.shell_tool=false" in args and "--add-dir" not in args
    print(json.dumps({"reply":"調査を始めよう。どのフォルダで作業する？","tasks":[]}))
    sys.exit()
def option(name):
    return args[args.index(name)+1]
import time
print(json.dumps({"type":"item.completed","item":{"type":"reasoning","text":"not public"}}))
print(json.dumps({"type":"item.completed","item":{"type":"agent_message","text":"answer.py が 41 を返すのを再現したよ。42 に直して再検査するね。"}}), flush=True)
for _ in range(200):
    if not Path("hold").exists():
        break
    time.sleep(0.05)
assert option("--sandbox")=="workspace-write" and "--json" in args
assert not any("shell_tool=false" in a or "apply_patch_freeform=false" in a for a in args)
assert "調査を始めよう" in prompt and "AGENTS.md" in prompt
if '結果をもう一度確認して' in prompt or '検査結果をまとめて' in prompt:
    Path(option("--output-last-message")).write_text("再検査の結果も 42 だよ。")
    sys.exit()
p=Path("answer.py")
assert Path.cwd()==Path(option("--cd")) and Path.cwd().name=="example"
notes=Path(option("--add-dir"))
assert notes.name=="notes"
for i in range(2):
    result=sp.run([sys.executable,"-B","-c","from answer import answer; assert answer()==42"],stderr=sp.DEVNULL)
    assert result.returncode==1-i
    print(json.dumps({"type":"item.completed","item":{"type":"command_execution","exit_code":result.returncode,"aggregated_output":"not public"}}))
    if not i:
        p.write_text(p.read_text().replace("41","42 # fixed"))
        print(json.dumps({"type":"item.completed","item":{"type":"file_change","status":"completed","changes":[{"path":str(p.absolute())}]}}))
(notes/"result.txt").write_text("42")
Path(option("--output-last-message")).write_text("answer.py の返り値を 41 から 42 に直したよ。テストを再実行して、結果を notes に記録したよ。")
''')
    if unified:
        fake.write_text(r'''#!/usr/bin/env python3
import json, os, subprocess as sp, sys, time
from pathlib import Path

def emit(value):
    print(json.dumps(value), flush=True)

def notify(kind, **fields):
    emit({"method": kind, "params": {"threadId": "dialog", "turnId": "t", **fields}})

def message(phase, text):
    item = dict(id=phase, type="agentMessage", phase=phase)
    notify("item/started", item=item)
    notify("item/agentMessage/delta", itemId=phase, delta=text)
    notify("item/completed", item=dict(item, text=text))

def receive_supplements(cwd):
    import select
    if not (cwd / "hold").exists():
        return []
    # Start a notification, then block halfway through its JSON line. The
    # stdin select in the real bridge must not lose the prefix on a send.
    item = dict(id="progress-2", type="agentMessage", phase="commentary", text="次は検査の結果を確認するよ。")
    event = json.dumps(dict(method="item/completed", params=dict(threadId="dialog", turnId="t", item=item)))
    print(event[:35], end="", flush=True)
    split = True
    notes = []
    for _ in range(1200):
        if not (cwd / "hold").exists():
            break
        if not select.select([sys.stdin], [], [], .05)[0]:
            continue
        frame = json.loads(sys.stdin.readline())
        if split:
            print(event[35:], flush=True)
            split = False
        assert frame["method"] == "turn/steer", frame
        params = frame["params"]
        text = params["input"][0]["text"]
        assert params == dict(threadId="dialog", expectedTurnId="t", input=[{"type":"text","text":text}])
        if text.startswith("受信拒否を再現"):
            emit(dict(id=frame["id"], error=dict(code=-1, message="not active")))
        elif text == "別の作業":
            emit(dict(id=frame["id"], result=dict(turnId="other")))
        else:
            assert text not in notes
            notes.append(text)
            emit(dict(id=frame["id"], result=dict(turnId="t")))
            if "inbox/" in text:
                message("commentary", "添付も確認するよ。")
            else:
                message("commentary", "「" + text + "」の件も確認するよ。")
    if split:
        print(event[35:], flush=True)
    return notes

def run(params, cwd):
    assert params["approvalPolicy"] == "never"
    prompt = params["input"][0]["text"]
    policy = params["sandboxPolicy"]
    assert "調査を始めよう" in prompt
    if policy["type"] == "dangerFullAccess":
        apps = Path(os.environ["FUZUKUE_APPS_DIR"])
        assert str(apps) in prompt and apps.name in {"local apps", "fuzukue-apps"}
        assert ".fuzukue-base/" in prompt and "current upstream" in prompt
        assert cwd in (Path(__file__).parent / "documents/example", Path(__file__).parent / "papers/example", Path.home())
        message("commentary", "手元の執筆アプリを開いたよ。")
        path = apps / "studio.yu"
        path.write_text("-- offline edit\n" + path.read_text().replace("# メモ", "# 手元のメモ"))
        (apps / "where").write_text(str(cwd))
        reply = "執筆アプリを手元で更新したよ。"
    else:
        assert policy["type"] == "workspaceWrite"
        assert "FUZUKUE_APPS_DIR" not in os.environ
        assert cwd.name == "example"
        notes = Path(policy["writableRoots"][0])
        assert notes.name == "notes"
        if "結果をもう一度確認して" in prompt or "検査結果をまとめて" in prompt:
            reply = "再検査の結果も 42 だよ。"
        else:
            program = [sys.executable, "-B", "-c", "from answer import answer; assert answer()==42"]
            assert sp.run(program, cwd=cwd, stderr=sp.DEVNULL).returncode == 1
            notify("item/completed", item=dict(type="reasoning", text="not public"))
            message("commentary", "answer.py が 41 を返すのを再現したよ。42 に直して再検査するね。")
            supplements = receive_supplements(cwd)
            script = cwd / "answer.py"
            script.write_text(script.read_text().replace("41", "42 # fixed"))
            sp.run(program, cwd=cwd, check=True)
            (notes / "result.txt").write_text("42")
            reply = "answer.py を修正して、42 を返すことを確認したよ。"
            if supplements:
                reply += " 追記「" + "」「".join(s.split("\n\n[Attachments")[0] or "添付" for s in supplements) + "」も確認したよ。"
    message("final_answer", json.dumps(dict(reply=reply, edits=[]), ensure_ascii=False))
    notify("turn/completed", turn={"id": "t", "status": "completed"})

if sys.argv[1:] == ["exec", "--help"]:
    print("--remote")
elif sys.argv[1] == "app-server":
    for raw in sys.stdin:
        frame = json.loads(raw)
        method, params = frame["method"], frame.get("params", {})
        if method == "initialized":
            continue
        if method == "initialize":
            result = {}
        elif method == "config/read":
            result = {"layers": []}
        elif method == "thread/start":
            if params.get("sandbox") == "read-only":
                break
            cwd = Path(params["cwd"])
            full = params["sandbox"] == "danger-full-access"
            if full:
                assert "features.codex_hooks=false" not in sys.argv
            sandbox = {"type": "dangerFullAccess"} if full else {
                "type": "workspaceWrite", "networkAccess": False
            }
            result = dict(thread={"id": "dialog"}, cwd=str(cwd), sandbox=sandbox, approvalPolicy="never")
        elif method == "turn/start":
            result = dict(turn={"id": "t"})
        else:
            break
        emit(dict(id=frame["id"], result=result))
        if method == "turn/start":
            run(params, cwd)
            break
else:
    sys.stdin.read()
    assert "read-only" in sys.argv
    reply = "[decision] どちらの記法にする？" if "codex-front" in sys.argv else "調査を始めよう。どのフォルダで作業する？"
    emit(dict(reply=reply, tasks=[]))
''')
    fake.chmod(0o700)
    return fake


def prepare(api, keys, *, submit=True, hold=None):
    key = next(iter(keys.values()))
    api("desktop_idle", "error", key="")
    api("desktop_idle", "accepted", key=key)
    file = ":dialogue"
    api("ask", "accepted", file=file, id="one", message="調査を始めたい")
    first = v3["until_complete"](api, "one", file)["chat"][-1]
    assert first["reply"].startswith("調査を始めよう")
    api("develop", "error", file=file, key="", previous=None, workspaces=[])
    api("develop", "thread", file=file, key=key, previous=None, workspaces=[])
    api("develop", "error", file=file, key=key, previous=[], workspaces=["原稿/../outside"])
    api("develop", "thread", file=file, key=key, previous=[], workspaces=folders)
    api("develop", "error", file=file, key=key, previous=[], workspaces=[])
    if not submit:
        return file
    ask = dict(file=file, message="answer が 42 を返すように直して検査して",
               app=source, id="dev1", development=folders)
    api("ask", "error", **ask)
    api("ask", "accepted", **ask, desktop={"key": key, "peers": []})
    if hold:
        api("desktop_idle", "error", key=key)
        for _ in range(60):
            turn = api("sync", "snapshot", file=file)["chat"][-1]
            assert "not public" not in str(turn)
            if turn.get("reply") == "answer.py が 41 を返すのを再現したよ。42 に直して再検査するね。":
                break
            time.sleep(0.05)
        else:
            raise AssertionError(turn)
        hold.unlink()
    turn = v3["until_complete"](api, "dev1", file)["chat"][-1]
    assert turn["phase"] == "done" and "42" in turn["reply"], turn
    assert "not public" not in str(turn) and "answer.py" in str(turn["tasks"]), turn
    assert [w.get("failed", False) for w in turn["tasks"]] == [False, False], turn
    return file


def test(server):
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        root, state = d / "documents", d / "state"
        fake = fixture(d, root)
        keys = {}
        with v3["server"](server, root, state, desktop=keys, codex=fake) as addr, v3["client"](addr) as api:
            hold = root / "example/hold"
            hold.touch()
            file = prepare(api, keys, hold=hold)
            assert api("create_development", "thread")["thread"]["development"] == []
            assert (root / "notes/result.txt").read_text() == "42"
            assert (root / "example/answer.py").read_text().startswith("# local edit")
        keys = {}
        with v3["server"](server, root, state, desktop=keys, codex=fake) as addr, v3["client"](addr) as api:
            key = next(iter(keys.values()))
            assert api("list", "files")["threads"][-1]["development"] == folders
            api("development_diff", "error", file=file, key="", workspace=folders[0])
            api("development_diff", "error", file=file, key=key, workspace=folders[1])
            diff = api("development_diff", "development_diff", file=file, key=key, workspace=folders[0])
            assert "+def answer(): return 42" in diff["text"], diff
            api("develop", "thread", file=file, key=key, previous=folders, workspaces=[])
            api("development_diff", "error", file=file, key=key, workspace=folders[0])
            api("ask", "error", file=file, development=folders, id="stale",
                message="stale", desktop={"key": key, "peers": []})
        print("development: chat continuity, Git + plain folder, CLI args, red/green, reconnect, diff and stale selection passed")


def unified(server):
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        root, state = d / "documents", d / "state"
        fake = fixture(d, root, unified=True)
        apps = d / "local apps"
        apps.mkdir()
        (apps / "studio.yu").write_text("// original\n")
        keys = {}
        with v3["server"](server, root, state, desktop=keys, codex=fake) as addr, v3["client"](addr) as api:
            file = prepare(api, keys, submit=False)
            assert api("list", "files")["dialogue_commands"]
            key = next(iter(keys.values()))
            turn = dict(file=file, id="local", message="執筆アプリを手元で編集して",
                        permission="allow_all", commands=dict(workspaces=folders, apps=str(apps)))
            api("ask", "error", **turn)
            turn["desktop"] = dict(key=key, peers=[])
            api("ask", "error", **dict(turn, permission="accept_edits"))
            api("ask", "error", **dict(turn, permission="auto"))
            api("ask", "error", **dict(turn, commands=dict(workspaces=[])))
            api("ask", "accepted", **turn)
            history = v3["until_complete"](api, "local", file)["chat"]
            assert history[-1]["phase"] == "done" and "手元で更新" in history[-1]["reply"], history
            assert "手元の執筆アプリを開いたよ" in str(history[-1])
            assert len(history) == 2 and (apps / "where").read_text() == str(root / "example")
            api("develop", "thread", file=file, key=key, previous=folders, workspaces=[])
            turn.update(id="free", commands=dict(workspaces=[], apps=str(apps)))
            api("ask", "accepted", **turn)
            history = v3["until_complete"](api, "free", file)["chat"]
            assert history[-1]["phase"] == "done", history
            assert (apps / "studio.yu").read_text() == "-- offline edit\n" * 2 + "// original\n"
            assert (apps / "where").read_text() != str(root / "example")
            api("ask", "accepted", file=file, message="調査を続けて", id="normal", permission="confirm")
            history = v3["until_complete"](api, "normal", file)["chat"]
            assert [t["id"] for t in history] == ["one", "local", "free", "normal"]
            assert history[-1]["phase"] == "done"
        with v3["server"](server, root, state, desktop={}, codex=fake) as addr, v3["client"](addr) as api:
            assert api("sync", "snapshot", file=file)["chat"] == history
        print("dialogue: previous development history, full access with/without folders, app edits, progress, normal mode and restart passed")


def steering(server):
    office = runpy.run_path(str(Path(__file__).with_name("test-v3-office.py")))
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        root, state = d / "documents", d / "state"
        fake = fixture(d, root, unified=True)
        keys = {}
        hold = root / "example/hold"
        hold.touch()
        with v3["server"](server, root, state, desktop=keys, codex=fake) as addr, v3["client"](addr) as api:
            file = prepare(api, keys, submit=False)
            key = next(iter(keys.values()))
            board = office["office"](api, keys)
            board("enqueue", jobs=[dict(id="question", file="", message="記法を選んで",
                                        permission="plan", agents=dict(front="codex-front"))])

            def question():
                return next(j for j in board()["jobs"] if j["id"] == "question")

            office["wait"](lambda: question()["status"] == "attention", "explicit decision")
            pending = question()
            assert pending["needs_input"] and pending["file"] != file, pending
            waiting = api("sync", "snapshot", file=pending["file"])
            api("ask", "accepted", file=file, id="live", message="answer を修正して", permission="auto",
                commands=dict(workspaces=folders), desktop=dict(key=key, peers=[]))
            for _ in range(200):
                active = api("sync", "snapshot", file=file)["chat"][-1]
                if active.get("steerable") and "answer.py が 41" in str(active.get("progress")):
                    break
                time.sleep(.05)
            else:
                raise AssertionError(active)
            note = dict(file=file, app_id="studio", id="live", key=key, note_id="a", message="結果をもう一度確認して")
            api("steer", "error", **dict(note, file=pending["file"]))
            api("steer", "error", **dict(note, file=pending["file"], id=pending["turn"]))
            for invalid in (dict(key=""), dict(id="one"), dict(file=":other"), dict(note_id=""),
                            dict(message="  "), dict(message="a" * 16385), dict(message="受信拒否を再現"),
                            dict(message="別の作業")):
                api("steer", "error", **dict(note, **invalid))
            upload = dict(name="note.txt", data="SGVsbG8=")
            api("steer", "error", **dict(note, attachments=[dict(upload, name="../note.txt")]))
            api("steer", "error", **dict(note, message="受信拒否を再現", attachments=[upload]))
            assert not api("sync", "snapshot", file=file)["inbox"]
            api("steer", "accepted", **note)
            api("steer", "accepted", **note)  # lost reply, same id
            api("steer", "error", **dict(note, message="変更"))
            second = dict(note, note_id="b", message="検査結果をまとめて", attachments=[upload])
            api("steer", "accepted", **second)
            api("steer", "accepted", **second)
            api("steer", "error", **dict(second, attachments=[dict(upload, data="WA==")]))
            live = api("sync", "snapshot", file=file)["chat"]
            assert len(live) == 2 and live[-1]["id"] == "live" and live[-1]["steerable"], live
            a, b = live[-1]["supplements"]
            assert (a["id"], b["id"]) == (note["note_id"], second["note_id"])
            assert a["message"] == note["message"] and b["message"] == second["message"]
            assert b["attachments"] == ["note.txt"] and not a.get("attachments")
            assert api("sync", "snapshot", file=file)["inbox"][0]["name"] == "note.txt"
            assert question() == pending
            other = api("sync", "snapshot", file=pending["file"])
            assert other["chat"] == waiting["chat"] and other["inbox"] == waiting["inbox"]
            assert 0 < a["after"] < b["after"]
            assert "次は検査の結果を確認するよ。" in str(live[-1]["progress"][:a["after"]])
            assert not (root / "notes/result.txt").exists()
            hold.unlink()
            history = v3["until_complete"](api, "live", file)["chat"]
            assert len(history) == 2 and history[-1]["phase"] == "done", history
            assert all(x["message"] in history[-1]["reply"] for x in (a, b))
            assert not history[-1].get("steerable") and "not public" not in str(history)
            api("steer", "error", **dict(note, note_id="late"))
        with v3["server"](server, root, state, desktop={}, codex=fake) as addr, v3["client"](addr) as api:
            assert api("sync", "snapshot", file=file)["chat"] == history
            assert api("sync", "snapshot", file=file)["inbox"][0]["bytes"] == 5
        print("dialogue: live supplements, separate pending decision, partial frame, rejection, duplicate, late input and restart passed")


def standalone(server):
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        root, state = d / "documents", d / "state"
        fake = fixture(d, root)
        file = ":dialogue"
        with v3["server"](server, root, state, codex=fake) as addr, v3["client"](addr) as api:
            api("develop", "error", file=file, key="", previous=None, workspaces=folders)
        with v3["server"](server, root, state, codex=fake, development=True) as addr, v3["client"](addr) as api:
            api("ask", "accepted", file=file, id="one", message="調査を始めたい")
            v3["until_complete"](api, "one", file)
            api("develop", "thread", file=file, key="", previous=None, workspaces=folders)
            api("ask", "accepted", file=file, id="two", message="検査して", development=folders)
            turn = v3["until_complete"](api, "two", file)["chat"][-1]
            assert turn["phase"] == "done" and (root / "notes/result.txt").read_text() == "42", turn
        print("development: standalone server opt-in on loopback passed")


if __name__ == "__main__":
    test(sys.argv[1])
    unified(sys.argv[1])
    steering(sys.argv[1])
    standalone(sys.argv[1])
