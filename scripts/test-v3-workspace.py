#!/usr/bin/env python3
"""Exercise a real local v3 server and its workspace MCP with an offline Codex stand-in.

Linux: python3 scripts/test-v3-workspace.py /path/to/fuzukue-v3-server
Add --apps-from crates/fuzukue/src/v3 to test the four bundled app sources.
Use --allow-legacy-notes only with an older server that lacks notes.json.
Only loopback, temporary files and Python's standard library are used.
"""

import argparse
import base64
import hashlib
import json
import os
import runpy
import subprocess
import tempfile
from pathlib import Path
from threading import Timer

DIALOGUE = ":dialogue"
PNG = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))["PNG"]
KIND = "test-app"
SKILL = "SkillMarker"
APP = f'-- skill: {SKILL}\nmy title = "AppMarker"\n'
PAPER = "...\n\nManuscriptMarker\n"
NOTES = ["NoteMarker", "次の観測\n定義から始める", "", "常体"]
QUOTE = "ExcerptMarker 海📚"
PREFIX = "\ufeffBeforeMarker\r\n"
SOURCE = PREFIX + QUOTE + "\nAfterMarker"
START = len(PREFIX.encode())
END = START + len(QUOTE.encode())
WHOLE = "FullMarker"
LOCAL = "LocalMarker"
HIDDEN = "HiddenMarker"
BUILTINS = ("studio", "reading", "book", "research")


def stamp(text):
    return hashlib.sha256(text.encode()).hexdigest()


def builtin(directory, kind):
    assert kind in BUILTINS
    base = Path(directory)
    path = (base if kind == "studio" else base / "apps") / f"{kind}.yu"
    app = path.read_bytes().decode("utf-8")
    # Check every skill line, including any that a stray blank or a preceding
    # comment would cause the server's leading-block parser to skip.
    lines = app.splitlines()
    header = [line for line in lines if line.startswith("-- skill: ")]
    assert len(header) > 1 and lines[: len(header)] == header, path
    skill = "\n".join(line.removeprefix("-- skill: ") for line in header)
    notes = {
        "studio": ["NoteMarker\nあとで確認", "2", "入門", "", "常体\n句点は。"],
        "reading": [
            "見本 p.2",
            "NoteMarker\n補足",
            "",
            "要再読",
            "A",
            "B",
            "",
            "A → B",
        ],
        "book": [
            "NoteMarker",
            "はじめに\n\n応用",
            "2",
            "",
            "下書き",
            "【C1】\n定義",
            "1",
            "",
            "応用 → C1",
        ],
        "research": [
            "NoteMarker",
            "",
            "観察\n資料A",
            "再測定",
            "保留",
            "",
            "修正先",
            "未対応",
            "2",
            "1",
        ],
    }[kind]
    if kind == "book" and r'\editor("depth",' in app:
        notes.extend(["常体\n数式を使う", "既習事項を明記"])
    return app, skill, notes


def guides(kind):
    """The exact selected app pair, from the release checkout or a small fixture."""
    profile = {"studio": "writing"}.get(kind, kind)
    result, paths = {}, {}
    for key in ("common", profile):
        name = "v3-" + ("manuscript" if key == "common" else key)
        path = f"skills/{name}/SKILL.md"
        root = os.environ.get("FUZUKUE_RELEASE_APPS")
        value = (Path(root) / path).read_text() if root else (
            f"---\nname: {name}\ndescription: Fixture\n---\n\n# {name}\n\n試験用の手引き。\n"
        )
        result[key] = paths[path] = value
    return result, paths


