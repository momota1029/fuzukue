#!/usr/bin/env python3
"""A deterministic Codex app-server fixture for the agent lifecycle tests."""

import json
import pathlib
import sys


def emit(**message):
    print(json.dumps(message), flush=True)


def result(request, **value):
    emit(id=request["id"], result=value)


def notify(method, **params):
    emit(method=method, params={"threadId": "thread", **params})


def complete(status="completed", error=None):
    notify("turn/completed", turn={"id": "turn", "status": status, "error": error})


sandbox = None
pending = None
for line in sys.stdin:
    request = json.loads(line)
    params = request.get("params", {})
    match request.get("method"):
        case "initialize":
            result(request, userAgent="fixture/0.173.0")
        case "initialized":
            pass
        case "model/list":
            result(request, data=[
                {"id": "fast", "model": "fixture-fast", "serviceTiers": [{"id": "priority"}]},
                {"id": "ordinary", "model": "fixture-ordinary", "serviceTiers": []},
                {"id": "bad-echo", "model": "bad-echo", "serviceTiers": []},
            ], nextCursor=None)
        case "thread/start" | "thread/resume":
            assert pathlib.Path("source.txt").read_text() == "original"
            assert params["runtimeWorkspaceRoots"] == [str(pathlib.Path.cwd())]
            assert params["approvalPolicy"] == "on-request"
            sandbox = params["sandbox"]
            assert request["method"] != "thread/resume" or params["threadId"] == "thread"
            assert "input" not in params
            assert params["developerInstructions"] == "Toryo fixture host instruction"
            expected_tier = "priority" if params["model"] == "fixture-fast" else "default"
            assert params["serviceTier"] == expected_tier
            policy = {"type": "readOnly", "networkAccess": False}
            if sandbox == "workspace-write":
                policy = {"type": "workspaceWrite", "networkAccess": False, "writableRoots": [],
                          "excludeSlashTmp": True, "excludeTmpdirEnvVar": True}
            result(request, thread={"id": "thread"}, cwd=params["cwd"],
                   runtimeWorkspaceRoots=params["runtimeWorkspaceRoots"],
                   model="fallback" if params["model"] == "bad-echo" else params["model"],
                   serviceTier=params["serviceTier"], approvalPolicy="on-request",
                   approvalsReviewer="user", sandbox=policy)
        case "mcpServerStatus/list":
            result(request, data=[], nextCursor=None)
        case "turn/start":
            assert params["threadId"] == "thread"
            assert params["input"][0]["type"] == "text"
            text = params["input"][0]["text"]
            # The turn can begin before the RPC response arrives.
            notify("turn/started", turn={"id": "turn"})
            result(request, turn={"id": "turn", "status": "inProgress"})
            if text == "fail":
                complete("failed", {"message": "native turn failed"})
            elif text == "disconnect":
                break
            elif text == "reroute":
                notify("model/rerouted", turnId="turn", toModel="fallback")
            elif text == "ask":
                assert sandbox == "workspace-write"
                pending = "answer"
                emit(id="answer", method="item/tool/requestUserInput",
                     params={"threadId": "thread", "turnId": "turn", "isBlocking": True,
                             "questions": [{"id": "choice", "isSecret": False,
                                            "question": "Continue?"}]})
            elif text == "approval":
                assert sandbox == "read-only"
                pending = "approval"
                emit(id="approval", method="item/commandExecution/requestApproval",
                     params={"threadId": "thread", "turnId": "turn", "command": "true"})
            elif text == "check resumed permissions":
                assert sandbox == "read-only"
                assert pathlib.Path("artifact.txt").read_text() == "first-command"
                notify("item/agentMessage/delta", turnId="turn", delta="read-only resumed")
                complete()
            elif text == "wait for interrupt":
                notify("item/agentMessage/delta", turnId="turn", delta="waiting")
            else:
                notify("item/agentMessage/delta", turnId="turn", delta=text)
                complete()
        case "turn/interrupt":
            assert params == {"threadId": "thread", "turnId": "turn"}
            result(request)
            complete("interrupted")
        case None:
            assert request["id"] == pending
            if pending == "answer":
                assert request["result"] == {"answers": {"choice": {"answers": ["yes"]}}}
                pathlib.Path("artifact.txt").write_text("first-command")
            else:
                assert request["result"] == {"decision": "decline"}
            notify("serverRequest/resolved", requestId=pending)
            complete()
            pending = None
        case method:
            raise AssertionError(method)
