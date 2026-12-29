"""Optional Linux check with an installed Codex CLI and a loopback Responses API.

Use an empty temporary account, a synthetic manuscript and no cloud services.
Check manuscript and desktop Markdown reads against what reached each model request.
"""

import argparse
import base64
import json
import os
import re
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
UPDATE = "root.tex から本文を読み込む箇所が見つかったよ。次に式を変換するね。"


ADDITION = "数式の変換も確認して。"
REFERENCE = "onlyInTheNewAttachment"


class Model(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        if self.path != "/v1/responses":
            self.send_error(404)
            return
        body = self.rfile.read(int(self.headers["Content-Length"]))
        exposed = MARKER.encode() in body
        # The CLI may interrupt an HTTP response already in progress and
        # resample with the new input. Its task and MCP session stay live.
        if self.server.card_start is None and len(self.server.observed) in (8, 9):
            items = json.loads(body)["input"]
            self.server.addition_seen |= any(
                item.get("role") == "user" and ADDITION in str(item.get("content"))
                for item in items
            )
            if len(self.server.observed) == 8 and not self.server.addition_seen:
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                assert self.server.heard.wait(15)
                try:
                    self.wfile.write(b'data: {"type":"response.created","response":{"id":"interrupted"}}\n\n'
                                     b'data: {"type":"response.completed","response":{"id":"interrupted"}}\n\n')
                except (BrokenPipeError, ConnectionResetError):
                    pass
                return
        read_file = self.server.card_start is None and len(self.server.observed) == 8 and not self.server.attached
        if read_file:
            assert self.server.addition_seen and b"inbox/review.md" in body and REFERENCE.encode() not in body
            self.server.attached = True
        else:
            self.server.observed.append(exposed)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        turn = 900 if read_file else len(self.server.observed)
        if turn in (10, 13) and self.server.card_start is None:
            output = [v["output"] for v in json.loads(body)["input"] if v.get("type") == "function_call_output"][-1]
            self.server.receipts.append(output)
        native = self.server.native
        if read_file:
            item = {"type": "function_call", "namespace": "mcp__fuzukue", "name": "workspace_read",
                    "arguments": json.dumps({"name":"inbox/review.md"}), "call_id":"read_late", "id":"fc_late"}
        elif native and turn == native[0] + 1:
            assert b"exec_command" in body
            item = {
                "type": "function_call", "name": "exec_command",
                "arguments": json.dumps({"cmd": f"printf {native[1]} > {native[1]}.txt"}),
                "call_id": f"call_{turn}", "id": f"fc_{turn}",
            }
        elif self.server.card_start is not None and turn <= self.server.card_start + 4:
            step = turn - self.server.card_start
            card = self.server.card
            data = json.loads(body)
            replies = [v["output"] for v in data["input"] if v.get("type") == "function_call_output"]
            args = {"workspace": "lab"}
            tool = "project_cards"
            if step == 1:
                # The real CLI must advertise the proposal tools on an
                # ordinary desktop conversation before any files are read.
                assert b"project_cards" in body and b"project_edit" in body
            elif step == 2:
                assert card["DECK"] in str(replies[-1])
                args["deck"] = card["DECK"]
            else:
                args["path"] = card["DECK"] + "/" + card["LEMMA"]
                if step == 3:
                    assert args["path"] in str(replies[-1]) and "proof_position" in str(replies[-1])
                    tool = "project_read"
                else:
                    revision = re.search(r'[0-9a-f]{64}', str(replies[-1]))
                    assert revision and "status: verified" in str(replies[-1])
                    tool = "project_edit"
                    args.update(revision=revision[0], replacements=[{"before": "各項", "after": "すべての項"}])
            item = {"type": "function_call", "namespace": "mcp__fuzukue", "name": tool,
                    "arguments": json.dumps(args), "call_id": f"call_{turn}", "id": f"fc_{turn}"}
        elif self.server.card_start is None and turn == 8:
            assert b"workspace_progress" in body
            item = {"type": "function_call", "namespace": "mcp__fuzukue", "name": "workspace_progress",
                    "arguments": json.dumps({"text": UPDATE}), "call_id": f"call_{turn}", "id": f"fc_{turn}"}
        elif self.server.card_start is None and turn in (7, 9, 11, 12):
            # The model may use only the revision actually returned through
            # MCP. A synthetic desktop project checks the registered-root path.
            path = "root.tex" if turn < 11 else self.server.entry
            args = {"workspace": "lab", "path": path}
            tool = "project_read"
            if turn in (9, 12):
                data = json.loads(body)
                replies = [v["output"] for v in data["input"] if v.get("type") == "function_call_output"]
                if turn == 9:
                    # Hold the next call until the coordinator's own words
                    # have reached the client, independently of the final JSON.
                    assert REFERENCE in str(replies.pop()), replies
                    assert "sent" in str(replies.pop()), replies
                    assert self.server.heard.wait(15)
                stamp = re.search(r'[0-9a-f]{64}', str(replies[-1]))
                assert stamp, replies[-1]
                args["revision"] = stamp[0]
                if turn == 9:
                    tool = "project_tex_document"
                else:
                    tool = "project_edit"
                    args["replacements"] = [{"before": "標本の説明", "after": "標本平均の説明"}]
            item = {"type": "function_call", "namespace": "mcp__fuzukue", "name": tool,
                    "arguments": json.dumps(args), "call_id": f"call_{turn}", "id": f"fc_{turn}"}
        elif turn == 5:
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
                        "text": "42" if turn == 6 else json.dumps({"reply": REPLY, "edits" if native or self.server.card_start is None and turn in (10, 13) else "tasks": []}),
                    }
                ],
            }
        if turn == 10 and self.server.card_start is None:
            # A second thread verifies that the real client/server dialog
            # sees the results before the model sends the final response.
            self.server.migration.wait(15)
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
    (home / ".codex/config.toml").write_text(
        'service_tier="fast"\npersonality="friendly"\n'
        f'notify=["touch", {json.dumps(str(folder / "notified"))}]\n'
        '[mcp_servers.personal-tool]\ncommand="touch"\n'
        f'args=[{json.dumps(str(folder / "personal-tool"))}]\n'
        '[plugins."sample@local"]\nenabled=true\n'
        # The desktop profile must still support live steering in restricted
        # turns, without starting the personal server or notifier above.
        '[shell_environment_policy.set]\n'
        f'NODE_REPL_TRUSTED_BROWSER_CLIENT_SHA256S = "{"ab" * 32}"\n'
    )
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
        f"if sys.argv[1]=='app-server' and not any(a.startswith('mcp_servers.fuzukue.') or 'sandbox_workspace_write' in a for a in sys.argv): os.execv({cli!r}, [{cli!r}]+sys.argv[1:])\n"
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
    for name in ("FUZUKUE_YUMARK_CANVAS", "YUMARK_FONTS"):
        if os.environ.get(name):
            env[name] = os.environ[name]
    return env


