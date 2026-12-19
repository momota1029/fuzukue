"""Run one isolated Toryo workspace with a synthetic desk. No external bridge."""

import contextlib
import json
import os
from pathlib import Path
import re
import shlex
import socket
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from restart_client import recv, replay, request, send, terminal


@contextlib.contextmanager
def listening(command, env):
    with subprocess.Popen(command, env=env, stderr=subprocess.PIPE, text=True) as host:
        try:
            startup = host.stderr.readline().strip()
            match = re.fullmatch(r"fuzukue-server listening on 127\.0\.0\.1:(\d+)", startup)
            assert match, startup
            yield ("127.0.0.1", int(match[1]))
        finally:
            host.terminate()
            try:
                assert host.wait(timeout=10) == 0, host.stderr.read()
            except subprocess.TimeoutExpired:
                host.kill()
                raise


def paper_edit(address, document, canvas, fonts):
    # Exercise both protocols with no GPUI process and no workspace path.
    snapshot = request(address, op="read_document", document_id=document)["snapshot"]
    source = snapshot["text"]

    def save(text, operation):
        return request(address, op="write_document", document_id=document,
                       expected_revision=snapshot["revision"], operation_id=operation,
                       text=text)["outcome"]["status"]

    with subprocess.Popen([canvas, "main.yu", fonts, ""], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True, encoding="utf-8") as engine:
        def call(op, revision, **fields):
            print(json.dumps(dict(op=op, revision=revision, **fields)), file=engine.stdin, flush=True)
            reply = json.loads(engine.stdout.readline())
            assert "error" not in reply, reply
            return reply

        def render(revision, text):
            build = call("build", revision, english=False, changes={"main.yu": text})
            return json.loads(build["info"])

        slide, = render(1, source)["slides"]
        at, = slide["insertions"]
        raw = source.encode()
        assert raw[at:at + 1] == b"}"
        place = r"\place(x=180, y=90, width=200, height=78, wrap=false){手書きのメモ}"
        edited = raw[:at].decode() + "\n" + place + "\n" + raw[at:].decode()
        info = render(2, edited)
        panel, = info["area"]["panels"]
        assert (panel["x"], panel["y"]) == (180, 90)
        command = panel["source"]["command"]
        assert edited.encode()[command["start"]:command["end"]].decode() == place
        assert json.loads(call("view", 2, first=0, end=1)["view"])["pages"][0]
        engine.stdin.close()
        assert engine.wait(timeout=10) == 0

    assert save(edited, "paper-change") == "saved"
    assert save(source, "concurrent-change") == "revision_changed"
    assert request(address, op="read_document", document_id=document)["snapshot"]["text"] == edited
    return edited


def exercise(binary, canvas=None):
    with tempfile.TemporaryDirectory(prefix="toryo-workspace-") as directory:
        base = Path(directory)
        home = base / "state"
        home.mkdir()
        root = base / "project"
        other = base / "other"
        env = dict(HOME=directory, PATH=os.defpath, LANG="C.UTF-8",
                   FUZUKUE_SERVER_CODEX=str(home / "mock-codex"),
                   FUZUKUE_SERVER_CLAUDE="/bin/false",
                   FUZUKUE_ENVIRONMENT_ROUTES=str(base / "unused-routes.toml"))
        for repo in root, other:
            subprocess.run(["git", "init", "--quiet", "--template=", repo], env=env, check=True)
        (home / "config.toml").write_text(
            "port = 0\n[models]\nfront = 'fixture-front'\nfront_effort = 'low'\nchat_title = 'fixture-chat-title'\n")
        (home / "AGENTS.md").write_text("RESIDENT-FIXTURE\n")
        mock = home / "mock-codex"
        desk = Path(__file__).resolve().with_name("resident_desk.py")
        mock.write_text("#!/bin/sh\nexec " + shlex.join([sys.executable, str(desk), "--fixture"]) + "\n")
        mock.chmod(0o700)
        text = "第一章\n"
        if canvas:
            text = ("use std::mark::slides::*\nwrite_presentation manuscript::get()\n\n...\n\n"
                    "\\slide[一枚目]{\n本文から始める。\n}\n")
        (root / "main.yu").write_text(text)
        command = [binary, "workspace", "--home", home, "--root"]
        with listening([*command, root], env) as address:
            roots = request(address, op="list_document_roots")
            assert request(address, op="list_environments") == roots
            [project] = roots["roots"]
            assert project["toryo_id"] == "workspace"
            entries = request(address, op="list_files", toryo_id="workspace", relative_path="")["entries"]
            document = next(entry["document_id"] for entry in entries if entry["name"] == "main.yu")
            with socket.create_connection(address, timeout=5) as conn, conn.makefile("rb") as reader:
                send(conn, op="hello", protocol_current=3, protocol_min=1, protocol_max=3,
                     capabilities=["create_file_v1"])
                assert "create_file_v1" in recv(reader)["enabled_capabilities"]
                send(conn, op="create_file", toryo_id="workspace", dir="", name="next.yu")
                result = recv(reader)
                assert result["type"] == "file_created", result
            assert (root / "next.yu").read_bytes() == b""
            with socket.create_connection(address, timeout=5) as conn, conn.makefile("rb") as reader:
                send(conn, op="list_environment_files", toryo_id="workspace", path=str(other))
                assert recv(reader)["type"] == "error"

            with socket.create_connection(address, timeout=5) as conn, conn.makefile("rb") as reader:
                send(conn, op="add_development_environment", environment={
                    "name": "elsewhere", "project": "unused", "model": "fixture",
                    "owner_key_file": "unused", "connection": {"kind": "this_pc", "endpoint": str(other)},
                })
                reply = recv(reader)
                assert reply["type"] == "error" and "exactly one Toryo" in reply["message"], reply

            if canvas:
                text = paper_edit(address, document, canvas, os.environ["YUMARK_FONTS"])
            thread = request(address, op="create_thread", title="Example")["thread"]["id"]
            cursor = request(address, op="post_message", thread_id=thread,
                             client_request_id="workspace-1", text="hello")["cursor"]
            events = list(replay(address, thread, cursor - 1, terminal))
            assert events[-1]["outcome"] == "completed", events
            assert any(e["type"] == "reply_delta" and e["text"] == "hello" for e in events), events

        mismatch = subprocess.run([*command, other], env=env, capture_output=True, timeout=10)
        assert mismatch.returncode and b"different workspace" in mismatch.stderr, mismatch
        second_home = base / "second"
        second_home.mkdir()
        (second_home / "config.toml").write_bytes((home / "config.toml").read_bytes())
        with listening([binary, "workspace", "--home", second_home, "--root", other], env) as address:
            assert request(address, op="list_threads")["threads"] == []
        with listening([*command, root], env) as address:
            assert request(address, op="list_document_roots") == roots
            assert request(address, op="read_document", document_id=document)["snapshot"]["text"] == text
            assert list(replay(address, thread, cursor - 1, terminal)) == events


if __name__ == "__main__":
    exercise(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve() if len(sys.argv) == 3 else None)
