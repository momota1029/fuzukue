#!/usr/bin/env python3
"""Exercise the resident desk over the real server socket with local CLI fixtures."""

from concurrent.futures import ThreadPoolExecutor
import base64
import json
import os
from pathlib import Path
import shlex
import shutil
import signal
import socket
import sqlite3
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from urllib.request import Request, urlopen

sys.dont_write_bytecode = True
from restart_client import recv, replay, request, send, terminal


def codex_fixture():
    # The live process keeps the sibling path from its own installation.
    helper = Path("mock-codex").resolve().with_name("codex-code-mode-host")
    state_file = Path("mock-codex.json")
    state = json.loads(state_file.read_text()) if state_file.exists() else {}
    held = {}
    pending_title = None
    approvals = {}
    mcp_threads = set()
    memory_threads = {}
    tiers = {}
    sequence = 0

    def emit(**message):
        print(json.dumps(message), flush=True)

    def answer(thread, turn, text, status="completed"):
        if text is not None:
            emit(method="item/completed", params={
                "threadId": thread, "turnId": turn,
                "item": {"id": "final", "type": "agentMessage", "text": text},
            })
        emit(method="turn/completed", params={
            "threadId": thread, "turn": {"id": turn, "status": status},
        })

    def call_tool(thread, name, /, expect_error=False, **arguments):
        memory = memory_threads[thread]
        body = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": name, "arguments": arguments}}
        headers = {**memory["http_headers"], "Content-Type": "application/json"}
        with urlopen(Request(memory["url"], json.dumps(body).encode(), headers), timeout=5) as response:
            result = json.load(response)["result"]
        if len(sys.argv)==4 and sys.argv[1]=="--fixture" and sys.argv[3]=="--live-ui":
            # Only fixture operation names and enumerated receipts, never payloads.
            with (Path(sys.argv[2]).parent / "ui-actions.log").open("a") as log:
                if arguments.get("request_id","").startswith("guard-"):
                    print(arguments["action"], "blocked" if result["isError"] else "unexpected", file=log)
                else:
                    print(arguments.get("action", name), "rejected" if result["isError"] else "ok", file=log)
        assert result["isError"] == expect_error, result
        if expect_error:
            return
        return json.loads(result["content"][0]["text"])

    for line in sys.stdin:
        message = json.loads(line)
        method, params = message.get("method"), message.get("params", {})
        if method == "initialized":
            continue
        identifier = message["id"]
        if method is None:
            thread, turn = approvals.pop(identifier)
            result = message["result"]
            action = result["action"]
            assert result["content"] == ({} if action == "accept" else None)
            answer(thread, turn, action)
            continue
        if method == "initialize":
            result = {"userAgent": "fixture"}
        elif method == "account/rateLimits/read":
            result = {}
        elif method == "account/read":
            assert params == {"refreshToken": False}
            result = {"account": {"type": "chatgpt"} if not Path("codex-signed-out").exists() else None}
        elif method == "model/list":
            assert params["includeHidden"] is False
            model = "fixture-front" if params["cursor"] is None else "fixture-consult"
            result = {"data": [{
                "model": model, "displayName": "Fixture Codex" if params["cursor"] is None else "Fixture Consult",
                "serviceTiers": [{"id": "priority"}] if model == "fixture-consult" else [],
                "supportedReasoningEfforts": [{"reasoningEffort": effort} for effort in ("low", "high")],
            }], "nextCursor": "next-page" if params["cursor"] is None else None}
        elif method == "config/read":
            Path("app-server.pid").write_text(str(os.getpid()))
            result = {"config": {"mcp_servers": {"registered": {}}}}
        elif method == "thread/start" and params["model"] == "fixture-chat-title":
            assert params["ephemeral"] and params["approvalPolicy"] == "never"
            assert params["config"]["mcp_servers"] == {"registered": {"enabled": False}}
            thread = f"{os.getpid()}-{len(state)}"
            state[thread] = [params["model"], None]
            result = {
                "thread": {"id": thread}, "model": params["model"], "modelProvider": "fixture-provider",
                "cwd": params["cwd"], "runtimeWorkspaceRoots": params["runtimeWorkspaceRoots"],
                "approvalPolicy": "never", "sandbox": {"type": "readOnly", "networkAccess": False},
            }
        elif method == "thread/start" and params["ephemeral"] and params["model"] == "fixture-consult":
            assert params["serviceTier"] == "priority" and params["sandbox"] == "read-only"
            assert "fuzukue_memory" not in params["config"]["mcp_servers"]
            thread = f"consult-{len(state)}"
            state[thread] = [params["model"], params["config"]["model_reasoning_effort"]]
            tiers[thread] = params["serviceTier"]
            result = {
                "thread": {"id": thread}, "model": params["model"], "modelProvider": "fixture-provider",
                "reasoningEffort": state[thread][1], "serviceTier": tiers[thread],
                "cwd": params["cwd"], "runtimeWorkspaceRoots": params["runtimeWorkspaceRoots"],
                "approvalPolicy": params["approvalPolicy"], "sandbox": {"type": "readOnly", "networkAccess": False},
            }
        elif method in {"thread/start", "thread/resume"}:
            configured = params["config"]["mcp_servers"].copy()
            approval_server = configured.pop("approval_fixture", None)
            memory = configured.pop("fuzukue_memory")
            assert memory["enabled"] is True
            assert memory["url"].startswith("http://127.0.0.1:")
            expected_tools = {
                "memory_save", "memory_list", "memory_read", "memory_update",
                "memory_delete", "memory_condense", "memory_restore", "memo_read", "memo_search",
                "delegate", "start_job", "list_jobs", "job_status", "running_work_status", "message_worker",
                "answer_worker", "cancel_job", "push", "retry_integration",
                "todo_list", "todo_add", "todo_edit", "todo_set_state", "todo_set_spec", "todo_remove",
                "consult", "workspace_list", "workspace_read", "workspace_search", "workspace_git", "open_paper", "open_file", "ui_catalog", "ui_state", "ui_action",
                "yumark_app_view", "yumark_app_call",
            }
            if os.name == "posix":
                expected_tools.add("folder_grants")
            assert set(memory["tools"]) == expected_tools, sorted(memory["tools"])
            assert "Save a useful durable fact" in params["developerInstructions"]
            assert "ui_catalog" in params["developerInstructions"]
            assert "proactively use open_paper" in params["developerInstructions"]
            assert configured == {"registered": {"enabled": False}}
            assert params["config"]["thread_unload_delay_secs"] == 0
            assert params["sandbox"] in {"read-only", "workspace-write", "danger-full-access"}
            if approval_server is not None:
                assert approval_server == {"command": "mock-mcp", "enabled": True}
            assert params["approvalPolicy"] in ("untrusted", "on-request", {"granular": {
                "mcp_elicitations": True, "rules": False, "sandbox_approval": False,
                "request_permissions": False, "skill_approval": False,
            }})
            assert params["approvalsReviewer"] == "user"
            assert Path(params["cwd"]) == Path.cwd()
            assert "RESIDENT-FIXTURE" in Path("AGENTS.md").read_text(encoding="utf-8")
            assert "RESIDENT-FIXTURE" in params["developerInstructions"]
            model_and_effort = [params["model"], params["config"]["model_reasoning_effort"]]
            thread = params.get("threadId")
            if thread is None:
                thread = f"{os.getpid()}-{len(state)}"
                state[thread] = model_and_effort
                state_file.write_text(json.dumps(state))
            elif thread not in state:
                emit(id=identifier, error={"code": -1, "message": "Missing rollout"})
                continue
            assert state[thread] == model_and_effort
            tier = params["serviceTier"]
            assert tier == "default" or (tier == "priority" and params["model"] == "fixture-consult")
            tiers[thread] = tier
            if approval_server is not None:
                mcp_threads.add(thread)
            memory_threads[thread] = memory
            result = {
                "thread": {"id": thread}, "model": params["model"], "modelProvider": "fixture-provider",
                "reasoningEffort": model_and_effort[1],
                "serviceTier": "default" if Path("wrong-tier").exists() else tier,
                "cwd": params["cwd"], "runtimeWorkspaceRoots": params["runtimeWorkspaceRoots"],
                "approvalPolicy": params["approvalPolicy"], "sandbox": {
                    "type": {"read-only": "readOnly", "workspace-write": "workspaceWrite",
                             "danger-full-access": "dangerFullAccess"}[params["sandbox"]],
                    "networkAccess": False,
                },
            }
        elif method == "mcpServerStatus/list":
            result = {"data": [{"name": "registered", "runtimeStatus": "disabled", "tools": {}}]}
            if params["threadId"] in mcp_threads:
                result["data"].append({"name": "approval_fixture", "tools": {}})
        elif method == "thread/compact/start":
            thread = params["threadId"]
            assert params == {"threadId": thread} and thread in memory_threads
            with Path("compactions").open("a") as log:
                print(thread, file=log)
            mode = Path("compact-mode").read_text()
            if mode == "unsupported":
                emit(id=identifier, error={"code": -32601, "message": "Method not found"})
                continue
            turn = "compaction"
            scope = {"threadId": thread, "turnId": turn}
            # Notifications can arrive before the start acknowledgement.
            emit(method="turn/started", params={"threadId": thread, "turn": {"id": turn}})
            emit(id=identifier, result={})
            if mode == "hold":
                wait_for_stream_release("compaction")
            if mode != "missing":
                emit(method="item/completed", params=dict(scope, item={"id": "summary", "type": "contextCompaction"}))
            if mode != "unknown":
                emit(method="thread/tokenUsage/updated", params=dict(scope,
                     tokenUsage={"last": {"totalTokens": 18000}, "modelContextWindow": 100000}))
            emit(method="thread/tokenUsage/updated", params=dict(scope, turnId="other",
                 tokenUsage={"last": {"totalTokens": 1}, "modelContextWindow": 100000}))
            answer(thread, turn, None, "failed" if mode == "error" else "completed")
            continue
        elif method == "turn/start":
            thread = params["threadId"]
            assert params["serviceTier"] == tiers.get(thread, "default")
            if thread.startswith("consult-"):
                assert params["input"][0]["text"] == "Fixture consult ASAP" and params["serviceTier"] == "priority"
                emit(id=identifier, result={"turn": {"id": "consult", "status": "inProgress"}})
                answer(thread, "consult", "Priority consultation")
                continue
            received = json.loads(params["input"][0]["text"])
            original = received.get("original_request", received.get("event_text", ""))
            with Path("desk-inputs").open("a") as log:
                print(original or "<follow-up>", file=log)
            if original == "lost-ack":
                os._exit(9)
            assert params["effort"] == state[thread][1]
            sequence += 1
            turn = f"turn-{sequence}"
            emit(id=identifier, result={"turn": {"id": turn, "status": "inProgress"}})
            if original.startswith("upgrade-"):
                assert thread in memory_threads
                try:
                    version = subprocess.check_output([helper], text=True).strip()
                except FileNotFoundError as error:
                    held[thread] = turn, "missing-helper"
                    emit(method="error", params={"threadId": thread, "turnId": turn,
                         "error": {"message": str(error)}})
                    answer(thread, turn, "Unreliable reply after helper failure")
                else:
                    answer(thread, turn, version)
                continue
            if original == "interrupted":
                # A late answer and even a partial result from the current
                # turn must not become the reply to a failed request.
                answer(thread, f"turn-{sequence - 1}", "Earlier answer")
                answer(thread, turn, "Incomplete answer", "interrupted")
                continue
            if original == "parallel-a":
                emit(method="thread/tokenUsage/updated", params={"threadId": thread, "turnId": turn,
                     "tokenUsage": {"last": {"totalTokens": 91000}, "modelContextWindow": 100000}})
            if original == "Stream Codex":
                for delta in ("Hello", " from Codex"):
                    emit(method="item/agentMessage/delta", params={
                        "threadId": thread, "turnId": turn, "itemId": "final", "delta": delta,
                    })
                wait_for_stream_release("codex")
                answer(thread, turn, "Hello from Codex")
                continue
            if state[thread][0] == "fixture-chat-title":
                if received.get("user") == "Mention observations.pdf":
                    answer(thread, turn, "Observations")
                    continue
                assert received == {"user": "Explain the Moon", "assistant": "Explain the Moon"}, received
                with Path("title-requests.jsonl").open("a") as log:
                    print(json.dumps(received), file=log)
                pending_title = thread, turn
                continue
            if original == "Explain the tides":
                assert pending_title is not None
                answer(thread, turn, original)
                answer(*pending_title, "The Moon")
                pending_title = None
                continue
            if event := received.get("worker_event"):
                assert received["request_source"] == "worker_event"
                assert "original_request" not in received
                answer(thread, turn, "Worker update: " + event["status"] + " " + event["text"])
                continue
            if original == "Fixture consult ASAP":
                # Keep consuming native calls while the same resident CLI handles consultation.
                def consult(parent, current, question):
                    advice = call_tool(parent, "consult", question=question)
                    answer(parent, current, json.dumps(advice))
                threading.Thread(target=consult, args=(thread, turn, original)).start()
                continue
            if original.startswith("Fixture audit ") and sys.argv[3:] == ["--live-ui"]:
                import desktop_mcp
                scene = original.split()[-1]
                try:
                    if scene.startswith("app_"):
                        assert received["request_source"] == "user"
                        assert received["original_request"] == f"Fixture audit {scene}"
                        assert not received.get("attachments") and "document" not in received
                        assert "document_edit" not in received and len(params["input"]) == 1
                    desktop_mcp.run(scene, Path(sys.argv[2]),
                                    lambda name, /, **args: call_tool(thread, name, **args))
                except Exception as error:
                    import traceback
                    where = traceback.extract_tb(error.__traceback__)
                    lines = [frame.lineno for frame in where if frame.filename.endswith("desktop_mcp.py")]
                    (Path(sys.argv[2]).parent / f"failed-{scene}").write_text(f"{type(error).__name__} at {lines}")
                # Leave enough real transcript rows for line scrolling on the
                # next turn, even on the largest headless viewport.
                if scene == "reading":
                    answer(thread, turn, "\n".join(f"Observation {i}" for i in range(80)))
                else:
                    answer(thread, turn, "Desktop fixture completed.")
                continue
            if original.startswith("Fixture modal "):
                # Exercise every catalog entry on the real connection with a modal active.
                # Partition the catalog across turns to respect the normal request limit.
                group=int(original.split()[-1])
                catalog=call_tool(thread,"ui_catalog")["actions"]
                assert len(catalog)<=360
                if group==0:
                    assert call_tool(thread,"open_paper",path="observations.pdf")["requested"]
                    call_tool(thread,"open_paper",path="observations.pdf",expect_error=True)
                # After the previous modal closes, wait for the sending tab to
                # finish activating before asking for a new document handle.
                for attempt in range(40):
                    state = call_tool(thread, "ui_state")
                    if not state["blocked"] and (group == 0 or any(
                            tab["source"] and tab["active"] for tab in state["tabs"])):
                        try:
                            opened = call_tool(thread, "open_file", path="model.rs",
                                               request_id=f"modal-doc-{attempt}")
                            break
                        except AssertionError as error:
                            receipt = json.loads(error.args[0]["content"][0]["text"])
                            if receipt["status"] != "busy":
                                raise
                    time.sleep(.05)
                else:
                    raise AssertionError("Modal setup stayed busy")
                doc=next(t["tab"] for t in opened["tabs"] if t["active"] and t["kind"]=="document")
                state=call_tool(thread,"ui_action",action="settings_open",request_id="modal")
                assert state["status"]=="confirmation" and state["blocked"]
                for i,entry in enumerate(catalog[group::3]):
                    args={key: {"tab":doc, "text":"guard", "query":"guard"}.get(key,1) for key in entry["required"]}
                    if entry["action"]=="files_path":
                        args["query"]=str(Path(sys.argv[2]))
                    call_tool(thread,"ui_action",request_id=f"guard-{i}",action=entry["action"],expect_error=True,**args)
                assert call_tool(thread,"ui_state")["blocked"]
                (Path(sys.argv[2]).parent/f"guard-{group}").touch()
                answer(thread,turn,"Blocked actions checked.")
                continue
            if original in ("Fixture live UI", "Fixture extended UI", "Fixture plan UI"):
                from time import sleep
                actions = call_tool(thread, "ui_catalog")["actions"]
                assert any(a["action"] == "editor_select" for a in actions)
                state = call_tool(thread, "ui_state")
                assert any(t["source"] and t["active"] for t in state["tabs"]), state
                def settled(predicate):
                    for _ in range(125):
                        value = call_tool(thread, "ui_state")
                        if not value["blocked"] and predicate(value):
                            return value
                        sleep(0.04)
                    raise AssertionError(value)

                def live_request(tool, **args):
                    # A tab refresh can start between ui_state and the next call.
                    # Only a definite busy receipt permits a new request. Reuse
                    # the successful open's exact arguments for the replay check.
                    for attempt in range(5):
                        try:
                            receipt = call_tool(thread, tool, **args)
                        except AssertionError as error:
                            if original != "Fixture live UI" or attempt == 4:
                                raise
                            rejected = json.loads(error.args[0]["content"][0]["text"])
                            if rejected["status"] != "busy":
                                raise
                            settled(lambda _: True)
                            args["request_id"] = f"after-busy-{rejected['sequence']}"
                        else:
                            if tool == "open_file":
                                assert call_tool(thread, tool, **args) == receipt
                            return receipt

                def act(action, key=None, **args):
                    return live_request("ui_action", request_id=key or action, action=action, **args)

                source = next(t["tab"] for t in state["tabs"] if t["source"])
                def ready(action, **args):
                    for i in range(16):
                        try:
                            return act(action, f"{action}_{i}", **args)
                        except AssertionError:
                            sleep(0.12)
                    raise AssertionError(action)

                if original == "Fixture plan UI":
                    # A separate turn has its own handles and request budget. Leave
                    # real drafts in the fixture to test protection when navigating.
                    def document(name):
                        result=call_tool(thread,"open_file",path=name)
                        assert result["status"]=="applied"
                        return next(t["tab"] for t in result["tabs"] if t["active"] and t["kind"]=="document")
                    pdf=document("observations.pdf")
                    assert act("research_pin",tab=pdf)["status"]=="applied"
                    listing=act("file_folder",tab=pdf)
                    files=next(t["tab"] for t in listing["tabs"] if t["active"] and t["kind"]=="files")
                    preview=ready("files_preview",tab=files,query="observations.pdf")
                    reader=next(t["tab"] for t in preview["tabs"] if t["active"] and t["kind"]=="files")
                    assert ready("reading_jump",tab=reader,line=1)["status"]=="applied"
                    assert act("reading_slides",tab=reader)["status"]=="applied"
                    assert act("slides_quote",tab=reader,line=1)["status"]=="applied"
                    hidden=act("files_close_preview",tab=reader)
                    files=next(t["tab"] for t in hidden["tabs"] if t["active"] and t["kind"]=="files")
                    talk=act("files_preview","talk",tab=files,query="talk.tex")
                    deck=next(t["tab"] for t in talk["tabs"] if t["active"] and t["kind"]=="files")
                    assert ready("reading_slides",tab=deck)["status"]=="applied"
                    assert act("slides_beamer",tab=deck)["status"]=="applied"
                    assert act("slides_edit",tab=deck)["status"]=="applied"
                    assert act("slides_text",tab=deck,text="Local slide")["status"]=="confirmation"
                    call_tool(thread,"ui_action",action="tab_close",tab=deck,request_id="keep-slide",expect_error=True)
                    block=document("block.md")
                    assert act("editor_preview",tab=block)["status"]=="applied"
                    assert act("markdown_edit",tab=block,line=1)["status"]=="confirmation"
                    act("tab_focus",tab=source)
                    settled(lambda v:any(t["source"] and t["active"] for t in v["tabs"]))
                    assert act("workspace_home")["window"]["research"]
                    settled(lambda v: v["window"]["research"])
                    assert act("research_group_create", text="Test plan")["status"]=="applied"
                    assert act("research_group_name", line=1, text="Observations")["status"]=="applied"
                    assert act("research_step",line=1,query="down")["status"]=="applied"
                    assert act("research_move",line=1,column=1)["status"]=="applied"
                    assert act("research_move","move-second",line=2,column=1)["status"]=="applied"
                    assert act("plan_open", line=1)["status"]=="applied"
                    assert act("plan_material",line=1)["status"]=="applied"
                    assert act("plan_all_pdf")["status"]=="applied"
                    assert act("plan_field", line=1, text="Describe the observations")["status"]=="confirmation"
                    call_tool(thread, "ui_action", request_id="keep-goal", action="plan_field",
                              line=1, text="overwrite", expect_error=True)
                    answer(thread, turn, "Plan checks passed.")
                    continue
                if original == "Fixture extended UI":
                    root = Path(sys.argv[2])
                    env = "fixture-environment"
                    call_tool(thread, "open_file", workspace=env, path="model.rs", expect_error=True)
                    for path in ["../model.rs", ".env", "absent.rs"]:
                        call_tool(thread, "open_file", workspace=env, path=path, working_directory=str(root), expect_error=True)
                    receipt = call_tool(thread, "open_file", workspace=env, path="model.rs", working_directory=str(root), line=1)
                    assert receipt["status"]=="applied"
                    model=next(t["tab"] for t in receipt["tabs"] if t["active"] and t["kind"]=="document")
                    assert act("editor_find_ignore_case", tab=model, query="MAIN")["status"]=="applied"
                    assert act("editor_search_close", tab=model)["status"]=="applied"
                    assert act("tab_move", tab=model, line=1)["status"]=="applied"
                    assert act("tab_refresh")["status"]=="queued"
                    state=settled(lambda v:any(t["active"] and t["tab"]==model for t in v["tabs"]))
                    assert next(t["tab"] for t in state["tabs"] if not t["pinned"])==model
                    assert act("research_pin", tab=model)["status"]=="applied"
                    assert act("file_folder",tab=model)["status"]=="queued"
                    browser=next(t["tab"] for t in call_tool(thread,"ui_state")["tabs"] if t["kind"]=="files" and t["active"])
                    assert act("files_path",tab=browser,query=str(root/"Notes"))["status"]=="queued"
                    call_tool(thread,"ui_action",action="files_path",request_id="unsafe-dir",tab=browser,query="/dev",expect_error=True)
                    act("tab_close","env-close",tab=browser)
                    settled(lambda v:any(t["active"] and t["tab"]==model for t in v["tabs"]))
                    assert act("file_preview", tab=model)["status"]=="queued"
                    right=next(t["tab"] for t in call_tool(thread,"ui_state")["tabs"] if t["kind"]=="files_right")
                    assert ready("files_other_pane",tab=right)["status"]=="queued"
                    assert act("pane_close")["window"]["right"] is None
                    for name,options in [("observations.pdf",dict(page=1)),("paper.tex",{})]:
                        receipt=call_tool(thread, "open_file",path=name, **options)
                        assert receipt["status"]=="applied"
                        tab=next(t["tab"] for t in receipt["tabs"] if t["active"] and t["kind"]=="document")
                        if name.endswith(".pdf"):
                            rect=dict(page=1,column=1200,line=1700,end_column=4600,end_line=5100)
                            assert act("pdf_find",tab=tab,query="mean")["status"]=="queued"
                            assert ready("pdf_next_match",tab=tab)["status"]=="applied"
                            assert act("pdf_previous_match",tab=tab)["status"]=="applied"
                            assert ready("pdf_text",tab=tab,**rect)["status"]=="applied"
                            assert act("pdf_rect",tab=tab,**rect)["status"]=="applied"
                            assert act("file_reader",tab=tab)["status"]=="queued"
                            reader=next(t["tab"] for t in call_tool(thread,"ui_state")["tabs"] if t["kind"]=="files" and t["active"])
                            assert ready("reading_page",tab=reader,page=1)["status"]=="applied"
                            assert ready("reading_text",tab=reader,**rect)["status"]=="applied"
                            assert act("reading_rect",tab=reader,**rect)["status"]=="applied"
                            assert act("annotation_create",tab=reader,query="yellow")["status"]=="applied"
                            assert act("annotation_color",tab=reader,line=1,query="green")["status"]=="applied"
                            assert act("annotation_jump",tab=reader,line=1)["status"]=="applied"
                            assert act("reading_papers",tab=reader)["status"]=="applied"
                            for action in ["supplements_add_dialog","supplements_history","supplements_links","supplements_figure",
                                           "supplements_list","supplements_absent"]:
                                assert act(action,tab=reader)["status"]=="applied"
                            assert act("supplements_scan",tab=reader)["status"]=="queued"
                            assert ready("supplements_list",tab=reader)["status"]=="applied"
                            assert act("reading_papers","hide-papers",tab=reader)["status"]=="applied"
                            assert act("reading_slides",tab=reader)["status"]=="applied"
                            for action in ["slides_import_dialog","slides_blank","slides_edit","slides_box"]:
                                assert act(action,tab=reader)["status"]=="applied"
                            assert act("slides_select",tab=reader,line=1)["status"]=="applied"
                            assert act("slides_adjust",tab=reader,query="right",column=8)["status"]=="applied"
                            assert act("slides_change",tab=reader)["status"]=="applied"
                            assert act("slides_undo",tab=reader)["status"]=="applied"
                            assert act("slides_goto",tab=reader,page=1)["status"]=="applied"
                            assert act("slides_page",tab=reader,query="page")["status"]=="queued"
                            assert ready("slides_review",tab=reader)["status"]=="applied"
                            assert act("reading_slides","hide-slides",tab=reader)["status"]=="applied"
                            assert act("tab_close","close-reader",tab=reader)["status"]=="applied"
                            act("tab_focus","return-pdf",tab=tab)
                            settled(lambda v:any(t["active"] and t["tab"]==tab for t in v["tabs"]))
                            assert act("file_reader","open-again",tab=tab)["status"]=="queued"
                            reader=next(t["tab"] for t in call_tool(thread,"ui_state")["tabs"] if t["kind"]=="files" and t["active"])
                            assert ready("annotation_jump",tab=reader,line=1)["status"]=="applied"
                            draft=act("annotation_draft",tab=reader,text="Local annotation")
                            assert draft["status"]=="confirmation" and any(t["tab"]==reader and t["dirty"] for t in draft["tabs"])
                            call_tool(thread,"ui_action",action="tab_close",tab=reader,request_id="keep-note",expect_error=True)
                            call_tool(thread,"ui_action",action="files_close_preview",tab=reader,request_id="keep-reader",expect_error=True)
                        else:
                            assert act("editor_source",tab=tab)["status"]=="applied"
                            assert act("editor_preview",tab=tab)["status"]=="applied"
                            assert ready("tex_child",tab=tab,query="chapter.tex")["status"]=="applied"
                            assert act("tex_edit",tab=tab,line=1)["status"]=="applied"
                            assert act("tex_math",tab=tab,line=1)["status"]=="applied"
                            assert act("tex_output_pdf",tab=tab)["status"]=="queued"
                            for _ in range(300):
                                if (root.parent/"tex-ready").exists():
                                    break
                                sleep(0.05)
                            else:
                                raise AssertionError("PDF did not render")
                            assert act("file_preview","tex-preview",tab=tab)["status"]=="queued"
                            right=next(t["tab"] for t in call_tool(thread,"ui_state")["tabs"] if t["kind"]=="files_right")
                            assert ready("files_output_pdf",tab=right)["status"]=="queued"
                            settled(lambda v: any(t["active"] and t["tab"]==tab for t in v["tabs"]))
                    act("tab_focus",tab=source)
                    settled(lambda v:any(t["source"] and t["active"] for t in v["tabs"]))
                    assert act("menu_add")["window"]["menu"]
                    assert act("menu_create",query="memo_new")["status"]=="queued"
                    settled(lambda v:any(t["kind"]=="memo" and t["active"] for t in v["tabs"]))
                    assert act("memo_new")["status"]=="queued"
                    settled(lambda v:sum(t["kind"]=="memo" for t in v["tabs"])==2)
                    state=settled(lambda v:any(t["kind"]=="memo" and t["active"] for t in v["tabs"]))
                    memo=next(t["tab"] for t in state["tabs"] if t["kind"]=="memo" and t["active"])
                    assert act("memo_focus",tab=memo)["status"]=="applied"
                    assert act("memo_append",tab=memo,text="Fixture memo")["status"]=="queued"
                    settled(lambda v:any(t["tab"]==memo and not t["dirty"] for t in v["tabs"]))
                    [saved] = call_tool(thread, "memo_search", query="Fixture memo")["memos"]
                    memo_id = saved["id"]
                    act("tab_focus", "leave-memo", tab=source)
                    settled(lambda v:any(t["source"] and t["active"] for t in v["tabs"]))
                    act("memo_open", query=memo_id)
                    settled(lambda v:any(t["tab"]==memo and t["active"] for t in v["tabs"]))
                    act("tab_focus","return-from-memo",tab=source)
                    settled(lambda v:any(t["source"] and t["active"] for t in v["tabs"]))
                    assert act("research_questions")["window"]["research"]
                    settled(lambda v:v["window"]["research"])
                    assert ready("research_create",query="What changed?",text="First point")["status"]=="queued"
                    settled(lambda v:v["window"]["research"])
                    assert ready("research_edit",line=1,query="What changed?",text="Second point")["status"]=="queued"
                    settled(lambda v:v["window"]["research"])
                    assert ready("research_archive",line=1)["status"]=="queued"
                    settled(lambda v:v["window"]["research"])
                    for action in ["research_archive_view","research_current_view","research_resume","research_open","research_refresh","research_break"]:
                        ready(action)
                        settled(lambda v:v["window"]["research"])
                    assert ready("research_quote",text="Local test")["status"]=="applied"
                    act("tab_focus","return-from-research",tab=source)
                    settled(lambda v:any(t["source"] and t["active"] for t in v["tabs"]))
                    assert act("chat_draft",text="Local draft")["status"]=="applied"
                    assert act("chat_draft","append",text=" intact")["status"]=="applied"
                    answer(thread, turn, "Extended checks passed.")
                    continue

                for action in ["theme_dark","theme_light","notification_disable","notification_enable"]:
                    assert act(action)["status"]=="applied"
                for action in ["menu_file", "menu_view", "menu_connection"]:
                    assert act(action)["window"]["menu"]
                assert not act("menu_close")["window"]["menu"]
                assert act("menu_add")["window"]["menu"]
                assert not act("menu_close","close-add")["window"]["menu"]
                assert act("menu_view","choose-view")["window"]["menu"]
                assert act("menu_choose",query="references_open")["window"]["right"]=="references"
                assert act("sidebar_width",column=258)["status"]=="applied"
                assert act("pane_width",column=266)["status"]=="applied"
                assert act("font_select",query="ui",text="default",column=14)["status"]=="applied"
                assert act("usage_refresh")["status"]=="queued"
                assert act("inbox_open")["window"]["right"]=="inbox"
                visible = state["window"]["sidebar"]
                assert act("sidebar_toggle")["window"]["sidebar"] != visible
                assert act("sidebar_toggle", "restore-sidebar")["window"]["sidebar"] == visible
                assert act("chat_focus")["status"] == "applied"
                assert act("search_query", query="observations")["window"]["search"]
                settled(lambda v: v["window"]["search"])
                assert not act("search_toggle")["window"]["search"]
                for action, right in [("work_open", "progress"), ("desk_activity", "progress"), ("pane_close", None),
                                      ("history_open", "history"), ("references_open", "references"),
                                      ("pane_close", None)]:
                    receipt = act(action, action+str(state["sequence"]))
                    assert receipt["status"] == "applied" and receipt["window"]["right"] == right, receipt
                    state = receipt
                call_tool(thread, "ui_action", action="tab_close", request_id="source-close",
                          tab=next(t["tab"] for t in state["tabs"] if t["source"]), expect_error=True)
                for action in ["files_main", "files_right"]:
                    state = act(action)
                    target_kind = "files_right" if action == "files_right" else "files"
                    browser = next(t["tab"] for t in state["tabs"] if t["active"] and t["kind"] == target_kind)
                    assert act("files_refresh", action + "_refresh", tab=browser)["status"] == "queued"
                    assert act("files_roots", action + "_roots", tab=browser)["status"] == "queued"
                    if action=="files_main":
                        assert ready("files_environment",tab=browser,query="fixture-toryo")["status"]=="queued"
                    state = act("tab_close", action + "_close", tab=browser)
                    assert all(t["tab"] != browser for t in state["tabs"])
                    settled(lambda v: any(t["source"] and t["active"] for t in v["tabs"]))
                for path, options in [("model.rs", dict(line=1)), ("figure.png", {}),
                                      ("observations.pdf", dict(page=1)), ("観測.yu", dict(line=9, column=2))]:
                    receipt = live_request("open_file", path=path, **options)
                    assert receipt["status"] == "applied", receipt
                    if path == "model.rs":
                        source_tab = next(t["tab"] for t in receipt["tabs"] if t["active"])
                        assert act("file_folder", tab=source_tab)["status"] == "queued"
                        state = settled(lambda v: any(t["active"] and t["kind"] == "files" for t in v["tabs"]))
                        browser = next(t["tab"] for t in state["tabs"] if t["active"] and t["kind"] == "files")
                        assert act("files_column",tab=browser,query="size")["status"]=="applied"
                        assert act("files_width",tab=browser,query="modified",column=134)["status"]=="applied"
                        for action in ["files_sort_name", "files_sort_kind", "files_sort_size", "files_sort_modified"]:
                            assert act(action, tab=browser)["status"] == "applied"
                        for attempt in range(60):
                            try:
                                result = act("files_select", "select-"+str(attempt), tab=browser, query=path)
                                break
                            except AssertionError:
                                sleep(0.05)
                        else:
                            raise AssertionError("Could not select the opened file")
                        for action in ["files_first", "files_next", "files_last", "files_previous"]:
                            assert act(action, tab=browser)["status"] == "applied"
                        preview=act("files_preview",tab=browser,query="observations.pdf")
                        reader=next(t["tab"] for t in preview["tabs"] if t["kind"]=="files" and t["active"])
                        assert reader!=browser
                        call_tool(thread,"ui_action",action="tab_close",tab=browser,request_id="stale-preview",expect_error=True)
                        assert ready("reading_jump",line=1,tab=reader)["status"]=="applied"
                        assert act("reading_select",line=1,column=1,end_column=4,tab=reader)["status"]=="applied"
                        assert act("reading_term",query="算術平均",tab=reader)["status"]=="applied"
                        assert act("reading_panel",tab=reader)["status"]=="applied"
                        hidden=act("files_close_preview",tab=reader)
                        assert hidden["status"] == "applied"
                        browser=next(t["tab"] for t in hidden["tabs"] if t["kind"]=="files" and t["active"])
                        assert browser != reader
                        assert ready("files_enter",tab=browser,query="Notes")["status"]=="queued"
                        assert act("files_crumb",tab=browser,line=1)["status"]=="queued"
                        assert act("files_back",tab=browser)["status"]=="queued"
                        assert act("files_forward",tab=browser)["status"]=="queued"
                        act("tab_close", "close-list", tab=browser)
                        settled(lambda v: any(t["active"] and t["tab"] == source_tab for t in v["tabs"]))
                    if path == "figure.png":
                        image = next(t["tab"] for t in receipt["tabs"] if t["active"])
                        call_tool(thread, "ui_action", request_id="background-edit", action="editor_undo",
                                  tab=source_tab, expect_error=True)
                        act("tab_focus", tab=source_tab)
                        settled(lambda v: any(t["active"] and t["tab"] == source_tab for t in v["tabs"]))
                        assert act("tab_close", "clean-close", tab=image)["status"] == "queued"
                        settled(lambda v: all(t["tab"] != image for t in v["tabs"]))
                        assert act("tab_restore")["status"] == "queued"
                        settled(lambda v: len(v["tabs"]) == len(receipt["tabs"]))
                        call_tool(thread, "ui_action", request_id="old-handle", action="tab_focus",
                                  tab=image, expect_error=True)
                    if path.endswith(".pdf"):
                        pdf = next(t["tab"] for t in receipt["tabs"] if t["active"])
                        # Finish at 100% so the two-page fixture has an unambiguous
                        # topmost page when the next/previous checks run.
                        for action in ["pdf_zoom_in", "pdf_zoom_out", "pdf_fit_width", "pdf_fit_page", "pdf_reset"]:
                            result = act(action, tab=pdf)
                            assert result["status"] == "applied", result
                        for action in ["pdf_search_toggle", "pdf_select_toggle", "pdf_area_toggle"]:
                            assert act(action, tab=pdf)["status"] == "applied"
                            assert act(action, action + "_off", tab=pdf)["status"] == "applied"
                        assert act("pdf_next",tab=pdf,key="next-ok")["status"]=="applied"
                        assert act("pdf_previous",tab=pdf)["status"]=="applied"
                        assert act("pdf_page", tab=pdf, page=1)["status"] == "applied"
                        call_tool(thread, "ui_action", request_id="bounds", action="pdf_page", tab=pdf,
                                  page=9999, expect_error=True)
                        call_tool(thread, "ui_action", request_id="bounds", action="pdf_page", tab=pdf,
                                  page=1, expect_error=True)
                call_tool(thread, "ui_action", request_id="wrong", action="pdf_next", tab=pdf, expect_error=True)
                current = next(t["tab"] for t in receipt["tabs"] if t["active"])
                assert act("yumark_toggle",tab=current)["status"]=="queued"
                for action, extra in [("editor_select_all", {}), ("editor_goto", dict(line=1, column=1)),
                                      ("editor_find", dict(query="明るさ")), ("editor_next", {}), ("editor_previous", {}), ("editor_search_close", {}),
                                      ("editor_select", dict(line=9, column=1, end_line=9, end_column=4)),
                                      ("tab_pin", {})]:
                    receipt = act(action, tab=current, **extra)
                    assert receipt["status"] == ("queued" if action == "tab_pin" else "applied"), receipt
                for _ in range(100):
                    state = call_tool(thread, "ui_state")
                    if any(t["tab"] == current and t["pinned"] for t in state["tabs"]):
                        break
                    sleep(0.04)
                else:
                    raise AssertionError(state)
                if (Path(sys.argv[2]).parent/"render-yumark").exists():
                    for _ in range(300):
                        if (Path(sys.argv[2]).parent/"yumark-ready").exists():
                            break
                        sleep(0.05)
                    else:
                        raise AssertionError("No rendered Yumark page")
                    assert ready("yumark_page",tab=current,page=1)["status"]=="applied"
                    assert act("yumark_zoom",tab=current)["status"]=="applied"
                    act("yumark_zoom","fit",tab=current)
                answer(thread, turn, "Live UI checks passed.")
                continue
            if original == "Fixture discuss observations":
                call_tool(thread, "open_paper", expect_error=True, path="../observations.pdf")
                call_tool(thread, "open_paper", expect_error=True, path="missing.pdf")
                call_tool(thread, "open_paper", expect_error=True, workspace="unknown", path="observations.pdf")
                call_tool(thread, "open_paper", expect_error=True, thread_id="other", path="observations.pdf")
                request = call_tool(thread, "open_paper", workspace="fixture-toryo", path="observations.pdf")
                assert request["requested"]
                call_tool(thread, "open_paper", expect_error=True, path="observations.pdf")
                answer(thread, turn, "See the observations on the first page.")
                continue
            if original.startswith("Fixture consult "):
                result = call_tool(thread, "consult", question=original)
                answer(thread, turn, json.dumps(result))
                continue
            if original == "Fixture running work in Japanese":
                result = call_tool(thread, "running_work_status", language="ja")
                assert result["language"] == "ja", result
                assert result["jobs"] == [], result
                assert result["unavailable"][0]["host"] == "unavailable-test-route", result
                answer(thread, turn, "Status fixture used Japanese")
                continue
            if original.startswith("Fixture draft "):
                task = original.removeprefix("Fixture draft ")
                result = call_tool(thread, "delegate", instruction=task, start=False)
                jobs = call_tool(thread, "list_jobs")
                job = next(job for job in jobs if job["job_id"] == result["job_id"])
                assert job == result["job"]
                assert (job["status"], job["instruction"], job["workspace"]) == ("draft", task, "synthetic")
                answer(thread, turn, job["job_id"])
                continue
            if original.startswith("Fixture start "):
                result = call_tool(thread, "start_job", job_id=original.split()[-1])
                assert result["status"] == "queued"
                answer(thread, turn, "Started")
                continue
            if original.startswith("Fixture delegate "):
                for task in original.removeprefix("Fixture delegate ").removesuffix(" ASAP").split(","):
                    role = {"WAIT_ALPHA": "heavy", "WAIT_BETA": "bulk"}.get(task, "light")
                    assert call_tool(thread, "delegate", instruction=task, role=role)["job_id"]
                answer(thread, turn, "Jobs queued")
                continue
            if original.startswith("Fixture cancel "):
                call_tool(thread, "cancel_job", job_id=original.split()[-1])
                answer(thread, turn, "Cancellation requested")
                continue
            if original.startswith("Fixture follow up "):
                call_tool(thread, "message_worker", job_id=original.split()[-1], text="CHECK_FOLLOW_UP")
                answer(thread, turn, "Follow-up queued")
                continue
            if original.startswith("Fixture answer "):
                call_tool(thread, "answer_worker", prompt_id=original.split()[-1], text="answer from desk")
                answer(thread, turn, "Answer forwarded")
                continue
            if received.get("attachments"):
                images = [item for item in params["input"][1:] if item["type"] == "localImage"]
                expected = [file["path"] for file in received["attachments"]
                            if file["media_type"] == "image/png"]
                assert [item["path"] for item in images] == expected
                for file in received["attachments"]:
                    assert file["name"]
                    path = Path(file["path"])
                    assert path.is_absolute() and path.is_file()
                    if file["media_type"] == "image/png":
                        assert path.read_bytes().startswith(b"\x89PNG\r\n\x1a\n")
                answer(thread, turn, "Attachments received.")
                continue
            if original == "hello":
                memory = memory_threads[thread]
                body = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                    "name": "memory_save", "arguments": {
                        "scope": "global", "title": "Fixture preference", "body": "Synthetic preference body",
                    },
                }}
                headers = {**memory["http_headers"], "Content-Type": "application/json"}
                with urlopen(Request(memory["url"], json.dumps(body).encode(), headers), timeout=5) as response:
                    result = json.load(response)["result"]
                assert not result["isError"], result
                emit(method="item/completed", params={
                    "threadId": thread, "turnId": turn, "item": {
                        "id": "fixture-save", "type": "mcpToolCall",
                        "server": "fuzukue_memory", "tool": "memory_save",
                    },
                })
            if original == "new":
                assert received["memory_index"]["items"][0]["title"] == "Fixture preference"
                assert "Synthetic preference body" not in json.dumps(received["memory_index"])
            if original == "Return from Claude":
                assert any(event.get("text") == "Claude native reply" for event in received["history"])
            if original.startswith("Report fixture tier"):
                answer(thread, turn, state[thread][0] + " " + tiers[thread])
                continue
            if original.startswith("Report fixture model"):
                answer(thread, turn, "Running model: " + state[thread][0])
                continue
            if original == "Wake this thread":
                assert received["request_source"] == "external_event"
            if original.startswith("mcp-"):
                assert thread in mcp_threads
                prompt = f"fixture-{turn}"
                approvals[prompt] = thread, turn
                emit(id=prompt, method="mcpServer/elicitation/request", params={
                    "threadId": thread, "turnId": turn, "serverName": "approval_fixture",
                    "mode": "form", "message": "Approve fixture action",
                    "requestedSchema": {"type": "object", "properties": {}},
                })
                continue
            if original == "crash":
                os._exit(9)
            if original.startswith("snapshot-hold"):
                held[thread] = turn, original
                Path("snapshot-ready").touch()
                continue
            if original.startswith("snapshot-release"):
                target = next(tid for tid, (_, text) in held.items() if text.startswith("snapshot-hold"))
                held_turn, _ = held.pop(target)
                answer(target, held_turn, "/".join(state[target]))
                answer(thread, turn, original)
                continue
            if original.startswith("parallel-") or original == "cancel":
                held[thread] = turn, original
                if original == "cancel":
                    Path("cancel-ready").touch()
                parallel = [(tid, turn_id, text) for tid, (turn_id, text) in held.items()
                            if text.startswith("parallel-")]
                if len(parallel) == 2:
                    for tid, turn_id, text in reversed(parallel):
                        answer(tid, turn_id, text)
                        held.pop(tid)
                continue
            if original.startswith("fallback"):
                assert any(event.get("text") == "hello" for event in received["history"])
            if original.startswith("remember"):
                assert "history" not in received
            answer(thread, turn, original)
            continue
        elif method == "turn/interrupt":
            thread = params["threadId"]
            turn, message = held.pop(thread)
            assert turn == params["turnId"]
            if message == "missing-helper":
                emit(id=identifier, error={"code": -1, "message": "Turn already finished"})
                continue
            assert message == "cancel"
            emit(id=identifier, result={})
            answer(thread, turn, None, "interrupted")
            continue
        elif method == "thread/unsubscribe":
            result = {"status": "unsubscribed"}
        else:
            raise AssertionError(method)
        emit(id=identifier, result=result)


