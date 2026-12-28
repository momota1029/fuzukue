#!/usr/bin/env python3
"""Use actual stdio frames to test the Zed code action and checkout handling."""
import json
import os
import queue
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import urlsplit
from urllib.request import url2pathname

SERVER, LSP = [Path(arg).resolve() for arg in sys.argv[1:]]
COMMAND = "yumark.syncManuscript"

# Stop just before the real plan is delivered. The editor must keep
# responding to queries and see an intervening unsaved change.
GATE = r"""#!/usr/bin/env python3
import json, os, subprocess, sys, time
from pathlib import Path
raw = sys.stdin.buffer.read()
data = json.loads(raw)
result = subprocess.check_output([os.environ["REAL_SERVER"], *sys.argv[1:]], input=raw, timeout=90)
if data.get("action","plan") == "plan" and Path("hold").exists():
    Path("planned").touch()
    for _ in range(800):
        if not Path("hold").exists():
            break
        time.sleep(.025)
    else:
        sys.exit(10)
if data.get("action") == "positions" and Path("replace").exists():
    Path("replace").replace("proof.tex")
sys.stdout.buffer.write(result)
"""


def run(root):
    backend = root / "sync helper"
    backend.write_text(GATE, encoding="utf8")
    backend.chmod(0o700)
    draft = root / "main.yu"
    tex = root / "main.tex"
    part = root / "proof.tex"
    tex.write_text("\\documentclass{amsart}\n\\begin{document}\n\\input{proof}\n\\end{document}\n")
    part.write_text("Here is a proof.\n")
    env = dict(os.environ, REAL_SERVER=str(SERVER), FUZUKUE_SYNC_SERVER=str(backend))
    process = subprocess.Popen(
        [LSP], cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    )
    frames = queue.Queue()

    def reader():
        while line := process.stdout.readline():
            count = int(line.split(b":", 1)[1].strip())
            assert process.stdout.readline() == b"\r\n"
            frames.put(json.loads(process.stdout.read(count)))

    def send(method=None, params=None, **fields):
        if method:
            fields.update(method=method, params=params or {})
        data = json.dumps(dict(jsonrpc="2.0", **fields)).encode()
        process.stdin.write(b"Content-Length: %d\r\n\r\n" % len(data) + data)
        process.stdin.flush()

    def receive(method=None, request=None):
        while True:
            body = frames.get(timeout=15)
            if body.get("method") == "textDocument/publishDiagnostics":
                continue
            assert "error" not in body, body
            if method:
                assert body["method"] == method, body
                return body
            assert request and body["id"] == request, body
            return body["result"]

    def opened(path, language):
        send("textDocument/didOpen", {"textDocument": {
            "uri": path.as_uri(), "languageId": language, "version": 1,
            "text": path.read_text(encoding="utf8"),
        }})

    def edit(path, version, text):
        send("textDocument/didChange", {"textDocument": {
            "uri": path.as_uri(), "version": version,
        }, "contentChanges": [{"text": text}]})

    def lens(path, number):
        send("textDocument/codeLens", {"textDocument": {"uri": path.as_uri()}}, id=number)
        button = receive(request=number)[0]["command"]
        assert button["command"] == COMMAND and button["arguments"] == [path.as_uri()]
        return button

    def synchronize(button, number):
        send("workspace/executeCommand", button, id=number)
        assert receive(request=number) is None

    def proof_position(path):
        lines = path.read_text(encoding="utf8").splitlines()
        row = next(i for i, line in enumerate(lines) if "Here is a proof." in line)
        return {"line": row, "character": lines[row].index("proof") + 1}

    def jump(path, destination, number):
        at = proof_position(path)
        send("textDocument/codeAction", {
            "textDocument": {"uri": path.as_uri()}, "range": {"start": at, "end": at},
        }, id=number)
        button = next(action for action in receive(request=number)
                      if action["command"] == "yumark.jumpManuscript")
        synchronize(button, number + 1)
        shown = receive("window/showDocument")
        assert shown["params"]["uri"] == destination.as_uri(), shown
        assert shown["params"]["selection"]["start"] == proof_position(destination), shown
        send(id=shown["id"], result={"success": True})
        return button

    def event(path):
        send("workspace/didChangeWatchedFiles", {"changes": [{"uri": path.as_uri(), "type": 2}]})

    def notice(fragment):
        info = receive("window/showMessage")["params"]
        assert fragment in info["message"], info

    threading.Thread(target=reader, daemon=True).start()
    try:
        send("initialize", {"rootUri": root.as_uri(), "capabilities": {
            "window": {"showDocument": {"support": True}},
            "workspace": {"didChangeWatchedFiles": {"dynamicRegistration": True}}
        }}, id=1)
        assert COMMAND in receive(request=1)["capabilities"]["executeCommandProvider"]["commands"]
        send("initialized")
        registration = receive("client/registerCapability")
        send(id=registration["id"], result=None)
        opened(tex, "latex")
        button = lens(tex, 2)
        send("textDocument/codeAction", {"textDocument": {"uri": tex.as_uri()}}, id=20)
        commands = receive(request=20)
        assert commands[0] == button and len(commands) == 2
        pdf_button = commands[1]
        assert pdf_button["command"] == "yumark.previewManuscript"
        edit(tex, 2, tex.read_text().replace("input{proof}", "input{proof}\nAdditional material."))
        synchronize(pdf_button, 21)
        preview = receive("window/showDocument")
        assert preview["params"]["external"] is True
        address = urlsplit(preview["params"]["uri"])
        pdf = Path(url2pathname(address.path))
        assert address.scheme == "file" and not pdf.is_relative_to(root)
        assert pdf.read_bytes().startswith(b"%PDF-") and not draft.exists()
        assert "Additional" not in tex.read_text() and not tex.with_suffix(".pdf").exists()
        send(id=preview["id"], result={"success": True})
        edit(tex, 3, tex.read_text())
        hold = root / "hold"
        hold.touch()
        synchronize(button, 3)
        for _ in range(200):
            if (root / "planned").exists():
                break
            time.sleep(.025)
        assert (root / "planned").exists()
        edit(tex, 4, tex.read_text() + "% unsaved edit\n")
        lens(tex, 4)
        hold.unlink()
        notice("保存")
        assert not draft.exists()
        edit(tex, 5, tex.read_text())
        synchronize(button, 5)
        notice("同期完了")
        assert "Here is a proof." in draft.read_text(encoding="utf8")
        send("textDocument/didClose", {"textDocument": {"uri": tex.as_uri()}})
        opened(draft, "yulang-yumark")
        forward = jump(draft, part, 32)
        opened(part, "latex")
        jump(part, draft, 34)
        edit(part, 2, "% local edit\n" + part.read_text())
        synchronize(forward, 36)
        notice("保存")
        send("textDocument/didClose", {"textDocument": {"uri": part.as_uri()}})
        # A checkout can replace a closed target after the server has
        # returned its positions. Do not jump to that stale offset.
        original = part.read_bytes()
        (root / "replace").write_text("different text\n")
        synchronize(forward, 37)
        notice("再読み込み")
        part.write_bytes(original)
        # The watched file can be replaced before the subscription round
        # trip has completed. The first notification must not get lost.
        for n, word in enumerate(["lemma", "claim"], 2):
            temp = root / "new"
            temp.write_text(f"Here is a {word}.\n")
            temp.replace(part)
            event(part)
            notice("同期完了")
            value = draft.read_text(encoding="utf8")
            assert f"Here is a {word}." in value
            edit(draft, n, value)
        local = value.replace("Here", "There")
        draft.write_text(local, encoding="utf8")
        edit(draft, 4, local)
        part.write_text("Here is a theorem.\n")
        event(part)
        notice("自分の変更")
        combined = draft.read_text(encoding="utf8")
        assert "There is a theorem." in combined
        assert part.read_text() == "Here is a theorem.\n"
        edit(draft, 5, combined)
        synchronize(lens(draft, 6), 7)
        notice("同期完了")
        assert part.read_text() == "There is a theorem.\n"
        draft.write_text(combined.replace("a theorem.", "a definition."), encoding="utf8")
        edit(draft, 6, draft.read_text(encoding="utf8"))
        part.write_text("There is a proposition.\n")
        synchronize(lens(draft, 8), 9)
        choice = receive("window/showMessageRequest")
        actions = choice["params"]["actions"]
        send(id=choice["id"], result=next(a for a in actions if "TeX" in a["title"]))
        notice("同期完了")
        assert "There is a proposition." in draft.read_text(encoding="utf8")
        send("shutdown", id=10)
        assert receive(request=10) is None
        send("exit")
        assert process.wait(timeout=5) == 0
        assert not pdf.exists()
        print("LSP: live edits during a plan, creation, two replacements, incoming merge and conflict OK")
    finally:
        (root / "hold").unlink(missing_ok=True)
        if process.poll() is None:
            process.kill()
        process.wait()


with tempfile.TemporaryDirectory(prefix="yulang lsp ") as temp:
    run(Path(temp).resolve())
