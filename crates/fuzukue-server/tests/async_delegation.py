#!/usr/bin/env python3
"""Exercise async delegation with a deterministic Toryo bridge and a fixture or signed-in desk."""

import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import re
import select
import shlex
import socket
import sqlite3
import subprocess
import sys
import time

sys.dont_write_bytecode = True
from restart_client import recv, replay, request, send, terminal


def bridge(root):
    def emit(kind, value=None):
        print(json.dumps({"type": kind, "value": value}), flush=True)

    emit("authenticated")
    frame = json.loads(sys.stdin.readline())
    if frame["op"] == "owner_command":
        assert frame["command"]["op"] == "observe_workspace"
        emit("version", {"id": "synthetic-snapshot"})
        return

    call = frame["call"]
    op = call["op"]
    if op == "set_workspace_slots":
        emit("workspace_slots_set")
        return
    with closing(sqlite3.connect(root / "bridge.sqlite3", timeout=10)) as db:
        db.execute("CREATE TABLE IF NOT EXISTS jobs(id TEXT PRIMARY KEY, task TEXT, cancelled INTEGER DEFAULT 0, response TEXT)")
        if op in {"submit", "develop", "reconcile_submission", "reconcile_development"}:
            job = call["request"]
            command = json.loads(call["input"]["instruction"])["command"]
            task = re.search(r"DRAFT_JOB|LOCAL_EDIT|WAIT_ALPHA|WAIT_BETA|NATIVE_FORM|NATIVE_APPROVAL|PLAN_JOB|TEST_GATE", command).group()
            expected = root / "expected-role-models.json"
            if expected.exists() and task in (choices := json.loads(expected.read_text())):
                worker = call["input"]
                assert [worker["model"], worker["effort"], worker["fast"]] == choices[task], worker
            if task in {"DRAFT_JOB", "LOCAL_EDIT", "NATIVE_APPROVAL", "PLAN_JOB"}:
                worker = call["input"]
                plan = task == "PLAN_JOB"
                assert worker["permissions"] == {"mode": "ReadOnly" if plan else "Writable",
                                                  "allow_network": False}
                assert worker["plan"] is plan
                assert worker["codex_approval"] == ("elicitation_only" if plan else "untrusted")
            previous = db.execute("SELECT task FROM jobs WHERE id = ?", (job,)).fetchone()
            if op.startswith("reconcile") and previous is None:
                emit("agent_submission")
                return
            db.execute("INSERT OR IGNORE INTO jobs(id, task) VALUES (?, ?)", (job, task))
            db.commit()
            (root / task).write_text(job)
            emit("agent_submission" if op.startswith("reconcile") else "accepted",
                 {"accepted": {"id": job}})
            return

        job = call["job"]
        task = db.execute("SELECT task FROM jobs WHERE id = ?", (job,)).fetchone()[0]
        if op == "input":
            value = call["input"]
            if value["type"] == "instruction":
                assert value.get("steer") is True
                (root / f"{task}-follow-up").write_text(value["text"])
                emit("agent_input", {"accepted": {"job": job, "input": 2}})
                return
            elif value["type"] == "answer":
                db.execute("UPDATE jobs SET response = ? WHERE id = ?", (value["answers"]["option"][0], job))
                db.commit()
            elif value["type"] == "approval":
                decision = {1: True, 2: False, 3: False}
                assert value["approve"] is decision[value["question"]]
                db.execute("UPDATE jobs SET response = ? WHERE id = ?", (str(value["question"]), job))
                db.commit()
            else:
                raise AssertionError("Unexpected worker input")
            emit("agent_input", {})
            return
        if op == "cancel":
            db.execute("UPDATE jobs SET cancelled = 1 WHERE id = ?", (job,))
            db.commit()
            emit("accepted", {})
            return

        def status():
            return db.execute("SELECT cancelled, response FROM jobs WHERE id = ?", (job,)).fetchone()

        if op == "result":
            cancelled, _ = status()
            emit("agent_result", {"job": {"job": job, "changed": task == "TEST_GATE",
                                          "end": "Cancelled" if cancelled else {"Exit": 0}}})
            return
        if op != "events":
            raise AssertionError("Unexpected bridge operation")

        cursor = 0
        after = call["after"] or 0

        def event(**value):
            nonlocal cursor
            cursor += 1
            if cursor > after:
                emit("agent_progress", {"cursor": cursor, "event": value})

        # Submission only queues a job. The real runner reports when it starts.
        event(type="state", state="Running")
        if task in {"DRAFT_JOB", "LOCAL_EDIT", "NATIVE_APPROVAL"}:
            prompts = [
                (1, "item/fileChange/requestApproval", {"reason": "Write fixture file"}),
                (2, "item/commandExecution/requestApproval",
                 {"command": "printf fixture", "availableDecisions": ["decline", "acceptForSession"]}),
                (3, "claude/requestApproval", {"command": "Edit fixture file"}),
            ]
            if task in {"DRAFT_JOB", "LOCAL_EDIT"}:
                prompts = prompts[:1]
            for prompt_id, method, details in prompts:
                event(type="question", question={"id": prompt_id, "method": method, "details": details})
                while True:
                    cancelled, response = status()
                    if cancelled or (response is not None and int(response) >= prompt_id):
                        break
                    if select.select([sys.stdin], [], [], 0.05)[0]:
                        return
                if cancelled:
                    break
                event(type="question_closed", question=prompt_id)
            emit("end")
            return

        if task == "NATIVE_FORM":
            event(type="question", question={"id": 1, "method": "item/tool/requestUserInput",
                  "details": {"questions": [{"id": "option", "question": "Which option?"}]}})
        while True:
            cancelled, response = status()
            if cancelled or response or (root / f"{task}-release").exists():
                break
            # Closing a subscription must detach without stopping the job.
            if select.select([sys.stdin], [], [], 0.05)[0]:
                return
        if response:
            event(type="question_closed", question=1)
        if (root / f"{task}-follow-up").exists():
            event(type="input", input=2, delivery={"state": "undelivered" if cancelled else "delivered"})
        if task == "WAIT_BETA" and cancelled:
            event(type="native", method="item/completed",
                  details={"item": {"type": "commandExecution", "aggregatedOutput": "x" * (1024 * 1024)}})
            event(type="state", state="Cancelled")
        if not cancelled:
            report = f"{task}_COMPLETE" if response is None else f"Selected {response}"
            event(type="native", method="item/completed",
                  details={"item": {"type": "agentMessage", "text": report}})
        emit("end")