def synthetic_png():
    def chunk(kind, body):
        return (struct.pack(">I", len(body)) + kind + body
                + struct.pack(">I", zlib.crc32(kind + body)))

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"\0\x20\x60\xe0")) + chunk(b"IEND", b""))


def check_attachments(address, create, finish, stop, start):
    chunk_size = 384 * 1024
    thread, other = create("Attachment regression"), create("Other thread")
    png = synthetic_png()
    large = bytes(range(256)) * 2000

    def upload(name, media_type, data, finish_upload=True, size=None):
        with socket.create_connection(address, timeout=10) as conn, conn.makefile("rb") as reader:
            send(conn, op="begin_attachment", thread_id=thread, name=name, media_type=media_type,
                 size=len(data) if size is None else size)
            begin = recv(reader)
            if begin["type"] != "attachment_upload_ready":
                return begin
            for offset in range(0, len(data), chunk_size):
                chunk = base64.b64encode(data[offset:offset + chunk_size]).decode()
                send(conn, op="append_attachment", data=chunk)
                assert recv(reader)["type"] == "attachment_chunk_accepted"
            if finish_upload:
                send(conn, op="finish_attachment")
                return recv(reader)

    def inbox():
        return request(address, op="list_attachments", thread_id=thread)["attachments"]

    def read(file):
        result = bytearray()
        while True:
            response = request(address, op="read_attachment", thread_id=thread,
                               attachment_id=file["id"], offset=len(result))
            result.extend(base64.b64decode(response["data"]))
            if response["end"]:
                return bytes(result)

    assert upload("oversize.dat", "application/octet-stream", b"", size=50 * 1024 * 1024 + 1)["code"] == "size_limit"
    assert upload("partial.dat", "application/octet-stream", b"a", size=2)["code"] == "invalid_upload"
    upload("disconnected.dat", "application/octet-stream", b"a", finish_upload=False, size=2)
    assert inbox() == []
    image = upload("screenshot.png", "image/png", png)["attachment"]
    file = upload("日本語.dat", "application/octet-stream", large)["attachment"]
    unused = upload("empty.txt", "text/plain", b"")["attachment"]
    assert image["size"] == len(png) and image["uploaded_at"] > 0
    assert file["thread_id"] == thread and file["name"] == "日本語.dat"
    assert read(file) == large and read(unused) == b""
    body = dict(op="post_message", client_request_id="files", text="",
                attachment_ids=[image["id"], file["id"]])
    with socket.create_connection(address, timeout=10) as conn, conn.makefile("rb") as reader:
        send(conn, thread_id=other, **body)
        assert recv(reader)["code"] == "not_found"
    cursor = request(address, thread_id=thread, **body)["cursor"]
    finish(thread, cursor, reply="Attachments received.")
    for item in (image, unused):
        assert request(address, op="remove_attachment", thread_id=thread,
                       attachment_id=item["id"])["type"] == "attachment_removed"
    assert inbox() == [file]
    with socket.create_connection(address, timeout=10) as conn, conn.makefile("rb") as reader:
        send(conn, op="read_attachment", thread_id=thread, attachment_id=unused["id"], offset=0)
        assert recv(reader)["code"] == "not_found"
    stop()
    start()
    assert request(address, thread_id=thread, **body)["cursor"] == cursor
    user = request(address, op="get_thread", thread_id=thread)["thread"]["events"][cursor - 1]
    assert user["text"] == "" and user["attachments"] == [image, file]
    assert inbox() == [file] and read(image) == png and read(file) == large


