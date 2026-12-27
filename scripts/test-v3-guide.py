#!/usr/bin/env python3
"""Check offline dialogue help and the reference sent to local stand-in CLIs."""

import json
import os
import runpy
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
ROOM = ":dialogue"


def ask(api, key, message, **options):
    api("ask", "accepted", file=ROOM, id=key, message=message, **options)
    turn = v3["until_complete"](api, key, ROOM)["chat"][-1]
    assert turn["phase"] == "done" and not turn.get("suggestions"), turn
    return turn["reply"]


def demo(api):
    for key, message, markers in [
        ("index", "/help", ("Fuzukue", "Yulang")),
        ("navigation", "/help operations", ("/open models", "/open history")),
        ("development", "/help development", ("Git", "Codex")),
        ("language", "/help yulang", ("pub twice", "yulang run main.yu")),
        ("paper", "/help yumark", ("write_article", "manuscript::get()")),
        ("dev", "/help yu-dev", ("use calc::twice", "cargo test -p yu-core")),
        ("app", "Fuzukueの使い方", ("対話",)),
        ("example", "Yulangの使い方", ("pub twice", "yulang test main.yu")),
    ]:
        reply = ask(api, key, message)
        assert all(marker in reply for marker in markers), (message, reply)


CLI = r'''#!/usr/bin/env python3
import json, sys
from pathlib import Path

tool = Path(__file__)
tool.with_name("invoked").touch()
if sys.argv[1:] == ["exec", "--help"]:
    print("--no-subagents")
    sys.exit()
if sys.argv[1] == "app-server":
    sys.exit()
packet = json.loads(sys.stdin.read().splitlines()[-1])
with tool.with_name("calls.jsonl").open("a", encoding="utf-8") as log:
    print(json.dumps([tool.name, packet]), file=log)
if tool.name == "claude":
    assert "--restricted" in sys.argv and sys.argv[sys.argv.index("--tools") + 1] == ""
    reply = json.dumps(dict(reply="dispatch", tasks=[])) if "request" in packet else "claude"
    print(json.dumps(dict(is_error=False, result=reply)))
elif "workspace-write" in sys.argv:
    assert sys.argv[1] == "exec" and packet["stage"]["phase"] == "act"
    assert Path.cwd() == Path(sys.argv[sys.argv.index("--cd") + 1]) == tool.parent / "documents/example"
    print(json.dumps(dict(reply="development", edits=[])))
else:
    assert sys.argv[1] == "exec" and "read-only" in sys.argv
    assert packet["stage"]["phase"] == "plan"
    print(json.dumps(dict(reply="codex", tasks=[])))
'''


def providers(api, log):
    claude = dict(agents=dict(model="claude:sonnet"))
    # Even with a provider selected, an explicit help request stays local.
    assert "pub twice" in ask(api, "local", "/help yulang", **claude)
    assert not log.exists()
    for route, options in [
        ("codex", {}),
        ("claude", claude),
        ("dispatch", dict(agents=dict(front="claude:sonnet"))),
    ]:
        for key, message, marker in [
            ("lang", "Yulang の関数で引数の型はどう書けばいい？", "pub twice"),
            ("desk", "Fuzukue で対話の履歴を探すには？", "対話"),
            # Use the same thread. Earlier requests must not trigger the guide.
            ("other", "朝ごはんの献立を考えて", None),
        ]:
            reply = ask(api, f"{route}-{key}", message, **options)
            assert reply == route, (route, message, reply)
            [line] = log.read_text(encoding="utf-8").splitlines()
            log.unlink()
            tool, packet = json.loads(line)
            assert tool == ("codex" if route == "codex" else "claude"), tool
            if route == "dispatch":
                packet = packet["request"]
            if marker:
                assert marker in packet["fuzukue_guide"], (route, message, packet)
            else:
                assert "fuzukue_guide" not in packet, (route, message, packet)


def development(api, key, log):
    folders = ["原稿/example"]
    api("develop", "thread", file=ROOM, key=key, previous=None, workspaces=folders)
    options = dict(commands=dict(workspaces=folders), permission="auto",
                   desktop=dict(key=key, peers=[]))
    # Count even capability probes that exit before reading a model request.
    invoked = log.with_name("invoked")
    invoked.unlink(missing_ok=True)
    assert "cargo test -p yu-core" in ask(api, "dev-local", "/help yu-dev", **options)
    assert not invoked.exists() and not log.exists()

    message = "Yulang のプロジェクトにテストを追加して"
    assert ask(api, "dev-code", message, **options) == "development"
    [line] = log.read_text(encoding="utf-8").splitlines()
    tool, packet = json.loads(line)
    assert tool == "codex" and packet["input"]["message"] == message, packet
    assert "use calc::twice" in packet["fuzukue_guide"], packet


def test(server):
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp).resolve()
        docs = base / "documents"
        docs.mkdir()
        with (v3["server"](server, docs, base / "demo") as addr,
              v3["client"](addr) as api):
            demo(api)
        codex, claude = base / "codex", base / "claude"
        for exe in (codex, claude):
            exe.write_text(CLI, encoding="utf-8")
            exe.chmod(0o700)
        keys = {}
        (docs / "example").mkdir()
        with (patch.dict(os.environ, FUZUKUE_SERVER_CLAUDE=str(claude), OPENROUTER_API_KEY=""),
              v3["server"](server, docs, base / "live", codex=codex, desktop=keys) as addr,
              v3["client"](addr) as api):
            providers(api, base / "calls.jsonl")
            development(api, next(iter(keys.values())), base / "calls.jsonl")
    print("dialogue guide: demo, offline help, Codex, Claude, front desk and development passed")


if __name__ == "__main__":
    test(sys.argv[1])