def read_snapshot(binary, snapshot, expected, allow_legacy_notes=False, inbox=False):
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
            coordinator = json.loads(Path(snapshot).read_text()).get("propose", False)
            advertised = {"workspace_list", "workspace_read"}
            if coordinator:
                advertised.add("workspace_progress")
            assert {t["name"] for t in tools} == advertised
            call("workspace_progress", fail=True, text='{"edits":[]}')
            call("workspace_progress", fail=True, text=" ")
            call("workspace_progress", fail=True, text="長" * 4097)
            call("workspace_progress", fail=True, text="進捗", private="no")
            if not coordinator:
                call("workspace_progress", fail=True, text="worker")
            assert all(t["annotations"]["readOnlyHint"] for t in tools)
            items = call("workspace_list")["items"]
            if (
                allow_legacy_notes
                and "notes" in expected
                and not any(item["name"] == "notes.json" for item in items)
            ):
                call("workspace_read", fail=True, name="notes.json")
                expected.pop("notes.json")
            if inbox:
                by_name = {i["name"]: i for i in items}
                assert by_name["inbox/図.png"]["mime"] == "image/png"
                assert by_name["inbox/Proof.lean"]["mime"] == "text/plain"
                pages = call(
                    "workspace_read", name="inbox/Proof.lean", offset=1, limit=5
                )
                assert pages["text"] == "Proof" and pages["next"] == 6
                result = send(
                    "tools/call",
                    4,
                    name="workspace_read",
                    arguments={"name": "inbox/図.png"},
                )
                assert result["content"] == [
                    {"type": "image", "data": PNG, "mimeType": "image/png"}
                ]
                call("workspace_read", fail=True, name="inbox/../Proof.lean")
                assert not any("path" in i for i in items)
                items = [i for i in items if not i["name"].startswith("inbox/")]
            assert {i["name"]: i["length"] for i in items} == {
                name: len(value) for name, value in expected.items()
            }
            assert all(set(i) == {"name", "length"} for i in items)
            result = {}
            for name, value in expected.items():
                text = ""
                limit = 7 if len(value) < 1024 else 251
                for offset in range(0, len(value), limit):
                    page = call("workspace_read", name=name, offset=offset, limit=limit)
                    assert page["name"] == name and page["offset"] == offset
                    assert page["text"] == value[offset : offset + limit]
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
                for name in ("notes", "notes.json", "skill", "manuscript.yu"):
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


SKILL_REQUEST = "このアプリのスキルに、記号を初出で定義することを追記して。"


