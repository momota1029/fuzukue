#!/usr/bin/env python3
"""A local Codex app-server fixture for the Windows/WSL restart exercise."""

import json
import sys
import time


def emit(**message):
    print(json.dumps(message), flush=True)


def response(request, **result):
    emit(id=request["id"], result=result)


def notification(method, **params):
    emit(method=method, params={"threadId": "fixture", "turnId": "turn", **params})


for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    params = request.get("params", {})
    if method == "initialize":
        response(request, userAgent="fuzukue-server-fixture")
    elif method == "initialized":
        continue
    elif method == "model/list":
        response(
            request,
            data=[{"id": "fixture", "model": "fixture", "serviceTiers": []}],
            nextCursor=None,
        )
    elif method == "thread/start":
        developer = params["developerInstructions"]
        assert params["sandbox"] == "read-only"
        assert params["approvalPolicy"]["granular"]["sandbox_approval"] is False
        assert not params["config"].get("mcp_servers")
        response(
            request,
            thread={"id": "fixture"},
            cwd=params["cwd"],
            runtimeWorkspaceRoots=params["runtimeWorkspaceRoots"],
            model=params["model"],
            serviceTier=params["serviceTier"],
            approvalPolicy=params["approvalPolicy"],
            approvalsReviewer="user",
            sandbox={"type": "readOnly", "networkAccess": False},
        )
    elif method == "mcpServerStatus/list":
        response(request, data=[], nextCursor=None)
    elif method == "turn/start":
        turn = json.loads(params["input"][0]["text"])
        response(request, turn={"id": "turn", "status": "inProgress"})
        if "handoff" not in turn and "available_skills" not in turn and "command" not in turn:
            assert "front desk" in developer
            assert "COMMON-FIXTURE" in developer and "FRONT-FIXTURE" in developer
            assert "COMMAND-FIXTURE" not in developer
            if turn["original_request"] == "hello":
                answer = json.dumps({"action": "reply", "text": "Hello"})
            else:
                answer = json.dumps({"action": "work", "text": "I’ll check."})
        elif developer.startswith("You are fuzukue-server's project command role."):
            assert "COMMON-FIXTURE" in developer and "COMMAND-FIXTURE" in developer
            assert "FRONT-FIXTURE" not in developer
            if turn["project_result"]:
                answer = {"action": "reply", "text": turn["project_result"]}
            elif turn["original_request"] == "ask":
                if any(event["type"] == "answered" for event in turn["history"]):
                    answer = {"action": "reply", "text": "Answer recorded"}
                else:
                    answer = {"action": "question", "text": "Continue?"}
            else:
                assert turn["available_skills"]["review"] == "Project review"
                answer = {"action": "work", "instruction": "Check the workspace", "skills": ["review"]}
            notification("item/agentMessage/delta", itemId="commentary", delta="Checking the context.")
            notification("item/completed", item={"type": "agentMessage", "id": "commentary",
                         "phase": "commentary", "text": "Checking the context."})
            answer = json.dumps(answer)
        elif "project worker" in developer:
            assert not any(marker in developer for marker in ("COMMON-FIXTURE", "COMMAND-FIXTURE", "FRONT-FIXTURE"))
            assert "Project review" in developer and "windows-only user skill" not in developer
            assert '"target_os":"linux"' in developer
            assert "examples/check.txt" in developer and "full skill support file" in developer
            notification("item/started", item={"type": "commandExecution"})
            if turn["original_request"] == "cancel":
                continue
            notification("item/agentMessage/delta", itemId="final", delta="Fixture ")
            time.sleep(5)
            answer = "result from WSL"
        else:
            assert "front desk" in developer
            assert "COMMON-FIXTURE" in developer and "FRONT-FIXTURE" in developer
            assert "COMMAND-FIXTURE" not in developer
            answer = "Front desk: " + turn["handoff"]
        notification("item/agentMessage/delta", itemId="final", delta=answer)
        notification("turn/completed", turn={"id": "turn", "status": "completed"})
    elif method == "turn/interrupt":
        response(request)
        notification("turn/completed", turn={"id": "turn", "status": "interrupted"})
    else:
        raise AssertionError(method)
