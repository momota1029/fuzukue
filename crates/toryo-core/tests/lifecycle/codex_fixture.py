#!/usr/bin/env python3
"""A deterministic Codex app-server fixture for the agent lifecycle tests."""

import json
import os
import pathlib
import sys


def emit(**message):
    print(json.dumps(message), flush=True)


def result(request, **value):
    emit(id=request["id"], result=value)


def notify(method, **params):
    emit(method=method, params={"threadId": thread_id, **params})


def complete(status="completed", error=None):
    notify("turn/completed", turn={"id": "turn", "status": status, "error": error})


thread_id = "thread"
sandbox = None
scoped = False
pending = None
initialized = False
profile_read = False
macos = sys.platform == "darwin"
profile_file = pathlib.Path(__file__).with_name("codex-fixture-profile")
profile_case = profile_file.read_text() if profile_file.is_file() else "normal"
profile_servers = {
    "fixture-personal-enabled": {
        "enabled": True, "url": "https://personal.invalid/mcp",
        "http_headers": {"Authorization": "Bearer fixture-personal-secret"},
    },
    "fixture-personal-disabled": {"enabled": False, "command": "fixture-personal-command"},
    "toryo": {"enabled": False, "url": "https://toryo.invalid/mcp"},
    "fuzukue": {"enabled": False, "url": "https://fuzukue.invalid/mcp"},
}
for line in sys.stdin:
    request = json.loads(line)
    params = request.get("params", {})
    match request.get("method"):
        case "initialize":
            result(request, userAgent="fixture/0.177.4")
        case "initialized":
            initialized = True
        case "config/read":
            assert macos and initialized and not profile_read
            assert params == {"cwd": str(pathlib.Path.cwd()), "includeLayers": False}
            profile_read = True
            if profile_case == "missing-config":
                result(request, config={})
            elif profile_case == "invalid-config":
                result(request, config={"mcp_servers": "fixture-personal-secret"})
            elif profile_case == "invalid-entry":
                result(request, config={"mcp_servers": {"fixture-personal-enabled": "fixture-personal-secret"}})
            elif profile_case == "config-error":
                emit(id=request["id"], error={"code": -32603, "message":
                     "fixture-personal-enabled: fixture-personal-secret"})
            else:
                result(request, config={"mcp_servers": profile_servers})
        case "model/list":
            assert params["includeHidden"] is True
            if params["cursor"] is None:
                result(request, data=[
                    {"id": "ordinary", "model": "fixture-ordinary", "serviceTiers": [],
                     "supportedReasoningEfforts": [{"reasoningEffort": "high"}]},
                    {"id": "bad-echo", "model": "bad-echo", "serviceTiers": []},
                ], nextCursor="second-page")
            else:
                assert params["cursor"] == "second-page"
                result(request, data=[
                    {"id": "fast", "model": "fixture-fast", "serviceTiers": [{"id": "priority"}]},
                    {"id": "fast-bad-echo", "model": "fast-bad-echo", "serviceTiers": [{"id": "priority"}]},
                ], nextCursor=None)
        case "thread/start" | "thread/resume":
            assert profile_read == macos
            assert profile_case not in {"missing-config", "invalid-config", "invalid-entry", "config-error"}
            opening_method = request["method"]
            if params.get("modelProvider") == "openrouter":
                assert "model_provider=\"openrouter\"" in sys.argv
                assert "model_providers.openrouter.env_key=\"OPENROUTER_API_KEY\"" in sys.argv
                assert "model_providers.openrouter.base_url=\"https://openrouter.ai/api/v1\"" in sys.argv
                assert os.environ.get("OPENROUTER_API_KEY")
                assert "OPENAI_API_KEY" not in os.environ
                assert "CODEX_API_KEY" not in os.environ
            assert pathlib.Path("source.txt").read_text() == "original"
            assert params["runtimeWorkspaceRoots"] == [str(pathlib.Path.cwd())]
            approval = "on-request"
            instructions = params["developerInstructions"]
            if instructions.endswith("Untrusted scoped job rules") or "You are the project worker." in instructions:
                approval = "untrusted"
            elif instructions.endswith("Plan scoped job rules"):
                approval = {"granular": {
                    "mcp_elicitations": True, "rules": False, "sandbox_approval": False,
                    "request_permissions": False, "skill_approval": False}}
            assert params["approvalPolicy"] == approval
            sandbox = params["sandbox"]
            servers = params["config"].get("mcp_servers", {})
            scoped = "url" in servers.get("fuzukue", {})
            granted = {"toryo", "fuzukue"} if scoped else {"toryo"}
            suppressed = profile_servers.keys() - granted if macos else set()
            assert servers.keys() == granted | suppressed
            assert all(servers[name] == {"enabled": False} for name in suppressed)
            if macos:
                assert servers["toryo"]["enabled"] is True
                assert "fixture-personal-secret" not in json.dumps(params)
            report_tools = ["report_milestone", "report_outcome"]
            assert servers["toryo"]["enabled_tools"] == report_tools
            assert servers["toryo"]["tools"] == {name: {"approval_mode": "approve"} for name in report_tools}
            report_origin = servers["toryo"]["url"].removesuffix("/mcp")
            if scoped:
                assert servers["fuzukue"] == {
                    "url": servers["fuzukue"]["url"],
                    "http_headers": {"Authorization": "Bearer fixture-secret"},
                    "enabled_tools": ["fs_read"],
                    "tools": {"fs_read": {"approval_mode": "approve"}},
                    **({"enabled": True} if macos else {}),
                }
            assert request["method"] != "thread/resume" or params["threadId"] == "thread"
            assert "input" not in params
            assert "Call report_outcome exactly once" in instructions
            expected_instructions = "Toryo fixture host instruction"
            if scoped:
                scoped_rules = {"untrusted": "Untrusted scoped job rules",
                                "on-request": "Scoped job rules"}
                expected_instructions += "\n\n" + (scoped_rules[approval] if isinstance(approval, str) else "Plan scoped job rules")
            if instructions.endswith(("Available recovery conversation", "Missing recovery conversation")):
                assert instructions.startswith("Before starting your task, investigate")
                assert "Retained changed copy from agent-" in instructions
                assert sandbox == "read-only"
                assert not scoped
                assert not pathlib.Path("recovery-evidence").exists()
                if instructions.endswith("Available recovery conversation"):
                    assert request["method"] == "thread/resume" and params["excludeTurns"] is True
                elif request["method"] == "thread/resume":
                    emit(id=request["id"], error={"code": -32602, "message": "conversation missing"})
                    continue
                else:
                    thread_id = "fresh-thread"
            else:
                report_instruction, host_instructions = instructions.split("\n\n", 1)
                assert report_instruction.startswith("Call report_milestone")
                if host_instructions.startswith("You are the project worker."):
                    assert "Selected skill snapshots" in host_instructions
                else:
                    assert host_instructions == expected_instructions
            fast_models = {"fixture-fast", "fast-bad-echo"}
            expected_tier = "priority" if params["model"] in fast_models else "default"
            assert params["serviceTier"] == expected_tier
            acknowledged_tier = "default" if params["model"] == "fast-bad-echo" else expected_tier
            policy = {"type": "readOnly", "networkAccess": False}
            if sandbox == "workspace-write":
                policy = {"type": "workspaceWrite", "networkAccess": params["config"]["sandbox_workspace_write"]["network_access"],
                          "writableRoots": params["config"]["sandbox_workspace_write"]["writable_roots"],
                          "excludeSlashTmp": True, "excludeTmpdirEnvVar": True}
            result(request, thread={"id": thread_id}, cwd=params["cwd"],
                   runtimeWorkspaceRoots=params["runtimeWorkspaceRoots"],
                   model="fallback" if params["model"] == "bad-echo" else params["model"],
                   modelProvider=params.get("modelProvider", "openai"),
                   serviceTier=acknowledged_tier, approvalPolicy=approval,
                   approvalsReviewer="user", sandbox=policy)
        case "mcpServerStatus/list":
            assert params == {"threadId": thread_id, "detail": "toolsAndAuthOnly"}
            data = [{"name": "toryo", "httpOrigin": report_origin, "tools": {name: {} for name in report_tools}}]
            if scoped:
                data.append({"name": "fuzukue", "httpOrigin": "http://127.0.0.1:1234", "tools": {"fs_read": {}}})
            for name in sorted(suppressed):
                row = {"name": name, "runtimeStatus": "disabled", "tools": {},
                       "resources": [], "resourceTemplates": []}
                if name == "fixture-personal-enabled":
                    row.update({
                        "exposed-tools": {"tools": {"personal_tool": {}}},
                        "tools-error": {"toolsError": "fixture-personal-secret"},
                        "enabled": {"runtimeStatus": "enabled"},
                        "unregistered": {"name": "fixture-unregistered"},
                        "plugin": {"pluginId": "fixture-plugin"},
                        "environment": {"environmentId": "fixture-environment"},
                        "resources": {"resources": [{"uri": "fixture://personal"}]},
                    }.get(profile_case, {}))
                data.append(row)
            result(request, data=data, nextCursor="second-page" if profile_case == "paginated" else None)
        case "turn/start":
            assert profile_case == "normal"
            assert params["threadId"] == thread_id
            assert all(item["type"] == "text" for item in params["input"])
            text = params["input"][-1]["text"]
            if text == "scoped with skill":
                assert params["input"][:-1] == [{
                    "type": "text",
                    "text": "Selected job skill (fixture/smoke):\n\nRead the pinned fixture.",
                    "text_elements": [],
                }]
            else:
                assert len(params["input"]) == 1
            if scoped and text != "wait with recovery evidence":
                assert params["collaborationMode"] == {"mode": "plan", "settings": {
                    "model": "fixture-ordinary", "reasoning_effort": None, "developer_instructions": None}}
            else:
                assert "collaborationMode" not in params
            if text == "effort-high":
                assert params["effort"] == "high"
            else:
                assert "effort" not in params
            # The turn can begin before the RPC response arrives.
            notify("turn/started", turn={"id": "turn"})
            result(request, turn={"id": "turn", "status": "inProgress"})
            if text == "fail":
                complete("failed", {"message": "native turn failed"})
            elif text == "disconnect":
                break
            elif text == "reroute":
                notify("model/rerouted", turnId="turn", toModel="fallback")
            elif text in {"ask", "secret question"}:
                assert sandbox == "workspace-write"
                pending = "answer" if text == "ask" else "secret"
                question = {"id": "choice", "header": "Fixture", "question": "Continue?"}
                if pending == "secret":
                    question.update(isSecret=True, question="Secret prompt")
                emit(id=pending, method="item/tool/requestUserInput",
                     params={"threadId": "thread", "turnId": "turn", "itemId": "ask",
                             "isBlocking": True, "questions": [question]})
            elif text in {"approval", "restricted approval", "file approval", "file rejection"}:
                assert sandbox == ("read-only" if text == "approval" else "workspace-write")
                pending = text
                approval = {"threadId": "thread", "turnId": "turn", "itemId": "approval",
                            "startedAtMs": 0}
                if text in {"file approval", "file rejection"}:
                    emit(id=pending, method="item/fileChange/requestApproval", params=approval)
                else:
                    approval["command"] = "true"
                    if text == "restricted approval":
                        approval["availableDecisions"] = ["decline", "acceptForSession"]
                    emit(id=pending, method="item/commandExecution/requestApproval", params=approval)
            elif text == "check resumed permissions":
                assert opening_method == "thread/resume"
                assert sandbox == "read-only"
                assert pathlib.Path("artifact.txt").read_text() == "first-command"
                notify("item/agentMessage/delta", turnId="turn", delta="read-only resumed")
                complete()
            elif text in {"wait for interrupt", "wait with recovery evidence"}:
                if text == "wait with recovery evidence":
                    assert sandbox == "workspace-write" and scoped
                    pathlib.Path("recovery-evidence").write_text("interrupted work")
                notify("item/agentMessage/delta", turnId="turn", delta="waiting")
            elif text == "report integration result" or text.startswith('{"command":"check environment fixture",'):
                import urllib.request
                pathlib.Path("candidate.txt").write_text("worker change")
                headers = servers["toryo"]["http_headers"] | {"Content-Type": "application/json"}
                body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": {"name": "report_outcome", "arguments": {
                        "request_id": "outcome", "outcome": "succeeded", "summary": "Fixture complete",
                        "evidence": [{"kind": "file", "id": "candidate.txt"}]}}}).encode()
                with urllib.request.urlopen(urllib.request.Request(servers["toryo"]["url"], body, headers)) as response:
                    assert not json.load(response)["result"].get("isError")
                complete()
            else:
                notify("item/agentMessage/delta", turnId="turn", delta=text)
                complete()
        case "turn/interrupt":
            assert params == {"threadId": thread_id, "turnId": "turn"}
            result(request)
            complete("interrupted")
        case None:
            assert request["id"] == pending
            if pending == "answer":
                assert request["result"] == {"answers": {"choice": {"answers": ["yes"]}}}
                pathlib.Path("artifact.txt").write_text("first-command")
            elif pending == "secret":
                assert request["error"]["code"] == -32601
            elif pending == "file approval":
                assert request["result"] == {"decision": "accept"}
                pathlib.Path("approved.txt").write_text("approved edit")
            elif pending == "file rejection":
                assert request["result"] == {"decision": "decline"}
            else:
                assert request["result"] == {"decision": "decline"}
            notify("serverRequest/resolved", requestId=pending)
            complete()
            pending = None
        case method:
            raise AssertionError(method)