def exercise_tex(root, call, v3, api, key):
    message = "lab の root.tex から分割原稿を含めて Yumark に移行して保存して。"
    original = r"""\documentclass{jsarticle}
\usepackage{amsmath}
\newcommand{\F}{\mathcal{F}}
\title{確率空間}\author{研究会}
\begin{document}
\maketitle
\input{body}
\end{document}
"""
    body = r"""{\large 標本の説明}

$\F * x$ と $\mathbb{R}$。
\begin{align}
f(x)&=x^2 \\
g(y)&=\frac{1}{1+y}
\end{align}
"""
    (root / "root.tex").write_text(original)
    (root / "body.tex").write_text(body)
    thread = ":dialogue"
    scope = dict(file=thread, permission="accept_edits", desktop={"key": key, "peers": []})
    # Use an independently rendered PDF, available only via the desktop
    # project. The real Codex MCP process must inherit the canvas and fonts.
    sample = runpy.run_path(str(Path(__file__).with_name("test-v3-project.py")))
    study = root.parent / "docs/study"
    study.mkdir()
    (study / "root.tex").write_text(original)
    (study / "body.tex").write_text(body)
    call("bind_project", "thread", file=thread, previous="", project=sample["PROJECT"])
    pdf = sample["make_reference"](call, "root.tex")
    call("bind_project", "thread", file=thread, previous=sample["PROJECT"], project="")
    (root / "output").mkdir()
    (root / "output/root.pdf").write_bytes(pdf)
    call("ask", "accepted", id="tex-cli", message=message, **scope)
    deadline = time.monotonic() + 13
    try:
        while True:
            turn = call("sync", "snapshot", file=thread)["chat"][-1]
            assert turn["id"] == "tex-cli" and turn["phase"] == "planning", turn
            if not api.heard.is_set() and {"kind": "message", "text": UPDATE} in turn.get("progress", []):
                # While the model is still waiting on the progress call,
                # inject text into the actual active Codex turn.
                assert turn.get("steerable"), turn
                call("steer", "accepted", file=thread, id="tex-cli", app_id="", key=key,
                     note_id="math", message=ADDITION,
                     attachments=[dict(name="review.md",data=base64.b64encode(REFERENCE.encode()).decode())])
                api.heard.set()
            if any(p["kind"] == "tex_ready" for p in turn.get("progress", [])):
                break
            assert time.monotonic() < deadline, turn
            time.sleep(.05)
        ready = turn["progress"][-1]
        assert ready["reference"] == "applied" and ready["reference_pages"] == 1, ready
        assert ready["files"] == 2 and ready["formulas"] >= 3 and ready["literal"] == 0, ready
        assert not turn["reply"] and not turn.get("suggestions")
        assert (root / "root.yu").exists()
    finally:
        api.heard.set()
        api.migration.set()
    turn = v3["until_complete"](call, "tex-cli", thread)["chat"][-1]
    assert api.addition_seen and api.attached and not turn.get("steerable"), turn
    assert turn["supplements"][0]["attachments"] == ["review.md"]
    assert [s["message"] for s in turn["supplements"]] == [ADDITION]
    assert [p["text"] for p in turn["progress"] if p["kind"] == "message"] == [UPDATE]
    assert not turn.get("suggestions") and turn["phase"] == "done", turn
    entry = root / "root.yu"
    draft = entry.read_text()
    source_map = json.loads((root / "root.yu.map.json").read_bytes())
    assert source_map["draft"]["path"] == "root.yu"
    assert source_map["reference_pdf"]["path"] == "output/root.pdf"
    assert source_map["layout_guide"].startswith("g1.")
    assert "guides=" not in draft and "標本の説明" in draft
    assert r"\literal(" not in draft
    api.entry = entry.relative_to(root).as_posix()
    call("ask", "accepted", id="edit-cli", message="この " + api.entry + " の標本の説明を直して。", **scope)
    turn = v3["until_complete"](call, "edit-cli", thread)["chat"][-1]
    assert not turn.get("suggestions") and turn["phase"] == "done", turn
    assert entry.read_text() == draft.replace("標本の説明", "標本平均の説明"), (turn, api.receipts[-1])
    assert len(api.receipts) == 2 and all(re.search(r'"applied":\s*true', str(r)) for r in api.receipts), api.receipts
    assert (root / "root.tex").read_text() == original and (root / "body.tex").read_text() == body
    print("v3 Codex CLI: jsarticle migration, live steering and attached file on the open MCP session, automatic save and edit during MCP passed")