def wait_for_stream_release(backend):
    deadline = time.monotonic() + 15
    while not Path(f"release-stream-{backend}").exists():
        assert time.monotonic() < deadline, f"{backend} preview never reached the subscriber"
        time.sleep(0.025)


def claude_fixture(args):
    if args == ["auth", "status"]:
        sys.exit(1 if Path("claude-signed-out").exists() else 0)

    def emit(**frame):
        print(json.dumps(frame), flush=True)

    for line in sys.stdin:
        request = json.loads(line)
        if request["type"] == "control_request":
            assert request["request"]["subtype"] == "initialize"
            if request["request_id"] == "desk-compact":
                session = "513af9b4-08ec-4a78-8be1-2c5b844e0458"
                assert args[args.index("--resume") + 1] == session
                assert "--no-session-persistence" not in args and args[args.index("--tools") + 1] == ""
                mode = Path("compact-mode").read_text()
                commands = [] if mode == "unsupported" else [{"name": "compact"}]
                emit(type="control_response", response={"subtype": "success", "request_id": "desk-compact",
                                                         "response": {"commands": commands}})
                prompt = sys.stdin.readline()
                if not commands:
                    if prompt:
                        Path("unexpected-compact").touch()
                    return
                assert json.loads(prompt)["message"]["content"] == "/compact"
                emit(type="system", subtype="init", session_id=session)
                if mode != "missing":
                    emit(type="system", subtype="compact_boundary", session_id=session,
                         compact_metadata={"trigger": "manual", "post_tokens": 42000})
                emit(type="result", subtype="success", is_error=False, session_id=session,
                     usage={"input_tokens": 190000}, modelUsage={"fixture-sonnet-actual": {"contextWindow": 200000}})
                return
            assert "--no-session-persistence" in args
            emit(type="control_response", response={
                "subtype": "success", "request_id": request["request_id"],
                "response": {"models": [
                    {"value": "fixture-sonnet", "displayName": "Fixture Sonnet",
                     "supportsEffort": True, "supportedEffortLevels": ["low", "high"]},
                    {"value": "fixture-haiku", "displayName": "Fixture Haiku", "supportsEffort": False},
                ]},
            })
            assert not sys.stdin.readline(), "catalog discovery must not send a prompt"
            return

        assert request["type"] == "user"
        assert Path("CLAUDE.md").read_text(encoding="utf-8").strip() == "@AGENTS.md"
        assert "RESIDENT-FIXTURE" in Path("AGENTS.md").read_text(encoding="utf-8")
        content = request["message"]["content"]
        model = args[args.index("--model") + 1]
        assert model == "fixture-sonnet", model
        effort = args[args.index("--effort") + 1]
        if content.endswith(("Fixture consult high", "Fixture consult low")):
            assert "--no-session-persistence" in args
            assert content.endswith("Fixture consult " + effort), (content, effort)
            emit(type="result", subtype="success", is_error=False, result="Consulted with " + effort)
            continue
        received = json.loads(content)
        assert effort == "high"
        instructions = Path(args[args.index("--append-system-prompt-file") + 1]).read_text(encoding="utf-8")
        assert 'follow the user\'s own prose in original_request' in instructions
        assert "including TODO and job acknowledgements and summaries of worker reports" in instructions
        session = "513af9b4-08ec-4a78-8be1-2c5b844e0458"
        if "--resume" in args:
            assert args[args.index("--resume") + 1] == session
            assert "history" not in received
        else:
            assert any(event.get("text") in {"Switch from Codex", "Attachments received."}
                       for event in received["history"]), received
        emit(type="system", subtype="init", session_id=session, model=model,
             mcp_servers=[{"name": "fuzukue_memory", "status": "connected"}])
        emit(type="assistant", message={"model": "fixture-sonnet-actual", "content": []})
        if received.get("original_request") == "Stream Claude":
            assert "--include-partial-messages" in args
            emit(type="stream_event", parent_tool_use_id=None, event={"type": "message_start"})
            for parent, delta in (("tool", "Hidden"), (None, "Hello"), (None, " from Claude")):
                emit(type="stream_event", parent_tool_use_id=parent, event={
                    "type": "content_block_delta", "delta": {"type": "text_delta", "text": delta},
                })
            wait_for_stream_release("claude")
            emit(type="result", subtype="success", is_error=False, result="")
            continue
        if received.get("original_request") in {"Empty then retry", "返答を空にしてね"}:
            Path("empty-reply-fixture").write_text(received["original_request"], encoding="utf-8")
            emit(type="result", subtype="success", is_error=False, result="")
            continue
        if "instruction" in received:
            assert "--resume" in args
            assert "conversation's language" in received["instruction"]
            original = Path("empty-reply-fixture").read_text(encoding="utf-8")
            Path("empty-reply-fixture").unlink()
            emit(type="result", subtype="success", is_error=False,
                 result="Retry succeeded" if original == "Empty then retry" else "")
            continue
        reply = ("TODO #42 に追加して、ジョブ job-2b4e1181 に渡したよ〜"
                 if received["original_request"] == "この作業を TODO に追加して進めてねぇ"
                 else "Claude native reply")
        emit(type="result", subtype="success", is_error=False, result=reply)


