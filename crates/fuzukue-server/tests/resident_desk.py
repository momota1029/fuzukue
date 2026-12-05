#!/usr/bin/env python3
"""Exercise the resident desk over fuzukue-server's real socket with a local Codex fixture."""

from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shlex
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from restart_client import replay, request, terminal


def codex_fixture():
    Path("app-server.pid").write_text(str(os.getpid()))
    state_file = Path("mock-codex.json")
    state = json.loads(state_file.read_text()) if state_file.exists() else {}
    held = {}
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

    for line in sys.stdin:
        message = json.loads(line)
        method, params = message["method"], message.get("params", {})
        if method == "initialized":
            continue
        identifier = message["id"]
        if method == "initialize":
            result = {"userAgent": "fixture"}
        elif method == "config/read":
            result = {"config": {"mcp_servers": {"registered": {}}}}
        elif method in {"thread/start", "thread/resume"}:
            assert params["config"]["mcp_servers"] == {"registered": {"enabled": False}}
            assert params["config"]["thread_unload_delay_secs"] == 0
            assert params["approvalPolicy"] == "never" and params["sandbox"] == "read-only"
            assert Path(params["cwd"]) == Path.cwd()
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
            result = {
                "thread": {"id": thread}, "model": params["model"], "modelProvider": "fixture-provider",
                "reasoningEffort": model_and_effort[1],
                "cwd": params["cwd"], "runtimeWorkspaceRoots": params["runtimeWorkspaceRoots"],
                "approvalPolicy": "never", "sandbox": {"type": "readOnly", "networkAccess": False},
            }
        elif method == "mcpServerStatus/list":
            result = {"data": [{"name": "registered", "runtimeStatus": "disabled", "tools": {}}]}
        elif method == "turn/start":
            thread = params["threadId"]
            received = json.loads(params["input"][0]["text"])
            original = received["original_request"]
            assert params["effort"] == state[thread][1]
            sequence += 1
            turn = f"turn-{sequence}"
            emit(id=identifier, result={"turn": {"id": turn, "status": "inProgress"}})
            if original == "crash":
                os._exit(9)
            if original.startswith("parallel-") or original == "cancel":
                held[thread] = turn, original
                if original == "cancel":
                    Path("cancel-ready").touch()
                parallel = [(tid, turn_id, text) for tid, (turn_id, text) in held.items()
                            if text.startswith("parallel-")]
                if len(parallel) == 2:
                    for tid, turn_id, text in reversed(parallel):
                        answer(tid, turn_id, json.dumps({"action": "reply", "text": text}))
                        held.pop(tid)
                continue
            if original == "fallback":
                assert any(event.get("text") == "hello" for event in received["history"])
            if original.startswith("remember"):
                assert "history" not in received
            answer(thread, turn, json.dumps({"action": "reply", "text": original}))
            continue
        elif method == "turn/interrupt":
            thread = params["threadId"]
            turn, message = held.pop(thread)
            assert message == "cancel" and turn == params["turnId"]
            emit(id=identifier, result={})
            answer(thread, turn, None, "interrupted")
            continue
        elif method == "thread/unsubscribe":
            result = {"status": "unsubscribed"}
        else:
            raise AssertionError(method)
        emit(id=identifier, result=result)


def exercise(server_binary):
    with tempfile.TemporaryDirectory(prefix="fuzukue-server-resident-") as directory:
        home = Path(directory)
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        address = ("127.0.0.1", port)
        config = home / "config.toml"
        text = f"""port = {port}
[models]
front = "fixture-front"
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
        fixture.write_text(
            "#!/bin/sh\nexec " + shlex.join([sys.executable, str(Path(__file__).resolve()), "--fixture"]) + "\n"
        )
        fixture.chmod(0o700)
        process = None

        def start():
            nonlocal process
            process = subprocess.Popen([server_binary, "serve", "--home", home],
                                       env={**os.environ, "FUZUKUE_SERVER_CODEX": str(fixture)})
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

        def saved(thread):
            with sqlite3.connect(home / "conversations.sqlite3") as db:
                return db.execute("SELECT conversation_id, model, effort FROM desk_conversations "
                                  "WHERE thread_id = ?", [thread]).fetchone()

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
            a, b = create("First"), create("Second")
            finish(a, post(a, "hello"), reply="hello")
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
            stop(hard=True)
            dead(restarted_pid)
            config.write_text(text.replace("fixture-front", "changed-front").replace('"low"', '"high"'))
            start()
            finish(a, post(a, "remember-after-restart"), reply="remember-after-restart")
            assert saved(a) == first

            stop()
            (home / "mock-codex.json").unlink()
            start()
            finish(a, post(a, "fallback"), reply="fallback")
            replacement = saved(a)
            assert replacement[0] != first[0]
            assert replacement[1:] == first[1:]
            new = create("New settings")
            finish(new, post(new, "new"), reply="new")
            assert saved(new)[1:] == ("changed-front", "high")
            new_pid = int(replacement[0].split("-")[0])
            watch_thread = create("Git watch")
            stop()
            dead(new_pid)

            def git(repo, *args):
                subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True)

            source, remote, watched = (home / name for name in ("source", "remote.git", "watched"))
            git(home, "init", "-b", "reports", source)
            git(home, "init", "--bare", "-b", "reports", remote)
            git(home, "init", watched)
            git(watched, "remote", "add", "fixture", remote)
            git(source, "config", "user.name", "Synthetic")
            git(source, "config", "user.email", "synthetic@example.invalid")

            def publish(number):
                (source / f"cycle-{number}.md").write_text("Synthetic report\n")
                git(source, "add", ".")
                git(source, "commit", "-m", f"Report {number}")
                git(remote, "fetch", source, "refs/heads/reports:refs/heads/reports")

            publish(1)
            publish(2)
            with config.open("a") as stream:
                stream.write(f"""
[[watch]]
name = "synthetic"
thread = "{watch_thread}"
repo = '{watched}'
remote = "fixture"
branch = "reports"
[[watch.files]]
glob = "cycle-*.md"
last_seen = 1
""")

            after = 0
            for number in (2, 3):
                if number == 3:
                    publish(3)
                start()
                events = list(replay(address, watch_thread, after, terminal))
                assert events[0]["type"] == "user_message", events
                wake = events[0]["text"]
                assert f"cycle-{number}.md" in wake, events
                assert f"cycle-{number - 1}.md" not in wake, events
                assert events[-1]["outcome"] == "completed", events
                assert any(event["type"] == "reply_delta" and event["text"] == wake
                           for event in events), events
                after = events[-1]["cursor"]
                stop()
        finally:
            stop()

    print("Resident desk: concurrent replies, cancel, crash, restart, history fallback, Git watch replay, shutdown passed")


if __name__ == "__main__":
    if sys.argv[1] == "--fixture":
        codex_fixture()
    else:
        exercise(str(Path(sys.argv[1]).resolve()))