def exercise_cards(root, call, v3, api, key):
    card = runpy.run_path(str(Path(__file__).with_name("test-v3-cards.py")))
    folder = card["fixture"](root)
    file = folder / card["LEMMA"]
    api.card = card
    api.card_start = len(api.observed)
    call("ask", "accepted", file=":dialogue", id="card-cli", desktop={"key": key, "peers": []},
         message="lab の補題 step の主張で各項をすべての項に直して。")
    turn = v3["until_complete"](call, "card-cli", ":dialogue")["chat"][-1]
    assert turn["phase"] == "done" and not turn["demo"], turn
    (proposal,) = turn["suggestions"]
    assert proposal["kind"] == "edit" and len(api.observed) == api.card_start + 5
    edit = proposal["edit"]
    review = edit["card"]
    assert review["old_status"] == "verified" and review["status"] == "drafted" and review["fact_changed"]
    assert review["explanations"] == ["example"]
    assert file.read_text() == card["PAPER"] and not (folder / ".history").exists()
    call("apply_project_edit", "saved", file=":dialogue", workspace="lab", key=key, edit=edit)
    expected = card["PAPER"].replace("各項", "すべての項").replace("status: verified", "status: drafted")
    assert file.read_text() == expected
    (backup,) = (folder / ".history").glob("*/" + card["LEMMA"])
    assert backup.read_text() == card["PAPER"]
    print("v3 Codex CLI: writing cards, reading order, reviewed edit, status and backup passed")