def exercise(server_binary, shots=None):
    with tempfile.TemporaryDirectory(prefix="fuzukue-server-resident-") as directory:
        home = Path(directory)
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        assert port not in {49943, 49954, 49964}
        address = ("127.0.0.1", port)
        config = home / "config.toml"
        text = f"""port = {port}
[models]
front = "fixture-front"
consult = "fixture-consult"
chat_title = "fixture-chat-title"
front_effort = "low"
command = "fixture-command"
[toryo]
host = "unavailable-test-route"
distro = "absent"
user = "nobody"
bridge = "/no-toryo-server"
socket = "/no-toryo-socket"
owner_key_file = "no-toryo-key"
project_workspace = "no-toryo-workspace"
project_model = "fixture-worker"
"""
        config.write_text(text)
        (home / "AGENTS.md").write_text("RESIDENT-FIXTURE\n")
        fixture = home / "mock-codex"
        fixture_log = home / "codex-fixture.log"
        def install(version):
            directory = home / version / "bin"
            directory.mkdir(parents=True)
            cli = directory / "codex"
            cli.write_text(
                "#!/bin/sh\nexec " + shlex.join([sys.executable, str(Path(__file__).resolve()), "--fixture"])
                + " 2>>" + shlex.quote(str(fixture_log)) + "\n"
            )
            cli.chmod(0o700)
            helper = directory / "codex-code-mode-host"
            helper.write_text(f"#!/bin/sh\necho {version}\n")
            helper.chmod(0o700)
            fixture.unlink(missing_ok=True)
            fixture.symlink_to(cli)

        install("0.172.0")
        claude = home / "mock-claude"
        claude.write_text(
            "#!/bin/sh\nexec " + shlex.join([sys.executable, str(Path(__file__).resolve()), "--claude-fixture"])
            + ' "$@" 2>>' + shlex.quote(str(fixture_log)) + "\n"
        )
        claude.chmod(0o700)
        process = None
        dev_probe = home / "server.probe"
        dev_clear = dev_probe.with_suffix(".clear")
        check_dev_idle = os.getenv("FUZUKUE_TEST_DEV_IDLE") == "1"

        def start():
            nonlocal process
            process = subprocess.Popen([server_binary, "serve", "--home", home],
                                       env={**os.environ, "FUZUKUE_DEV_IDLE": str(dev_probe),
                                            "FUZUKUE_MAIL_CONFIG": str(home / "mail.toml"),
                                            "PATH": str(home) + os.pathsep + os.environ["PATH"],
                                            "CODEX_HOME": str(home / "fixture-codex-home"),
                                            "CLAUDE_CONFIG_DIR": str(home / "fixture-claude-home"),
                                            "FUZUKUE_SERVER_CODEX": fixture.name,
                                            "FUZUKUE_SERVER_CLAUDE": str(claude)})
            for _ in range(150):
                try:
                    request(address, op="list_threads")
                    return
                except ConnectionError:
                    assert process.poll() is None, "fuzukue-server exited unexpectedly"
                    time.sleep(0.05)
            raise AssertionError("fuzukue-server did not bind the disposable loopback port")

        def stop(hard=False):
            if process is not None and process.poll() is None:
                process.send_signal(signal.SIGKILL if hard else signal.SIGTERM)
                assert process.wait(timeout=10) == (-9 if hard else 0)

        def create(title):
            return request(address, op="create_thread", title=title)["thread"]["id"]

        def post(thread, message):
            return request(address, op="post_message", thread_id=thread,
                           client_request_id=message, text=message)["cursor"]

        def finish(thread, cursor, outcome="completed", reply=None):
            events = list(replay(address, thread, cursor - 1, terminal))
            assert events[-1]["outcome"] == outcome, events
            assert all(e["type"] not in {"job_linked", "result_linked"} for e in events), events
            assert "".join(e["text"] for e in events if e["type"] == "reply_delta") == (reply or ""), events
            return events

        def check_stream(thread, backend):
            cursor = post(thread, f"Stream {backend}")
            events = replay(address, thread, cursor - 1, terminal, timeout=10,
                            capabilities=("desk_reply_preview",))
            assert next(events)["type"] == "user_message"
            for text, replace in (("Hello", True), (f" from {backend}", False)):
                event = next(events)
                assert (event["type"], event["text"], event["replace"]) == ("reply_preview", text, replace), event
            assert request(address, op="get_thread", thread_id=thread)["thread"]["active"]
            (home / f"release-stream-{backend.lower()}").touch()
            remaining = list(events)
            assert [event["type"] for event in remaining] == ["reply_delta", "turn_finished"], remaining
            assert remaining[0]["text"] == f"Hello from {backend}", remaining
            assert remaining[1]["outcome"] == "completed", remaining
            legacy = list(replay(address, thread, cursor, terminal))
            assert [event["type"] for event in legacy] == [
                "progress", "progress", "reply_delta", "turn_finished",
            ], legacy

        def saved(thread):
            with sqlite3.connect(home / "conversations.sqlite3") as db:
                return db.execute("SELECT conversation_id, model, effort FROM desk_conversations "
                                  "WHERE thread_id = ?", [thread]).fetchone()

        def work(thread):
            return request(address, op="watch_open_work", thread_id=thread)["work"]

        def reject(code, **body):
            with socket.create_connection(address, timeout=5) as conn, conn.makefile("rb") as reader:
                send(conn, **body)
                response = recv(reader)
                assert response["type"] == "error" and response["code"] == code, response

        def compact(thread, mode, expected, percent=None):
            before = request(address, op="get_thread", thread_id=thread)
            session = saved(thread)
            (home / "compact-mode").write_text(mode)
            with socket.create_connection(address, timeout=10) as conn, conn.makefile("rb") as reader:
                send(conn, op="watch_open_work", thread_id=thread)
                initial = recv(reader)["work"]
                body = dict(op="compact_context", thread_id=thread, revision=initial["context_compaction"]["revision"])
                assert request(address, **body)["type"] == "accepted"
                snapshot = recv(reader)["work"]
                if mode == "hold":
                    assert snapshot["context_compaction"]["state"] == "running"
                    reject("busy", **body)
                    reject("busy", op="post_message", thread_id=thread, client_request_id="blocked", text="blocked")
                    if check_dev_idle:
                        # The command socket has already closed. The provider still
                        # holds the request permit across the 250 ms idle checks.
                        probe = "poll:" + "1" * 32
                        dev_probe.write_text(probe)
                        time.sleep(0.75)
                        assert not dev_clear.exists(), "Dev allowed restart during compaction"
                    (home / "release-stream-compaction").touch()
                if snapshot["context_compaction"]["state"] == "running":
                    snapshot = recv(reader)["work"]
                assert snapshot["context_compaction"]["state"] == expected, snapshot
                if mode == "hold" and check_dev_idle:
                    for _ in range(100):
                        if dev_clear.exists() and dev_clear.read_text() == probe:
                            break
                        time.sleep(0.05)
                    else:
                        raise AssertionError("Dev did not become idle after compaction")
                    dev_probe.unlink()
                assert snapshot.get("context_used_percent") == percent, snapshot
                assert snapshot["todos"] == initial["todos"]
                reject("stale_context", **body)
            assert saved(thread) == session and request(address, op="get_thread", thread_id=thread) == before

        def dead(pid):
            # A killed orphan can be a zombie until the test environment reaps it.
            for _ in range(100):
                proc = Path(f"/proc/{pid}/stat")
                try:
                    if proc.read_text().split(") ", 1)[1][0] == "Z":
                        return
                except FileNotFoundError:
                    return
                time.sleep(0.025)
            raise AssertionError("app-server outlived fuzukue-server")

        try:
            start()
            if shots is not None:
                root = Path(__file__).resolve().parents[3]
                subprocess.run(
                    ["bash", root / "scripts" / "shot.sh", "--fuzukue-client-attachments",
                     f"127.0.0.1:{port}", Path(shots).resolve()],
                    cwd=root, check=True,
                )
                return
            check_attachments(address, create, finish, stop, start)
            titled = create("New chat")
            finish(titled, post(titled, "Explain the Moon"), reply="Explain the Moon")
            title_requests = home / "title-requests.jsonl"
            for _ in range(200):
                if title_requests.exists():
                    break
                time.sleep(0.025)
            else:
                raise AssertionError("The configured title model did not receive a request")
            assert request(address, op="get_thread", thread_id=titled)["thread"]["title"] == "New chat"
            finish(titled, post(titled, "Explain the tides"), reply="Explain the tides")
            for _ in range(200):
                if request(address, op="get_thread", thread_id=titled)["thread"]["title"] == "The Moon":
                    break
                time.sleep(0.025)
            else:
                raise AssertionError("The configured title model did not rename the chat")
            assert len(title_requests.read_text().splitlines()) == 1

            a, b = create("First"), create("Second")
            finish(a, post(a, "Fixture running work in Japanese"), reply="Status fixture used Japanese")
            events = finish(a, post(a, "hello"), reply="hello")
            assert any(event.get("text") == "memory_save · fuzukue" for event in events), events
            first = saved(a)
            assert first[1:] == ("fixture-front", "low"), first
            pid = int(first[0].split("-")[0])
            first_cursor = post(a, "parallel-a")
            second_cursor = post(b, "parallel-b")
            with ThreadPoolExecutor() as pool:
                fa = pool.submit(finish, a, first_cursor, reply="parallel-a")
                fb = pool.submit(finish, b, second_cursor, reply="parallel-b")
                fa.result()
                fb.result()
            assert saved(b)[0].split("-")[0] == str(pid)
            assert saved(a) == first

            # High usage alone must not launch an operation. Require a provider
            # boundary without adding chat events or switching sessions.
            assert work(a)["context_used_percent"] == 91 and not (home / "compactions").exists()
            other = work(b)
            compact(a, "hold", "completed", 18)
            assert (home / "compactions").read_text().splitlines() == [first[0]]
            assert work(b)["context_compaction"] == other["context_compaction"]
            compact(a, "missing", "failed", 18)
            compact(a, "error", "failed", 18)
            compact(a, "unknown", "awaiting_usage")
            compact(a, "unsupported", "unsupported")
            finish(a, post(a, "remember compacted thread"), reply="remember compacted thread")
            assert saved(a) == first

            # Change each settings scope while a turn is in progress and report
            # the model and effort captured by the original turn.
            snapshot_a, snapshot_b = create("Snapshot"), create("Snapshot release")
            for label, scope in (("global", None), ("chat", snapshot_a)):
                (home / "snapshot-ready").unlink(missing_ok=True)
                held_cursor = post(snapshot_a, "snapshot-hold-" + label)
                for _ in range(400):
                    if (home / "snapshot-ready").exists():
                        break
                    time.sleep(0.025)
                assert (home / "snapshot-ready").exists()
                selected = dict(backend="codex", model="fixture-consult", effort="high")
                request(address, op="set_role_model", thread_id=scope, role="front", selection=selected)
                finish(snapshot_b, post(snapshot_b, "snapshot-release-" + label), reply="snapshot-release-" + label)
                finish(snapshot_a, held_cursor, reply="fixture-front/low")
                finish(snapshot_a, post(snapshot_a, "Report fixture model selected " + label), reply="Running model: fixture-consult")
                assert saved(snapshot_a)[1:] == ("fixture-consult", "high")
                request(address, op="set_role_model", thread_id=scope, role="front", selection=None)
                finish(snapshot_a, post(snapshot_a, "Report fixture model reset " + label), reply="Running model: fixture-front")
                assert saved(snapshot_a)[1:] == ("fixture-front", "low")

            cursor = post(b, "cancel")
            for _ in range(200):
                if (home / "cancel-ready").exists():
                    break
                time.sleep(0.025)
            else:
                raise AssertionError("Codex did not start the cancellable turn")
            request(address, op="cancel", thread_id=b)
            finish(b, cursor, "cancelled")
            finish(b, post(b, "remember-after-cancel"), reply="remember-after-cancel")
            assert saved(b)[0].split("-")[0] == str(pid)

            finish(a, post(a, "crash"), "failed")
            dead(pid)
            finish(a, post(a, "remember-after-crash"), reply="remember-after-crash")
            assert saved(a) == first

            restarted_pid = int((home / "app-server.pid").read_text())
            assert restarted_pid != pid
            upgrade = create("CLI upgrade")
            finish(upgrade, post(upgrade, "upgrade-before"), reply="0.172.0")
            session = saved(upgrade)
            # Rotating the shared app-server must let an unrelated turn finish.
            other = create("Still streaming")
            streaming = post(other, "Stream Codex")
            list(replay(address, other, streaming, lambda row: row["type"] == "reply_preview",
                        capabilities=("desk_reply_preview",)))
            install("0.177.4")
            shutil.rmtree(home / "0.172.0")
            finish(upgrade, post(upgrade, "upgrade-after"), reply="0.177.4")
            release = home / "release-stream-codex"
            release.touch()
            finish(other, streaming, reply="Hello from Codex")
            release.unlink()
            dead(restarted_pid)
            assert saved(upgrade) == session
            helper = fixture.resolve().with_name("codex-code-mode-host")
            hidden = helper.rename(helper.with_suffix(".old"))
            before = int((home / "app-server.pid").read_text())
            finish(upgrade, post(upgrade, "upgrade-broken-helper"), "failed")
            hidden.rename(helper)
            finish(upgrade, post(upgrade, "upgrade-recovered"), reply="0.177.4")
            dead(before)
            events = finish(upgrade, post(upgrade, "interrupted"), "failed")
            assert events[-2]["worker_report"] == {"kind": "backend_disconnected", "backend": "codex"}
            finish(upgrade, post(upgrade, "lost-ack"), "failed")
            fixture.unlink()
            finish(upgrade, post(upgrade, "missing-cli"), "failed")
            reconnect = dict(op="reconnect_backend", thread_id=upgrade, backend="codex")
            reject("backend_unavailable", **reconnect)
            fixture.symlink_to(home / "0.177.4/bin/codex")
            assert request(address, **reconnect)["type"] == "accepted"
            restarted_pid = int((home / "app-server.pid").read_text())
            finish(upgrade, post(upgrade, "upgrade-resumed"), reply="0.177.4")
            assert saved(upgrade) == session
            assert (home / "desk-inputs").read_text().splitlines()[-8:] == [
                "upgrade-before", "Stream Codex", "upgrade-after", "upgrade-broken-helper", "upgrade-recovered",
                "interrupted", "lost-ack", "upgrade-resumed",
            ]
            stop(hard=True)
            dead(restarted_pid)
            config.write_text(text.replace("fixture-front", "changed-front").replace('"low"', '"high"'))
            start()
            finish(a, post(a, "fallback-after-config-change"), reply="fallback-after-config-change")
            changed = saved(a)
            assert changed[0] != first[0]
            assert changed[1:] == ("changed-front", "high")

            stop()
            (home / "mock-codex.json").unlink()
            start()
            compact(a, "normal", "failed")
            assert not (home / "mock-codex.json").exists(), "compaction created a replacement thread"
            finish(a, post(a, "fallback"), reply="fallback")
            replacement = saved(a)
            assert replacement[0] != changed[0]
            assert replacement[1:] == changed[1:]
            new = create("New settings")
            finish(new, post(new, "new"), reply="new")
            assert saved(new)[1:] == ("changed-front", "high")
            def model_choices(thread):
                with socket.create_connection(address, timeout=35) as conn, conn.makefile("rb") as reader:
                    send(conn, op="hello", protocol_current=3, protocol_min=1, protocol_max=3,
                         capabilities=["conversation_model_choices"])
                    assert "conversation_model_choices" in recv(reader)["enabled_capabilities"]
                    send(conn, op="get_conversation_model_choices", thread_id=thread)
                    return recv(reader)

            choices = model_choices(a)
            assert choices["models"] == ["changed-front", "fixture-consult"], choices
            assert choices["model"] is None and choices["current"] == "changed-front", choices
            request(address, op="set_conversation_model", thread_id=a, model="fixture-consult")
            stop()
            start()
            assert model_choices(a)["model"] == "fixture-consult"
            finish(a, post(a, "Report fixture model"), reply="Running model: fixture-consult")
            assert model_choices(a)["current"] == "fixture-consult"

            before = saved(a)
            (home / "cancel-ready").unlink(missing_ok=True)
            held = post(a, "cancel")
            for _ in range(400):
                if (home / "cancel-ready").exists():
                    break
                time.sleep(0.025)
            assert (home / "cancel-ready").exists()
            selected = dict(backend="codex", model="fixture-consult", effort="low")
            result = request(address, op="set_role_model", thread_id=a, role="front", selection=selected)
            assert result["overrides"]["front"] == selected, result
            assert saved(a) == before
            request(address, op="cancel", thread_id=a)
            finish(a, held, "cancelled")
            finish(a, post(a, "fallback-after-role-edit"), reply="fallback-after-role-edit")
            assert saved(a)[1:] == ("fixture-consult", "low")
            assert saved(a)[0] != before[0]
            finish(a, post(a, "remember-new-role-settings"), reply="remember-new-role-settings")
            assert model_choices(new)["model"] is None
            finish(new, post(new, "Report fixture model"), reply="Running model: changed-front")
            request(address, op="set_conversation_model", thread_id=a, model=None)
            assert model_choices(a)["model"] is None
            cursor = request(address, op="post_message", thread_id=a,
                             client_request_id="model-reset", text="Report fixture model")["cursor"]
            finish(a, cursor, reply="Running model: changed-front")

            switch = create("Backend switching")
            finish(switch, post(switch, "Switch from Codex"), reply="Switch from Codex")
            check_stream(switch, "Codex")

            def settings(thread=switch, discover=False):
                return request(address, op="get_conversation_model_settings", thread_id=thread,
                               discover=discover)

            def choose(selection, expect_error=False):
                with socket.create_connection(address, timeout=10) as conn, conn.makefile("rb") as reader:
                    send(conn, op="set_conversation_model_settings", thread_id=switch, selection=selection)
                    result = recv(reader)
                    assert result["type"] == ("error" if expect_error else "conversation_model_settings"), result
                    return result

            catalog = settings(discover=True)["catalog"]
            assert [(row["backend"], row["model"], row["efforts"]) for row in catalog] == [
                ("codex", "fixture-front", ["low", "high"]),
                ("codex", "fixture-consult", ["low", "high"]),
                ("claude", "fixture-sonnet", ["low", "high"]),
                ("claude", "fixture-haiku", []),
            ], catalog
            for backend in ["codex", "claude"]:
                signed_out = home / (backend + "-signed-out")
                signed_out.touch()
                available = {row["backend"] for row in settings(discover=True)["catalog"]}
                assert available == {"codex", "claude"} - {backend}, available
                signed_out.unlink()

            chosen = dict(backend="claude", model="fixture-sonnet", effort="high")
            choose({**chosen, "effort": "unsupported"}, expect_error=True)
            choose({**chosen, "model": "fixture-haiku"}, expect_error=True)
            chosen_settings = choose(chosen)
            assert chosen_settings["next"] == chosen
            assert chosen_settings["last_used"]["backend"] == "codex"
            assert settings(new)["selection"] is None
            stop()
            start()
            assert settings()["selection"] == chosen

            finish(switch, post(switch, "First Claude turn"), reply="Claude native reply")
            assert settings()["last_used"] == {**chosen, "model": "fixture-sonnet-actual"}
            compact(switch, "normal", "completed", 21)
            compact(switch, "missing", "failed", 21)
            compact(switch, "unsupported", "unsupported", 21)
            assert not (home / "unexpected-compact").exists()
            finish(switch, post(switch, "Resume Claude turn"), reply="Claude native reply")
            check_stream(switch, "Claude")
            finish(switch, post(switch, "Empty then retry"), reply="Retry succeeded")
            events = finish(switch, post(switch, "返答を空にしてね"), outcome="failed")
            assert any(e["type"] == "progress" and e["text"] == "返答を生成できなかったよ。"
                       for e in events), events
            finish(switch, post(switch, "この作業を TODO に追加して進めてねぇ"),
                   reply="TODO #42 に追加して、ジョブ job-2b4e1181 に渡したよ〜")
            codex = dict(backend="codex", model="fixture-consult", effort="low")
            assert choose(codex)["last_used"]["model"] == "fixture-sonnet-actual"
            finish(switch, post(switch, "Return from Claude"), reply="Return from Claude")
            assert settings()["last_used"] == codex

            changed_default = dict(backend="codex", model="fixture-front", effort="low")
            response = request(address, op="set_role_model", role="front", selection=changed_default)
            assert response["defaults"]["front"] == changed_default, response
            finish(new, post(new, "Report fixture model after global change"), reply="Running model: fixture-front")
            assert saved(new)[1:] == ("fixture-front", "low")
            finish(switch, post(switch, "Report fixture model after global change"), reply="Running model: fixture-consult")
            assert saved(switch)[1:] == ("fixture-consult", "low")
            request(address, op="set_role_model", thread_id=switch, role="front", selection=None)
            finish(switch, post(switch, "Report fixture model after clearing override"), reply="Running model: fixture-front")
            assert saved(switch)[1:] == ("fixture-front", "low")

            fast_chat = create("Fast tier")
            def set_fast(selection, error=None):
                with socket.create_connection(address, timeout=10) as conn, conn.makefile("rb") as reader:
                    send(conn, op="hello", protocol_current=3, protocol_min=1, protocol_max=3,
                         capabilities=["role_model_settings", "role_model_fast"])
                    assert "role_model_fast" in recv(reader)["enabled_capabilities"]
                    send(conn, op="set_role_model", role="front", thread_id=fast_chat, selection=selection)
                    response = recv(reader)
                    if error:
                        assert response["code"] == error, response
                    else:
                        assert response["overrides"]["front"] == selection, response

            assert [row["model"] for row in catalog if row.get("supports_fast")] == ["fixture-consult"]
            set_fast(dict(changed_default, fast="on"), "fast_unavailable")
            set_fast(dict(chosen, fast="on"), "conversation_model")
            set_fast(dict(codex, fast="auto"), "conversation_model")
            set_fast(dict(codex, fast="on"))
            finish(fast_chat, post(fast_chat, "Report fixture tier forced"), reply="fixture-consult priority")
            # Same resident session and model. Changing only the tier must re-open and verify it.
            assert settings(fast_chat)["last_used"] == dict(codex, fast="on")
            initial_session = saved(fast_chat)
            set_fast(codex)
            finish(fast_chat, post(fast_chat, "Report fixture tier off ASAP"), reply="fixture-consult default")
            assert initial_session == saved(fast_chat)
            assert settings(fast_chat)["last_used"] == codex
            set_fast(dict(changed_default, fast="auto", automatic=True))
            for message, expected in [
                ("urgent", "fixture-consult priority"),
                ("normal", "fixture-front default"),
                ("至急、ただし利用枠を節約", "fixture-front default"),
                ("急いで", "fixture-consult priority"),
            ]:
                finish(fast_chat, post(fast_chat, "Report fixture tier " + message), reply=expected)
            set_fast(codex)
            finish(fast_chat, post(fast_chat, "Report fixture tier reset"), reply="fixture-consult default")
            set_fast(dict(codex, fast="on"))
            (home / "wrong-tier").touch()
            finish(fast_chat, post(fast_chat, "Report fixture tier wrong echo"), outcome="failed")
            (home / "wrong-tier").unlink()
            assert "Report fixture tier wrong echo" not in (home / "desk-inputs").read_text()

            request(address, op="set_role_model", role="consult", thread_id=fast_chat,
                    selection=dict(changed_default, automatic=True, fast="auto"))
            set_fast(changed_default)
            finish(fast_chat, post(fast_chat, "Fixture consult ASAP"),
                   reply=json.dumps({"advice": "Priority consultation"}))

            response = request(address, op="set_role_model", role="consult", selection=chosen)
            assert response["defaults"]["consult"] == chosen, response
            selected_consult = {**chosen, "effort": "low"}
            response = request(address, op="set_role_model", thread_id=switch,
                               role="consult", selection=selected_consult)
            assert response["overrides"]["consult"] == selected_consult, response
            for thread, effort in [(new, "high"), (switch, "low")]:
                finish(thread, post(thread, "Fixture consult " + effort),
                       reply=json.dumps({"advice": "Consulted with " + effort}))

            new_pid = int(saved(switch)[0].split("-")[0])
            event_thread = create("External events")
            (home / "cancel-ready").unlink(missing_ok=True)
            busy = post(event_thread, "cancel")
            for _ in range(200):
                if (home / "cancel-ready").exists():
                    break
                time.sleep(0.025)
            assert (home / "cancel-ready").exists()
            sent = (home / "desk-inputs").read_text().splitlines().count("cancel")
            event = dict(op="external_event", thread_id=event_thread,
                         idempotency_key="fixture-one", text="Wake this thread")
            for _ in range(2):
                assert request(address, **event)["type"] == "external_event_accepted"
            stop()
            dead(new_pid)

            with config.open("a") as stream:
                stream.write('\n[desk.mcp_servers.approval_fixture]\ncommand = "mock-mcp"\n')
            start()
            failed = finish(event_thread, busy, "failed")
            assert (home / "desk-inputs").read_text().splitlines().count("cancel") == sent
            events = list(replay(address, event_thread, failed[-1]["cursor"], terminal))
            assert events[0]["text"] == event["text"], events
            assert events[-1]["outcome"] == "completed", events
            assert request(address, **event)["type"] == "external_event_accepted"
            all_events = request(address, op="get_thread", thread_id=event_thread)["thread"]["events"]
            assert sum(row.get("text") == event["text"] and row["type"] == "user_message"
                       for row in all_events) == 1, all_events

            approval_thread = create("Native MCP approval")
            request(address, op="set_conversation_model", thread_id=approval_thread, model="fixture-consult")
            for approved in (True, False):
                cursor = post(approval_thread, f"mcp-{approved}")
                cards = list(replay(address, approval_thread, cursor - 1, lambda row: row["type"] == "approval"))
                card = cards[-1]
                assert card["text"] == "approval_fixture\nApprove fixture action", cards
                decision = request(address, op="approve", thread_id=approval_thread,
                                   prompt_id=card["prompt_id"], approved=approved)
                assert decision["type"] == "accepted", decision
                finish(approval_thread, decision["cursor"] + 1, reply="accept" if approved else "decline")

            cursor = post(approval_thread, "mcp-restart")
            list(replay(address, approval_thread, cursor - 1, lambda row: row["type"] == "approval"))
            stop()
            start()
            events = list(replay(address, approval_thread, cursor - 1, terminal))
            assert events[-1]["outcome"] == "failed", events
            assert sum(row["type"] == "approval" for row in events) == 1, events
        except Exception:
            if fixture_log.exists():
                print(fixture_log.read_text(), file=sys.stderr, end="")
            raise
        finally:
            stop()

    print("Resident desk: CLI upgrade, reconnect without replay, background chat titles, model discovery, backend switching, history handoff, attachments, "
          "manual compaction, concurrent replies, cancel, crash, restart, MCP memory and approvals, and shutdown passed")


if __name__ == "__main__":
    if sys.argv[1] == "--fixture":
        codex_fixture()
    elif sys.argv[1] == "--claude-fixture":
        claude_fixture(sys.argv[2:])
    else:
        exercise(str(Path(sys.argv[1]).resolve()), *(sys.argv[2:3]))
