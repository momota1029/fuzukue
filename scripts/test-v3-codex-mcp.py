"""Optional Linux check with an installed Codex CLI and a loopback Responses API.

Use an empty temporary account, a synthetic manuscript and no cloud services.
Check manuscript and desktop Markdown reads against what reached each model request.
"""

import argparse
import json
import os
import runpy
import shutil
import subprocess
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Event, Thread, Timer

MARKER = "sampleOnlyForSecondRequest"
PROMPT = "原稿の冒頭を確認して。"
REPLY = "原稿を確認しました。"


class Model(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        if self.path != "/v1/responses":
            self.send_error(404)
            return
        body = self.rfile.read(int(self.headers["Content-Length"]))
        exposed = MARKER.encode() in body
        self.server.observed.append(exposed)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        turn = len(self.server.observed)
        if turn == 5:
            assert b"exec_command" in body, [tool.get("name") for tool in json.loads(body)["tools"]]
            item = {
                "type": "function_call",
                "name": "exec_command",
                "arguments": json.dumps({
                    "cmd": (
                        "python3 -c 'import socket; s = socket.socket(); "
                        's.bind(("127.0.0.1", 0)); s.listen(); '
                        'socket.create_connection(s.getsockname(), timeout=3); '
                        """print(42, end="")' > result.txt && cat result.txt"""
                    )
                }),
                "call_id": "call_3",
                "id": "fc_3",
            }
        elif turn == 3:
            assert b"project_read" in body and b"yulang" in body and b"lab" in body
            item = {
                "type": "function_call",
                "namespace": "mcp__fuzukue",
                "name": "project_read",
                "arguments": json.dumps({"workspace": "yulang", "path": "spec/yumark.md"}),
                "call_id": "call_2",
                "id": "fc_2",
            }
        elif turn == 1:
            item = {
                "type": "function_call",
                "namespace": "mcp__fuzukue",
                "name": "workspace_read",
                "arguments": json.dumps({"name": "manuscript.yu"}),
                "call_id": "call_1",
                "id": "fc_1",
            }
        else:
            item = {
                "type": "message",
                "role": "assistant",
                "id": "fake",
                "content": [
                    {
                        "type": "output_text",
                        "text": "42" if turn == 6 else json.dumps({"reply": REPLY, "tasks": []}),
                    }
                ],
            }
        for event in [
            {"type": "response.created", "response": {"id": f"resp_{turn}"}},
            *([
                {"type": "response.output_item.added", "item": dict(item, content=[])},
                {"type": "response.output_text.delta", "delta": "4"},
                {"type": "response.output_text.delta", "delta": "2"},
            ] if turn == 6 else []),
            {"type": "response.output_item.done", "item": item},
            {
                "type": "response.completed",
                "response": {
                    "id": f"resp_{turn}",
                    "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2},
                },
            },
        ]:
            if event.get("delta") == "2":
                self.server.resume.wait(12)
            self.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())


def fixture(folder, api):
    cli = shutil.which("codex")
    if cli is None:
        raise RuntimeError("Codex CLI is required for this optional check")
    home = folder / "home"
    home.mkdir()
    (home / ".codex").mkdir()
    (home / ".codex/config.toml").write_text('service_tier="fast"\n')
    url = f"http://127.0.0.1:{api.server_port}/v1"
    options = []
    for option in (
        'model="gpt-5.4"',
        'model_provider="fixture"',
        'model_providers.fixture.name="fixture"',
        'model_providers.fixture.wire_api="responses"',
        "model_providers.fixture.base_url=" + json.dumps(url),
    ):
        options.extend(["-c", option])
    wrapper = folder / "fixture-cli"
    wrapper.write_text(
        "#!/usr/bin/env python3\nimport os, sys\n"
        f"if sys.argv[1]=='app-server' and 'features.shell_tool=false' not in sys.argv and not any('sandbox_workspace_write' in a for a in sys.argv): os.execv({cli!r}, [{cli!r}]+sys.argv[1:])\n"
        f"os.execv({cli!r}, [{cli!r}, sys.argv[1]] + {options!r} + sys.argv[2:])\n"
    )
    wrapper.chmod(0o700)
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(home),
        "CODEX_HOME": str(home / ".codex"),
        "FUZUKUE_SERVER_CODEX": str(wrapper),
        "OPENAI_BASE_URL": url,
        "HTTPS_PROXY": "http://127.0.0.1:1",
        "NO_PROXY": "127.0.0.1",
        "LANG": "C.UTF-8",
    }
    return env