def exercise_commands(root, call, v3, api, key):
    study = root / "study"
    study.mkdir(exist_ok=True)
    project = "原稿/study"
    call("bind_project", "thread", file=":dialogue", previous="", project=project)
    for mode in ("auto", "allow_all"):
        api.native = (len(api.observed), mode)
        call("ask", "accepted", file=":dialogue", id="native-" + mode, permission=mode,
             project=project, desktop={"key": key, "peers": []},
             message=f"{mode}.txt を作成して。")
        turn = v3["until_complete"](call, "native-" + mode, ":dialogue")["chat"][-1]
        assert turn["phase"] == "done" and turn["reply"] == REPLY, turn
        assert (study / (mode + ".txt")).read_text() == mode
        assert len(api.observed) == api.native[0] + 2, api.observed
    print("v3 Codex CLI: both command modes write inside the selected project")
    repo = root / "parallel"
    repo.mkdir()
    for args in (["init", "-q"],
                 ["-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                  "-c", "commit.gpgSign=false", "commit", "--allow-empty", "-qm", "start"]):
        subprocess.run(["git", *args], cwd=repo, check=True)
    room = call("create_thread", "thread")["thread"]["key"]
    folders = ["原稿/parallel"]
    call("develop", "thread", file=room, key=key, previous=None, workspaces=folders)
    api.native = (len(api.observed), "isolated")
    call("ask", "accepted", file=room, id="isolated", permission="auto",
         commands={"workspaces": folders}, agents={"workers": 1},
         desktop={"key": key, "peers": []}, message="isolated.txt を作成して。")
    turn = v3["until_complete"](call, "isolated", room)["chat"][-1]
    assert turn["phase"] == "done" and "未ステージ" in turn["reply"], turn
    assert (repo / "isolated.txt").read_text() == "isolated"
    assert len(api.observed) == api.native[0] + 2
    print("v3 Codex CLI: isolated Git worker with a single shared slot passed")


def exercise(folder, binary, api):
    v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
    env = fixture(folder, api)
    env["FUZUKUE_AGENT_SLOTS"] = "1"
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
        timer = Timer(120, server.kill)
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
                if env.get("FUZUKUE_YUMARK_CANVAS") and env.get("YUMARK_FONTS"):
                    exercise_tex(folder / "lab", call, v3, api, key)
                exercise_cards(folder / "lab", call, v3, api, key)
                # A full-access command may use the personal setup, but none
                # of the isolated turns above may start it.
                assert not (folder / "personal-tool").exists()
                assert not (folder / "notified").exists()
                exercise_commands(root, call, v3, api, key)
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
        api.receipts = []
        api.card_start = None
        api.native = None
        api.resume = Event()
        api.migration = Event()
        api.addition_seen = api.attached = False
        api.heard = Event()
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
