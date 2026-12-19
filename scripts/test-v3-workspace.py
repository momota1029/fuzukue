#!/usr/bin/env python3
"""Exercise a real local v3 server and its workspace MCP with an offline Codex stand-in.

Linux: python3 scripts/test-v3-workspace.py /path/to/fuzukue-v3-server
Only loopback, temporary files and Python's standard library are used.
"""

import argparse
import hashlib
import json
import os
import runpy
import subprocess
import tempfile
from pathlib import Path
from threading import Timer

DIALOGUE = ":dialogue"
KIND = "test-app"
SKILL = "SkillMarker"
APP = f'-- skill: {SKILL}\nmy title = "AppMarker"\n'
PAPER = "...\n\nManuscriptMarker\n"
NOTES = ["NoteMarker", "次の観測"]
QUOTE = "ExcerptMarker 海📚"
PREFIX = "\ufeffBeforeMarker\r\n"
SOURCE = PREFIX + QUOTE + "\nAfterMarker"
START = len(PREFIX.encode())
END = START + len(QUOTE.encode())
WHOLE = "FullMarker"
LOCAL = "LocalMarker"
HIDDEN = "HiddenMarker"


def stamp(text):
    return hashlib.sha256(text.encode()).hexdigest()


def read_snapshot(binary, snapshot, expected):
    """Drive the actual JSONL tool server. Reassemble even short entries in pages."""
    with subprocess.Popen(
        [binary, "workspace-mcp"],
        env={**os.environ, "FUZUKUE_WORKSPACE": snapshot},
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    ) as proc:
        timer = Timer(10, proc.kill)
        timer.start()
        try:

            def send(method, number=None, **params):
                data = {"jsonrpc": "2.0", "method": method, "params": params}
                if number is not None:
                    data["id"] = number
                print(json.dumps(data), file=proc.stdin, flush=True)
                if number is not None:
                    result = json.loads(proc.stdout.readline())
                    assert result["id"] == number and "error" not in result
                    return result["result"]

            def call(tool, fail=False, **args):
                result = send("tools/call", 3, name=tool, arguments=args)
                assert result["isError"] == fail
                if not fail:
                    return json.loads(result["content"][0]["text"])

            send("initialize", 1, protocolVersion="2025-06-18", capabilities={})
            send("notifications/initialized")
            tools = send("tools/list", 2)["tools"]
            assert {t["name"] for t in tools} == {"workspace_list", "workspace_read"}
            assert all(t["annotations"]["readOnlyHint"] for t in tools)
            items = call("workspace_list")["items"]
            assert {i["name"]: i["length"] for i in items} == {
                name: len(value) for name, value in expected.items()
            }
            assert all(set(i) == {"name", "length"} for i in items)
            result = {}
            for name, value in expected.items():
                text = ""
                for offset in range(0, len(value), 7):
                    page = call("workspace_read", name=name, offset=offset, limit=7)
                    assert page["name"] == name and page["offset"] == offset
                    assert page["text"] == value[offset : offset + 7]
                    text += page["text"]
                    assert page["next"] == (
                        len(text) if len(text) < len(value) else None
                    )
                result[name] = text
            assert result == expected
            for name in (
                "material/other.txt",
                "material/資料.txt",
                "history",
                "../turn.json",
            ):
                call("workspace_read", fail=True, name=name)
            if "manuscript.yu" not in expected:
                for name in ("notes", "skill", "manuscript.yu"):
                    call("workspace_read", fail=True, name=name)
            call("workspace_read", fail=True, name="app.yu", limit=0)
            call("workspace_write", fail=True, name="app.yu", text="rejected")
            proc.stdin.close()
            assert proc.wait(timeout=5) == 0
            return result
        finally:
            timer.cancel()
            if proc.poll() is None:
                proc.kill()


def fake_codex(binary, argv, prompt):
    """Invoked by the server as a temporary executable instead of a real CLI."""
    assert argv[0] == "exec" and argv[-1] == "-"
    packet = json.loads(prompt.splitlines()[-1])
    assert "Marker" not in prompt + "\n".join(argv)
    assert "documents" not in packet["input"] and "references" not in packet["input"]
    opts = dict(
        option.split("=", 1)
        for option in argv
        if option.startswith("mcp_servers.fuzukue.")
    )
    assert json.loads(opts["mcp_servers.fuzukue.command"]) == binary
    assert json.loads(opts["mcp_servers.fuzukue.args"]) == ["workspace-mcp"]
    snapshot = json.loads(opts["mcp_servers.fuzukue.env.FUZUKUE_WORKSPACE"])
    expected = {"app.yu": APP}
    target = "app.yu"
    if packet["input"]["message"] == "edit paper":
        assert packet["input"]["app"] == KIND
        target = "manuscript.yu"
        expected.update(
            {
                target: PAPER,
                "notes": "\n".join(NOTES),
                "skill": SKILL,
                f"material/資料.txt [{START}..{END}]": QUOTE,
                "material/all.txt": WHOLE,
                "material/extract.pdf": LOCAL,
            }
        )
    else:
        assert packet["input"]["message"] == "edit app"
        assert packet["input"]["app"] is None
    docs = read_snapshot(binary, snapshot, expected)
    stage = packet["stage"]
    if stage["phase"] == "plan":
        return {"reply": "", "tasks": ["Check the target", "Review the references"]}
    if stage["phase"] == "worker":
        return {"report": f"checked {stage['index']}"}
    assert stage["phase"] == "synthesize"
    assert stage["reports"] == ["checked 0", "checked 1"]
    return {
        "reply": "review",
        "edits": [{"path": target, "text": docs[target] + "proposal\n"}],
    }


