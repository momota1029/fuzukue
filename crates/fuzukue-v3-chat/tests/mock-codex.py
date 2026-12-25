#!/usr/bin/python3 -I
"""Synthetic `codex exec` for tests. A barrier requires simultaneous workers."""

import json
import os
import sys
import time
from pathlib import Path

args = sys.argv[1:]
record = Path(__file__).parent
if "workspace-write" in args:
    assert args[args.index("--sandbox") + 1] == "workspace-write"
    assert Path.cwd().samefile(record)
    sys.stdin.read()
    flags = [a for a in args if a.startswith("sandbox_workspace_write.network_access=")]
    Path(args[args.index("--output-last-message") + 1]).write_text(",".join(flags) or "unset")
    sys.exit(0)
dev = (record / "development").exists()
if not dev:
    assert "sandbox_workspace_write.network_access=true" not in args
legacy = (record / "legacy").exists()
if args == ["exec", "--help"]:
    assert not sys.stdin.read() and not list(Path.cwd().iterdir())
    (record / "probe").touch(exist_ok=False)
    if (record / "stream").exists():
        print("  --remote <ADDR>")
    print("  --sandbox <MODE>")
    print("  --subagents     See --no-subagents" if legacy else "  --no-subagents")
    sys.exit(0)
if args[0] == "app-server":
    if not dev:
        assert "features.shell_tool=false" in args
        assert 'web_search="disabled"' in args
    assert any(a.startswith("mcp_servers.fuzukue.command=") for a in args)

    def respond(result):
        print(json.dumps({"id": req["id"], "result": result}), flush=True)

    def event(method, **params):
        params["threadId"] = "thread"
        print(json.dumps({"method": method, "params": params}), flush=True)

    for line in sys.stdin:
        req = json.loads(line)
        method = req["method"]
        if method == "initialize":
            respond({})
        elif method == "config/read":
            if (record / "custom").exists():
                respond({"layers": [{"name": {"type": "user"}, "config": {"model_provider": "custom"}}]})
            elif (record / "profile").exists():
                respond({"layers": [{"name": {"type": "user"}, "config": {
                    "mcp_servers": {"slow": {"command": "x"}}, "notify": ["x"]}}]})
            else:
                respond({"layers": [{"name": {"type": "user"}, "config": {"service_tier": "fast"}}]})
        elif method == "thread/start":
            assert req["params"]["ephemeral"]
            if (record / "profile").exists():
                assert req["params"]["config"] == {
                    "mcp_servers.slow.enabled": False, "notify": []}
            if dev:
                assert Path(req["params"]["cwd"]).samefile(record)
                assert req["params"]["sandbox"] == "workspace-write"
                policy = {"type": "workspaceWrite", "networkAccess": "sandbox_workspace_write.network_access=true" in args,
                          "writableRoots": [str(record / "extra")]}
                respond({"thread": {"id": "thread"}, "approvalPolicy": "never", "sandbox": policy, "cwd": req["params"]["cwd"]})
                continue
            respond({"thread": {"id": "thread"}, "approvalPolicy": "never",
                     "sandbox": {"type": "readOnly", "networkAccess": False}})
        elif method == "turn/start":
            (record / "submitted").touch(exist_ok=False)
            if dev:
                assert req["params"]["sandboxPolicy"] == policy
                respond({"turn": {"id": "active"}})
                event("item/completed", turnId="active", item={"type":"reasoning", "text":"private"})
                event("item/completed", turnId="active", item={
                    "type":"agentMessage", "id":"a", "phase":"commentary", "text":"調査中"})
                event("item/completed", turnId="active", item={"type":"commandExecution", "exitCode":0})
                event("item/completed", turnId="active", item={"type":"fileChange", "status":"completed", "changes":[{"path":"test.rs"}]})
                event("item/agentMessage/delta", turnId="active", itemId="b", delta="回答")
                while not (record / "continue").exists():
                    time.sleep(0.01)
                event("item/completed", turnId="active", item={"type":"agentMessage", "id":"b", "text":"回答完了"})
                event("turn/completed", turn={"id":"active", "status":"completed"})
                break
            assert "reply" in req["params"]["outputSchema"]["required"]
            respond({"turn": {"id": "active"}})
            if (record / "limit").exists():
                event("turn/completed", turn={"id": "active", "status": "failed", "error": {
                    "message": "Try again at 6:59 AM.", "codexErrorInfo": "usageLimitExceeded"}})
                break
            event("item/completed", turnId="active", item={"type":"reasoning","text":"private"})
            event("item/started", turnId="active", item={"type":"agentMessage", "id":"secret"})
            event("item/agentMessage/delta", turnId="active", itemId="secret", delta="not confirmed public")
            event("item/started", turnId="active", item={"type":"agentMessage", "id":"a", "phase":"commentary"})
            event("item/agentMessage/delta", turnId="active", itemId="a", delta="原稿を")
            event("item/completed", turnId="active", item={"type":"agentMessage", "id":"a",
                  "phase":"commentary", "text":"原稿を読んだよ。"})
            event("item/agentMessage/delta", turnId="other", itemId="a", delta='{"reply":"wrong')
            event("item/agentMessage/delta", turnId="active", itemId="b", delta='{"reply":"途中\\n\\u')
            event("item/agentMessage/delta", turnId="active", itemId="b", delta='6587","note":"private')
            while not (record / "continue").exists():
                time.sleep(0.01)
            event("item/completed", turnId="active", item={
                "type": "agentMessage", "id": "b", "text": '{"reply":"確定","tasks":[]}'})
            event("turn/completed", turn={"id": "active", "status": "completed"})
            break
    sys.exit(0)