def exercise(folder, binary, api):
    v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
    env = fixture(folder, api)
    root = folder / "docs"
    root.mkdir()
    (root / v3["FILE"]).write_text(MARKER, encoding="utf-8")
    cmd = [
        binary,
        "--root",
        root,
        "--home",
        folder / "state",
        "--listen",
        "127.0.0.1:0",
        "--local-codex",
        "--desktop",
    ]
    assert (
        subprocess.check_output([binary, "--check-codex"], env=env).strip() == b"local"
    )
    with subprocess.Popen(
        cmd, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE
    ) as server:
        timer = Timer(30, server.kill)
        timer.start()
        try:
            addr, key = server.stdout.readline().decode().strip().rsplit(" ", 1)
            assert addr.startswith("LISTEN 127.0.0.1:"), addr
            settings = runpy.run_path(
                str(Path(__file__).with_name("test-v3-models.py"))
            )["settings"]
            address = ("127.0.0.1", int(addr.rsplit(":", 1)[1]))
            options = settings(address, "model_catalog", op="model_catalog")["options"]
            assert options and all(option["model"] for option in options)
            assert not api.observed
            with v3["client"](address) as call:
                known = call("sync", "snapshot", app_id="studio")["known"]
                scope = {"app_id": "studio", "selected": [], "known": known}
                call(
                    "ask",
                    "accepted",
                    app="example",
                    scope=scope,
                    id="trial",
                    message=PROMPT,
                )
                [turn] = v3["until_complete"](call, "trial", app_id="studio")["chat"]
                assert turn["demo"] is False
                assert turn["phase"] == "done" and turn["reply"] == REPLY, turn
                assert api.observed == [False, True], api.observed
                register = runpy.run_path(str(Path(__file__).with_name("test-v3-project.py")))["register"]
                for alias in ["lab", "yulang"]:
                    directory = folder / alias
                    (directory / "spec").mkdir(parents=True)
                    (directory / "spec/yumark.md").write_text(MARKER if alias == "yulang" else "other", encoding="utf-8")
                    register(address, {addr.split()[1]: key}, alias, directory)
                call("ask", "accepted", file=":dialogue", id="read",
                     message="Yumark の仕様を確認して。", desktop={"key": key, "peers": []})
                [turn] = v3["until_complete"](call, "read", file=":dialogue")["chat"]
                assert turn["phase"] == "done" and turn["reply"] == REPLY, turn
                assert api.observed == [False, True, False, True], api.observed
                thread = call("create_development", "thread")["thread"]["key"]
                call("develop", "thread", file=thread, key=key, previous=[], workspaces=["lab"])
                call("ask", "accepted", file=thread, id="development", development=["lab"],
                     message="result.txt に 42 と書いて。", desktop={"key": key, "peers": []})
                for _ in range(160):
                    [turn] = call("sync", "snapshot", file=thread)["chat"]
                    if turn.get("reply") == "4":
                        break
                    time.sleep(0.05)
                else:
                    raise AssertionError(turn)
                api.resume.set()
                [turn] = v3["until_complete"](call, "development", file=thread)["chat"]
                assert turn["phase"] == "done" and turn["reply"].strip() == "42", turn
                assert (folder / "lab/result.txt").read_text() == "42", turn
                assert not (folder / "yulang/result.txt").exists()
                assert "Command · exit" not in str(turn["tasks"]), turn
        finally:
            timer.cancel()
            server.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    binary = parser.parse_args().server.resolve(strict=True)
    with (
        tempfile.TemporaryDirectory() as folder,
        ThreadingHTTPServer(("127.0.0.1", 0), Model) as api,
    ):
        api.observed = []
        api.resume = Event()
        thread = Thread(target=api.serve_forever, daemon=True)
        thread.start()
        try:
            exercise(Path(folder), binary, api)
        finally:
            api.shutdown()
            thread.join()
    print("v3 Codex CLI: manuscript and Markdown first observed after workspace_read and project_read, development loopback and workspace write passed")


if __name__ == "__main__":
    main()