def check(call, root, until_complete, file):
    assert not call("list", "files")["demo"]
    call("create", "saved", source=PAPER)
    first = call("sync", "snapshot", app_id=KIND)
    call("state", "saved", app_id=KIND, base=first["known"]["app"], state=NOTES)
    for name, text in [("資料.txt", SOURCE), ("all.txt", WHOLE), ("other.txt", HIDDEN)]:
        (root / name).write_bytes(text.encode())
    current = call("sync", "snapshot", app_id=KIND)
    excerpt = {"name": "資料.txt", "sha256": stamp(SOURCE), "bytes": [START, END]}
    attachment = {"name": "extract.pdf", "attachment": LOCAL, "sha256": stamp(LOCAL)}
    scope = {
        "app_id": KIND,
        "known": current["known"],
        "selected": [excerpt, {"name": "all.txt", "sha256": stamp(WHOLE)}, attachment],
    }

    def reject(**changes):
        call(
            "ask",
            "error",
            id="rejected",
            app=APP,
            scope={**scope, **changes},
            message="edit paper",
        )

    # Modifying text outside the selected span also changes its pinned edition.
    (root / "資料.txt").write_bytes((SOURCE + "!").encode())
    reject()
    (root / "資料.txt").write_bytes(SOURCE.encode())
    reject(known=first["known"])
    reject(known={**current["known"], "source": stamp("stale")})
    reject(selected=[{**excerpt, "bytes": [START, END - 1]}])
    reject(selected=[{**attachment, "attachment": "different"}])
    assert call("sync", "snapshot", app_id=KIND)["chat"] == []

    call("ask", "accepted", id="paper", app=APP, scope=scope, message="edit paper")
    [turn] = until_complete(call, "paper")["chat"]
    assert turn["phase"] == "proposed" and turn["document_edit"], turn
    assert turn["manuscript"] == stamp(PAPER) and turn["base"] == stamp(APP)
    assert len(turn["tasks"]) == 2
    assert call("proposal", "proposal", id="paper")["source"] == PAPER + "proposal\n"
    assert (root / file).read_bytes() == PAPER.encode()

    # Global dialogue has a separate history and no access to document notes.
    def global_call(op, expect, **args):
        return call(op, expect, file=DIALOGUE, **args)

    blank = global_call("sync", "snapshot")
    assert blank["inputs"] == {} and blank["source"] == "" and blank["chat"] == []
    global_call("ask", "error", id="wrong", app=APP, scope=scope, message="edit app")
    global_call("ask", "accepted", id="app", app=APP, message="edit app")
    [other] = until_complete(call, "app", DIALOGUE)["chat"]
    assert other["phase"] == "proposed" and not other["document_edit"], other
    assert other["base"] == stamp(APP) and other["manuscript"] == ""
    assert global_call("proposal", "proposal", id="app")["source"] == APP + "proposal\n"
    assert call("sync", "snapshot")["chat"] == [turn]
    assert call("list", "files")["files"] == [file]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    binary = parser.parse_args().server.resolve(strict=True)
    v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        root = temp / "documents"
        root.mkdir()
        fake = temp / "fake-codex"
        fake.write_text(
            "#!/usr/bin/env python3\nimport json, runpy, sys\n"
            f"invoke = runpy.run_path({str(Path(__file__).resolve())!r})['fake_codex']\n"
            f"print(json.dumps(invoke({str(binary)!r}, sys.argv[1:], sys.stdin.read())))\n",
            encoding="utf-8",
        )
        fake.chmod(0o700)
        cmd = [
            binary,
            "--root",
            root,
            "--home",
            temp / "state",
            "--listen",
            "127.0.0.1:0",
            "--codex",
            fake,
        ]
        env = {"PATH": os.environ["PATH"], "HOME": folder, "LANG": "C.UTF-8"}
        with subprocess.Popen(
            cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, env=env
        ) as server:
            timer = Timer(45, server.kill)
            timer.start()
            try:
                line = server.stdout.readline().decode().strip()
                assert line.startswith("LISTEN 127.0.0.1:"), line
                with v3["client"](("127.0.0.1", int(line.rsplit(":", 1)[1]))) as call:
                    check(call, root, v3["until_complete"], v3["FILE"])
            finally:
                timer.cancel()
                server.kill()
    print(
        "v3 workspace MCP: offline CLI, scoped excerpts, stale editions, dialogue and proposals passed"
    )


if __name__ == "__main__":
    main()