assert args[0] == "exec" and args[-1] == "-"
assert ("--no-subagents" in args) == (not legacy)
assert args[args.index("--sandbox") + 1] == "read-only"
assert {
    "--ignore-user-config",
    "--ephemeral",
    "--ignore-rules",
    "features.multi_agent=false",
    "features.multi_agent_v2=false",
    "features.shell_tool=false",
} <= set(args)
schema = Path(args[args.index("--output-schema") + 1])
# macOS can supply TMPDIR under /var while getcwd reports /private/var.
assert schema.is_absolute() and schema.parent.samefile(Path.cwd())
assert list(schema.parent.iterdir()) == [schema]
prompt = sys.stdin.read()
data = json.loads(prompt.splitlines()[-1])
if data["stage"]["phase"] == "supplement":
    assert data == {"stage":{"phase":"supplement"}, "public_title_or_doi":"10.1000/test"}
    assert 'web_search="live"' in args
    assert "mcp_servers" not in " ".join(args)
    assert "private" not in prompt and "Earlier answer" not in prompt
    print(json.dumps({"report": "Appendix unavailable"}))
    sys.exit(0)
assert 'web_search="disabled"' in args
msg = data["input"]["message"]
if msg == "usage error":
    with (record / "requests").open("a") as log:
        print("one", file=log)
    print("private failure", file=sys.stderr)
    sys.exit(2)
if msg == "research summary":
    assert "working research notebook" in prompt
    assert "note" in json.loads(schema.read_text())["required"]
    print(json.dumps({"reply":"New evidence", "tasks":[], "note":"Evidence\nThe test ran once."}))
    sys.exit(0)
if msg.startswith("/supplement "):
    assert data["stage"]["phase"] == "plan"
    scope = next(x for x in args if x.startswith("mcp_servers.fuzukue.env.FUZUKUE_WORKSPACE="))
    files = json.loads(Path(json.loads(scope.split("=",1)[1])).read_text())
    assert files["references"]["materials"]["web/supplements"] == "Appendix unavailable"
    print(json.dumps({"reply":"OK", "tasks":[]}))
    sys.exit(0)
assert msg not in " ".join(args)
stage = data["stage"]
phase = stage["phase"]
index = stage.get("index")
key = phase if index is None else f"worker-{index}"
assert args.count("--model") <= 1
model = args[args.index("--model") + 1] if "--model" in args else None
(record / f"model-{key}").write_text(json.dumps(model))
(record / key).write_text(json.dumps([os.getpid(), str(Path.cwd())]))
if phase == "select":
    # Even a turn with selected material must have a context-free selector.
    assert set(data) == {"input", "stage"}
    assert set(data["input"]) == {"message", "app"}
    assert set(stage) == {"phase", "conditions"}
    assert "mcp_servers" not in " ".join(args)
    assert [a for a in args if a.startswith("model_reasoning_effort=")][-1].endswith('"low"')
    assert "Earlier answer" not in prompt and "private" not in prompt
    assert model is None or model not in prompt
    assert "compromise" in prompt and "global" in prompt and "app-specific" in prompt
    choices = json.loads(schema.read_text())["properties"]["choice"]["enum"]
    assert choices == list(range(len(stage["conditions"]) + 1))
    if msg == "本の章をまとめつつ表記も整えて":
        assert data["input"]["app"] == "book"
        assert stage["conditions"] == [
            "全体　軽い",
            "本　執筆と推敲の両方",
            "全体　重い",
        ]
        answer = {"choice": 2}
    elif msg == "selector error":
        print("private failure", file=sys.stderr)
        sys.exit(3)
    elif msg == "selector timeout":
        time.sleep(30)
        answer = {"choice": 1}
    elif msg == "bad answer":
        answer = {"choice": "arbitrary-model"}
    elif msg == "out of range":
        answer = {"choice": 99}
    elif msg == "direct":
        answer = {"choice": 1}
    else:
        answer = {"choice": 0}
    print(json.dumps(answer))
    sys.exit(0)
assert "conditions" not in stage
if msg == "timeout":
    time.sleep(30)
if msg == "oversize":
    print("X" * (2 * 1024 * 1024 + 1))
    sys.exit(0)
if msg == "invalid":
    print("private malformed response")
    sys.exit(0)
if phase == "plan":
    if msg == "direct":
        answer = {"reply": data["input"]["history"][-1][1], "tasks": []}
    elif msg == "too many":
        answer = {"reply": "", "tasks": ["task"] * 5}
    else:
        answer = {"reply": "", "tasks": ["Part A", "Part B"]}
elif phase == "worker":
    deadline = time.monotonic() + 3
    while not (record / f"worker-{1 - index}").exists():
        assert time.monotonic() < deadline
        time.sleep(0.01)
    if msg == "failure":
        if index == 0:
            print("private failure", file=sys.stderr)
            sys.exit(17)
        time.sleep(30)
    answer = {"report": stage["task"] + " checked"}
else:
    assert phase == "synthesize"
    assert stage["reports"] == ["Part A checked", "Part B checked"]
    assert "documents" not in data["input"] and "references" not in data["input"]
    prefix = "mcp_servers.fuzukue.env.FUZUKUE_WORKSPACE="
    path = next(
        json.loads(arg[len(prefix) :]) for arg in args if arg.startswith(prefix)
    )
    docs = json.loads(Path(path).read_text())["documents"]
    [path] = docs.keys()
    edit = {"path": path, "text": docs[path].replace("旧", "新")}
    if msg == "unknown":
        edit["path"] = "outside.yu"
    answer = {"reply": "Complete", "edits": [edit] * (2 if msg == "duplicate" else 1)}

assert set(answer) == set(json.loads(schema.read_text())["required"])
print(json.dumps(answer))