def wait_for(predicate, description, timeout=45):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.1)
    raise AssertionError(f"Timed out waiting for {description}")


def run(args):
    home = args.home.resolve()
    home.mkdir()
    gate = args.gate.resolve()
    gate.mkdir(exist_ok=True)
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    assert port not in {49943, 49954, 49964}
    address = "127.0.0.1", port
    mock_desk = args.adapter == "fixture"
    env = os.environ.copy()
    if mock_desk:
        fixture = home / "desk-fixture"
        fixture.write_text("#!/bin/sh\nexec " + shlex.join([
            sys.executable, str(Path(__file__).with_name("resident_desk.py").resolve()), "--fixture",
        ]) + " 2>>" + shlex.quote(str(home / "desk-fixture.log")) + "\n")
        fixture.chmod(0o700)
        env["FUZUKUE_SERVER_CODEX"] = str(fixture)
        (home / "AGENTS.md").write_text("RESIDENT-FIXTURE\n")
    if args.bridge is None:
        executable = Path(__file__).resolve()
        bridge_path, socket_path = str(executable), str(gate)
        assert os.name != "nt", "Provide the WSL paths on Windows"
    else:
        bridge_path, socket_path = args.bridge, args.socket
    (home / "config.toml").write_text(f"""port = {port}
max_active_jobs_per_thread = 3
[desk]
adapter = "{'codex' if mock_desk else args.adapter}"
[models]
front = "{args.model}"
front_effort = "low"
[toryo]
host = "synthetic"
distro = "{args.distro}"
user = "{args.user}"
bridge = "{bridge_path}"
socket = "{socket_path}"
owner_key_file = "-"
project_workspace = "fixture"
project_model = "fixture"
writable = true
[toryo.test]
argv = ["synthetic-test"]
timeout = 10000
""")
    process = None

    def start():
        nonlocal process
        process = subprocess.Popen([args.server, "serve", "--home", str(home)],
                                   cwd=home, env=env, stdin=subprocess.PIPE)
        process.stdin.write(b"synthetic-bridge-placeholder\n")
        process.stdin.close()

        def listening():
            assert process.poll() is None, "Server exited before listening"
            try:
                return request(address, op="list_threads")
            except ConnectionError:
                return None

        wait_for(listening, "server", timeout=15)

    def stop():
        if process is not None and process.poll() is None:
            process.kill()
            process.wait(timeout=15)

    def snapshot():
        return request(address, op="get_thread", thread_id=thread)["thread"]

    def ask(key, fixture, live):
        posted = request(address, op="post_message", thread_id=thread, client_request_id=key,
                         text=fixture if mock_desk else live)
        events = list(replay(address, thread, posted["cursor"] - 1, terminal, timeout=120))
        assert events[-1]["outcome"] == "completed", events
        return "".join(value["text"] for value in events if value["type"] == "reply_delta")

    def completed(status, job):
        history = snapshot()
        events = history["events"]
        for index, event in enumerate(events):
            if (event["type"], event.get("status"), event.get("job_id")) == ("worker_event", status, job):
                return next((e for e in events[index+1:] if terminal(e)), None)
        return None

    try:
        start()
        if mock_desk:
            thread = request(address, op="create_thread", title="Draft test")["thread"]["id"]
            request(address, op="set_permission_mode", thread_id=thread, mode="plan")
            draft_id = ask("draft", "Fixture draft DRAFT_JOB", "").strip()
            assert draft_id.startswith("job-"), draft_id
            time.sleep(1)
            assert not (gate / "DRAFT_JOB").exists(), "Draft was submitted before start"
            stop()
            start()
            time.sleep(1)
            assert not (gate / "DRAFT_JOB").exists(), "Draft was submitted after restart"
            request(address, op="set_permission_mode", thread_id=thread, mode="confirm")
            ask("start-draft", f"Fixture start {draft_id}", "")
            job = wait_for(lambda: (gate / "DRAFT_JOB").read_text() if (gate / "DRAFT_JOB").exists() else None,
                           "started draft")
            assert job == draft_id
            approval = wait_for(
                lambda: next((e for e in snapshot()["events"] if e["type"] == "worker_prompt"
                              and e.get("job_id") == draft_id and e["kind"] == "approval"), None),
                "started draft approval",
            )
            assert not completed("completed", job)
            request(address, op="approve", thread_id=thread, prompt_id=approval["prompt_id"], approved=True)
            wait_for(lambda: completed("completed", job), "draft execution")
            print("fixture: draft stayed idle after restart and completed after explicit start and approval")

        created = request(address, op="create_thread", title="Asynchronous test")["thread"]
        thread = created["id"]
        assert created["permission_mode"] == snapshot()["permission_mode"] == "accept_edits"
        if mock_desk:
            heavy = dict(backend="codex", model="fixture-consult", effort="high", fast=True)
            bulk = dict(backend="codex", model="fixture-consult", effort="low", automatic=True, auto_fast=True)
            delegated = dict(backend="codex", model="fixture-light", effort="high", fast=True)
            response = request(address, op="set_role_model", role="heavy", selection=heavy)
            assert response["defaults"]["heavy"] == heavy, response
            response = request(address, op="set_role_model", thread_id=thread, role="bulk", selection=bulk)
            assert response["overrides"]["bulk"] == bulk, response
            for scope in ("defaults", "overrides"):
                assert all(choice["model"] != delegated["model"] for choice in response[scope].values())
            (gate / "expected-role-models.json").write_text(json.dumps({
                "WAIT_ALPHA": [heavy["model"], heavy["effort"], True],
                "WAIT_BETA": [delegated["model"], delegated["effort"], True],
                "LOCAL_EDIT": [delegated["model"], delegated["effort"], False],
                "NATIVE_FORM": ["fixture", None, False],
                "PLAN_JOB": [delegated["model"], delegated["effort"], True],
                "TEST_GATE": [delegated["model"], delegated["effort"], False],
            }))
        ask("delegate", "Fixture delegate WAIT_ALPHA,WAIT_BETA",
            "Call the delegate tool twice now. Use exactly WAIT_ALPHA as the first instruction "
            "and exactly WAIT_BETA as the second. These are running-job fixtures. "
            "Give a short acknowledgment and end your turn.")
        wait_for(lambda: all((gate / name).exists() for name in ("WAIT_ALPHA", "WAIT_BETA")), "both Toryo jobs")
        if mock_desk:
            settings = request(address, op="get_role_model_settings", thread_id=thread)
            assert settings["last_auto"] == {
                "bulk": dict(selection=delegated, reason="delegated", fast_reason="delegated")
            }, settings
            assert settings["overrides"]["bulk"] == bulk
        alpha, beta = ((gate / name).read_text() for name in ("WAIT_ALPHA", "WAIT_BETA"))
        assert alpha != beta
        wait_for(lambda: sum(e["type"] == "worker_status" and e.get("status") == "running"
                             for e in snapshot()["events"]) == 2, "two running jobs")
        assert not snapshot()["active"]
        if mock_desk:
            # Future heavy jobs use the standard tier, without changing bulk or either active job.
            response = request(address, op="set_role_model", role="heavy", selection=dict(heavy, fast=False))
            assert not response["defaults"]["heavy"].get("fast", False), response
        reply = ask("chat", "CHAT_DURING_JOBS", "Reply with CHAT_DURING_JOBS and finish. Keep both jobs running.")
        assert "CHAT_DURING_JOBS" in reply, reply
        ask("follow", f"Fixture follow up {alpha}",
            f"Use message_worker to send the exact text CHECK_FOLLOW_UP to {alpha}. Then acknowledge.")
        wait_for(lambda: (gate / "WAIT_ALPHA-follow-up").exists(), "worker follow-up")
        assert (gate / "WAIT_ALPHA-follow-up").read_text() == "CHECK_FOLLOW_UP"
        ask("cancel", f"Fixture cancel {beta}", f"Call cancel_job for exactly {beta}. Leave the other job running.")
        wait_for(lambda: completed("cancelled", beta), "cancellation event and desk reply", timeout=120)

        stop()
        start()
        if mock_desk:
            settings = request(address, op="get_role_model_settings", thread_id=thread)
            assert not settings["defaults"]["heavy"].get("fast", False), settings
            assert settings["overrides"]["bulk"] == bulk, settings
            with closing(sqlite3.connect(home / "conversations.sqlite3")) as db:
                spec, saved = db.execute("SELECT spec, remote FROM worker_jobs WHERE id = ?", (alpha,)).fetchone()
                assert "fast" not in json.loads(spec)
                assert json.loads(saved)["input"]["fast"] is True
                assert json.loads(saved)["pending_instructions"] == [2]
                spec, = db.execute("SELECT spec FROM worker_jobs WHERE id = ?", (beta,)).fetchone()
                assert json.loads(spec)["fast"] is True
        (gate / "WAIT_ALPHA-release").touch()
        wait_for(lambda: completed("completed", alpha), "completion after hard restart", timeout=120)
        stop()
        start()
        events = snapshot()["events"]
        notifications = [e for e in events if e["type"] == "worker_event"]
        # The synthetic bridge lacks integration_preflight. Each job warns once,
        # in either order, and neither warning is replayed on restart.
        preflight = [e for e in notifications if e["status"] == "integration_preflight"]
        assert sorted(e["job_id"] for e in preflight) == sorted([alpha, beta]), notifications
        results = [e for e in notifications if e["status"] != "integration_preflight"]
        assert [(e["job_id"], e["status"]) for e in results] == [(beta, "cancelled"), (alpha, "completed")], results
        event = results[-1]
        assert "WAIT_ALPHA_COMPLETE" in event["text"]
        assert sum(e.get("text") == f"Worker {alpha} · follow-up 2 · delivered" for e in events) == 1
        assert any(e["type"] == "reply_delta" for e in events[event["cursor"]:])
        result = request(address, op="get_result", thread_id=thread, result_id=alpha)["result"]
        assert result["job"]["job"] == alpha

        if mock_desk:
            ask("local-edit", "Fixture delegate LOCAL_EDIT\n急がないので節約して", "")
            edit = wait_for(lambda: (gate / "LOCAL_EDIT").read_text() if (gate / "LOCAL_EDIT").exists() else None,
                            "ordinary edit")
            wait_for(lambda: completed("completed", edit), "ordinary edit without a card")
            settings = request(address, op="get_role_model_settings", thread_id=thread)
            decision = settings["last_auto"]["bulk"]
            assert decision["fast_reason"] == "economy" and not decision["selection"].get("fast"), decision
            assert not any(e["type"] == "worker_prompt" and e.get("job_id") == edit
                           for e in snapshot()["events"])
            ask("prompt", "Fixture delegate NATIVE_FORM", "")
            job = wait_for(lambda: (gate / "NATIVE_FORM").read_text() if (gate / "NATIVE_FORM").exists() else None,
                           "job with a native question")
            wait_for(lambda: completed("needs_answer", job), "native question event and desk reply")
            prompt = next(e for e in snapshot()["events"] if e["type"] == "worker_prompt")
            assert prompt["kind"] == "question" and prompt["text"] == "Which option?"
            assert not snapshot()["active"]
            ask("answer", f"Fixture answer {prompt['prompt_id']}", "")
            wait_for(lambda: completed("completed", job), "completion after worker answer")
            assert any(e["type"] == "worker_event" and e.get("job_id") == job
                       and e.get("status") == "completed"
                       and e["text"].splitlines()[0] == "Selected answer from desk"
                       for e in snapshot()["events"])
            request(address, op="set_permission_mode", thread_id=thread, mode="confirm")
            ask("approvals", "Fixture delegate NATIVE_APPROVAL", "")
            job = wait_for(lambda: (gate / "NATIVE_APPROVAL").read_text()
                           if (gate / "NATIVE_APPROVAL").exists() else None, "Confirm worker")
            for prompt_id, approved, choices in [(1, True, None), (2, False, [False]), (3, False, None)]:
                def shown():
                    return next((e for e in snapshot()["events"] if e["type"] == "worker_prompt"
                                 and e["job_id"] == job
                                 and re.search(rf"-prompt-{prompt_id}-0(?:-permission-\d+)?$", e["prompt_id"])), None)

                card = wait_for(shown, f"native approval {prompt_id}")
                assert card["kind"] == "approval" and card.get("approval_choices") == choices
                body = {"op": "approve", "thread_id": thread, "prompt_id": card["prompt_id"]}
                if choices == [False]:
                    with socket.create_connection(address, timeout=5) as sock, sock.makefile("rb") as reader:
                        send(sock, **body, approved=True)
                        assert recv(reader)["code"] == "conflict"
                request(address, **body, approved=approved)
            wait_for(lambda: completed("completed", job), "native approvals relayed")

            # A model suggestion remains valid when manual Fast overrides the proposed tier.
            manual = dict(bulk, auto_fast=False)
            request(address, op="set_role_model", thread_id=thread, role="bulk", selection=dict(manual, fast=True))
            request(address, op="set_permission_mode", thread_id=thread, mode="plan")
            ask("plan", "Fixture delegate PLAN_JOB", "")
            job = wait_for(lambda: (gate / "PLAN_JOB").read_text() if (gate / "PLAN_JOB").exists() else None,
                           "read-only Plan worker")
            (gate / "PLAN_JOB-release").touch()
            wait_for(lambda: completed("completed", job), "Plan worker completion")

            request(address, op="set_role_model", thread_id=thread, role="bulk", selection=manual)
            request(address, op="set_permission_mode", thread_id=thread, mode="accept_edits")
            ask("gated", "Fixture delegate TEST_GATE", "")
            job = wait_for(lambda: (gate / "TEST_GATE").read_text() if (gate / "TEST_GATE").exists() else None,
                           "configured test job")
            (gate / "TEST_GATE-release").touch()
            wait_for(lambda: completed("failed", job), "configured test gating")
            assert any(e["type"] == "worker_event" and e.get("job_id") == job
                       and "could not confirm a passing result" in e["text"] for e in snapshot()["events"])
        print(f"{args.adapter}: concurrent jobs, same-thread chat, follow-up, cancellation, hard restart, single completion and result link passed")
    finally:
        stop()


if __name__ == "__main__":
    if sys.argv[1:2] == ["--bridge"]:
        bridge(Path(sys.argv[2]))
    else:
        parser = argparse.ArgumentParser(description=__doc__)
        parser.add_argument("--server", required=True, type=lambda path: str(Path(path).resolve()))
        parser.add_argument("--home", required=True, type=Path)
        parser.add_argument("--gate", required=True, type=Path)
        parser.add_argument("--adapter", choices=("fixture", "codex", "claude"), default="fixture")
        parser.add_argument("--model", default="fixture-front")
        parser.add_argument("--bridge", help="WSL path to this executable script")
        parser.add_argument("--socket", help="WSL path to the disposable gate directory")
        parser.add_argument("--distro", default="unused-on-linux")
        parser.add_argument("--user", default="unused-on-linux")
        run(parser.parse_args())