def fake_codex(binary, argv, prompt, apps_from=None, allow_legacy_notes=False):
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
    if packet["input"]["message"] in ("upload", "follow up"):
        assert PNG not in prompt and "ProofMarker" not in prompt
        assert ("Proof.lean" in prompt) == (packet["input"]["message"] == "upload")
        read_snapshot(binary, snapshot, {"app.yu": APP}, inbox=True)
        return {"reply": "read", "tasks": []}
    expected = {"app.yu": APP}
    target = "app.yu"
    if packet["input"]["message"] in ("edit paper", SKILL_REQUEST):
        kind = packet["input"]["app"]
        if kind == KIND:
            skill, notes = SKILL, NOTES
        else:
            assert apps_from is not None
            expected["app.yu"], skill, notes = builtin(apps_from, kind)
            assert skill not in prompt
            if not allow_legacy_notes:
                _, paths = guides(kind)
                assert packet["app_guidance"] == paths
                expected.update(paths)
        target = "manuscript.yu"
        expected.update(
            {
                target: PAPER,
                "notes": "\n".join(notes),
                "notes.json": json.dumps(
                    notes, ensure_ascii=False, separators=(",", ":")
                ),
                "skill": skill,
                f"material/資料.txt [{START}..{END}]": QUOTE,
                "material/all.txt": WHOLE,
                "material/extract.pdf": LOCAL,
            }
        )
    else:
        assert packet["input"]["message"] == "edit app"
        assert packet["input"]["app"] is None
    docs = read_snapshot(binary, snapshot, expected, allow_legacy_notes)
    stage = packet["stage"]
    if stage["phase"] == "plan":
        return {"reply": "", "tasks": ["Check the target", "Review the references"]}
    if stage["phase"] == "worker":
        return {"report": f"checked {stage['index']}"}
    assert stage["phase"] == "synthesize"
    assert stage["reports"] == ["checked 0", "checked 1"]
    if packet["input"]["message"] == SKILL_REQUEST:
        target = next(name for name in paths if name != "skills/v3-manuscript/SKILL.md")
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
    excerpt, whole, attachment = selected()
    scope = {
        "app_id": KIND,
        "known": current["known"],
        "selected": [excerpt, whole, attachment],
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
    [turn] = until_complete(call, "paper", app_id=KIND)["chat"]
    assert turn["phase"] == "proposed" and turn["document_edit"], turn
    assert turn["manuscript"] == stamp(PAPER) and turn["base"] == stamp(APP)
    assert len(turn["tasks"]) == 2
    assert (
        call("proposal", "proposal", id="paper", app_id=KIND)["source"]
        == PAPER + "proposal\n"
    )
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
    assert call("sync", "snapshot", app_id=KIND)["chat"] == [turn]
    assert not call("sync", "snapshot")["chat"]
    assert call("list", "files")["files"] == [file]


def check_inbox(call, wait):
    files = [
        {"name": "図.png", "data": PNG},
        {"name": "Proof.lean", "data": base64.b64encode(b"#ProofMarker").decode()},
    ]

    def ask(status, **args):
        call("ask", status, file=DIALOGUE, app=APP, **args)

    for invalid in ("../file", "dir/file", "x\\file", "a\nb", ""):
        ask(
            "error",
            id="bad",
            message="upload",
            attachments=[files[0], {"name": invalid, "data": PNG}],
        )
    assert not call("sync", "snapshot", file=DIALOGUE)["inbox"]
    ask("accepted", id="upload", message="upload", attachments=files)
    first = wait(call, "upload", DIALOGUE)
    assert first["chat"][-1]["reply"] == "read", first["chat"][-1]
    assert first["chat"][-1]["attachments"] == ["図.png", "Proof.lean"]
    ask("accepted", id="upload", message="upload", attachments=files)
    ask("error", id="upload", message="upload", attachments=files[:1])
    call("read_inbox", "error", name="図.png")
    assert call("read_inbox", "material", file=DIALOGUE, name="図.png")["bytes"] == PNG
    ask("accepted", id="later", message="follow up")
    later = wait(call, "later", DIALOGUE)
    assert later["chat"][-1]["reply"] == "read"
    assert later["inbox"] == first["inbox"]
    assert "inbox" not in call("sync", "snapshot", file=DIALOGUE, known=later["known"])


def selected():
    return [
        {"name": "資料.txt", "sha256": stamp(SOURCE), "bytes": [START, END]},
        {"name": "all.txt", "sha256": stamp(WHOLE)},
        {"name": "extract.pdf", "attachment": LOCAL, "sha256": stamp(LOCAL)},
    ]


def check_apps(call, until_complete, directory, legacy=False):
    for kind in BUILTINS:
        app, skill, notes = builtin(directory, kind)
        file = f"{kind}.yu"
        call("create", "saved", file=file, source=PAPER)
        first = call("sync", "snapshot", file=file, app_id=kind)
        call(
            "state",
            "saved",
            file=file,
            app_id=kind,
            base=first["known"]["app"],
            state=notes,
        )
        current = call("sync", "snapshot", file=file, app_id=kind)
        assert current["app"] == notes
        scope = {"app_id": kind, "known": current["known"], "selected": selected()}
        call(
            "ask",
            "accepted",
            file=file,
            id=kind,
            **({} if legacy else {"skills": guides(kind)[0]}),
            app=app,
            scope=scope,
            message="edit paper",
        )
        [turn] = until_complete(call, kind, file, kind)["chat"]
        assert turn["phase"] == "proposed" and turn["document_edit"], turn
        assert turn["base"] == stamp(app) and turn["manuscript"] == stamp(PAPER)
        assert [t["report"] for t in turn["tasks"]] == ["checked 0", "checked 1"]
        assert (
            call("proposal", "proposal", file=file, id=kind, app_id=kind)["source"]
            == PAPER + "proposal\n"
        )
        if not legacy:
            request = "skill-" + kind
            controls, _ = guides(kind)
            profile = "writing" if kind == "studio" else kind
            fresh = call("sync", "snapshot", file=file, app_id=kind)
            call("ask", "accepted", file=file, id=request, skills=controls, app=app,
                 scope={**scope, "known": fresh["known"]}, message=SKILL_REQUEST)
            state = until_complete(call, request, file, kind)
            change = state["chat"][-1]
            assert change["phase"] == "proposed" and change["skill_edit"] == profile, change
            assert not change["document_edit"] and not change.get("journal")
            assert change["skill_bases"] == {k: stamp(v) for k, v in controls.items()}
            assert state["known"]["source"] == stamp(PAPER)
            assert state["known"]["app"] == fresh["known"]["app"]
            revised = call("proposal", "skill_proposal", file=file, id=request, app_id=kind)
            assert revised["source"] == controls[profile] + "proposal\n"
            print(f"{kind}: natural-language skill edit preserved the app, notes and manuscript")
        print(
            f"{kind} ({len(skill)} skill characters, {len(notes)} input fields): "
            "plan, both workers and synthesis read the full skill, notes and selected materials"
        )


def check_skill_changes(call, until_complete):
    assert call("list", "files")["app_skills"]
    controls = guides("research")[0]
    source = controls["research"]
    message = "/skill 研究 追記 実行条件を記す。"
    thread = call("create_research", "thread")["thread"]["key"]
    call("ask", "error", id="wrong", message=message, file=thread, skills={"writing": source})
    call("ask", "error", id="invalid", message=message, file=thread, skills={"research": "bad"})
    call("ask", "accepted", id="guide", file=thread, message=message, skills={"research": source})
    turn = until_complete(call, "guide", thread)["chat"][-1]
    assert turn["phase"] == "proposed" and turn["skill_edit"] == "research", turn
    assert not turn["document_edit"] and not turn.get("journal")
    assert turn["skill_bases"] == {"research": stamp(source)}
    proposal = call("proposal", "skill_proposal", file=thread, id="guide")["source"]
    assert proposal == source + "\n実行条件を記す。\n"
    call("ask", "error", id="guide", file=thread, message=message, skills={"research": proposal})
    call("ask", "accepted", id="again", file=thread, message="/skill 研究", skills={"research": proposal})
    reply = until_complete(call, "again", thread)["chat"][-1]["reply"]
    assert proposal.strip() in reply
    print("research: scoped skill proposal, stale retry rejection and reread passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    parser.add_argument(
        "--apps-from", type=Path, help="v3 directory with studio.yu and apps/*.yu"
    )
    parser.add_argument(
        "--allow-legacy-notes",
        action="store_true",
        help="permit only a missing notes.json entry on older servers",
    )
    args = parser.parse_args()
    if args.allow_legacy_notes:
        print(
            "Legacy mode: joined notes are required, notes.json is optional. "
            "Joined notes alone do not preserve field boundaries."
        )
    binary = args.server.resolve(strict=True)
    apps_from = str(args.apps_from.resolve(strict=True)) if args.apps_from else None
    v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        root = temp / "documents"
        root.mkdir()
        fake = temp / "fake-codex"
        fake.write_text(
            "#!/usr/bin/env python3\nimport json, runpy, sys\n"
            "if sys.argv[1:] == ['exec', '--help']: print('--no-subagents'); sys.exit()\n"
            f"invoke = runpy.run_path({str(Path(__file__).resolve())!r})['fake_codex']\n"
            f"print(json.dumps(invoke({str(binary)!r}, sys.argv[1:], sys.stdin.read(), {apps_from!r}, {args.allow_legacy_notes})))\n",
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
        if os.environ.get("FUZUKUE_RELEASE_APPS"):
            # The CLI clears the environment, so give the fixture its own
            # read-only path for the independent expectation.
            directory = str(Path(os.environ["FUZUKUE_RELEASE_APPS"]).resolve())
            fake.write_text(fake.read_text().replace("import json, runpy, sys", "import json, runpy, sys, os\nos.environ['FUZUKUE_RELEASE_APPS'] = " + repr(directory)))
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
                    if not args.allow_legacy_notes:
                        check_inbox(call, v3["until_complete"])
                    if apps_from:
                        check_apps(call, v3["until_complete"], apps_from, args.allow_legacy_notes)
                        if not args.allow_legacy_notes:
                            check_skill_changes(call, v3["until_complete"])
            finally:
                timer.cancel()
                server.kill()
        if not args.allow_legacy_notes:
            with (
                v3["server"](binary, root, temp / "state") as addr,
                v3["client"](addr) as restored,
            ):
                assert (
                    restored("read_inbox", "material", file=DIALOGUE, name="図.png")[
                        "bytes"
                    ]
                    == PNG
                )
                restored(
                    "ask",
                    "accepted",
                    file=DIALOGUE,
                    id="copy",
                    message="files",
                    app=APP,
                    attachments=[
                        {"name": "図.png", "data": PNG},
                        {
                            "name": "図.png",
                            "data": base64.b64encode(b"another").decode(),
                        },
                    ],
                )
                done = v3["until_complete"](restored, "copy", DIALOGUE)
                assert [item["name"] for item in done["inbox"]] == [
                    "図.png",
                    "Proof.lean",
                    "(2) 図.png",
                ]
                assert (
                    restored("read_inbox", "material", file=DIALOGUE, name="図.png")[
                        "bytes"
                    ]
                    == PNG
                )
    print(
        "v3 workspace MCP: offline CLI, scoped excerpts, stale editions, dialogue and proposals passed"
    )


if __name__ == "__main__":
    main()
