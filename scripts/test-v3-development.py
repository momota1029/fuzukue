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


def fixture(d, root):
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
    standalone(sys.argv[1])
