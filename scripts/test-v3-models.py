#!/usr/bin/env python3
"""Check v3 model settings and routing over loopback with an offline CLI.

Linux and macOS: python3 scripts/test-v3-models.py /path/to/fuzukue-v3-server
"""

import argparse
import json
import os
import runpy
import socket
import subprocess
import tempfile
from contextlib import contextmanager
from pathlib import Path
from threading import Timer

DIALOGUE = ":dialogue"
EMPTY = {"default": "", "rules": []}
PREFERENCES = {
    "default": "model-general",
    "rules": [
        {"app": "", "condition": "軽い依頼", "model": "model-fast"},
        {"app": "book", "condition": "章の推敲", "model": "model-editor"},
        {"app": "research", "condition": "研究の検証", "model": "model-review"},
        {"app": "", "condition": "大量の作業", "model": "model-large"},
        {"app": DIALOGUE, "condition": "日程調整", "model": "model-planner"},
    ],
}


def catalog(stream):
    """Model listing never receives a chat prompt or a workspace."""
    for line in stream:
        message = json.loads(line)
        method = message["method"]
        if method == "initialized":
            continue
        if method == "initialize":
            body = {"userAgent": "test"}
        else:
            assert method == "model/list"
            assert message["params"]["includeHidden"] is False
            page = message["params"]["cursor"]
            assert page in (None, "more")
            row = {
                "model": "model-editor" if page else "model-general",
                "displayName": "Editor" if page else "General",
                "serviceTiers": [{"id": "priority", "name": "Fast"}] if page else [],
                "supportedReasoningEfforts": [
                    {"reasoningEffort": "medium"},
                    {"reasoningEffort": "high"},
                    {"reasoningEffort": "bogus"},
                ],
            }
            body = {
                "data": [
                    row,
                    row,
                    {"id": "--other"},
                    {"model": "private", "hidden": True},
                ],
                "nextCursor": None if page else "more",
            }
        print(json.dumps({"id": message["id"], "result": body}), flush=True)


def mock(args, prompt, log):
    """Log the model actually passed to each subprocess, without using credentials."""
    assert args[0] == "exec" and args[-1] == "-" and args.count("--model") <= 1
    assert args[args.index("--sandbox") + 1] == "read-only"
    # The fixture advertises the older CLI options. Passing the newer
    # switch to this CLI would reject the whole turn with exit code 2.
    assert "--no-subagents" not in args
    assert {"features.multi_agent=false", "features.multi_agent_v2=false"} <= set(args)
    model = args[args.index("--model") + 1] if "--model" in args else ""
    packet = json.loads(prompt.splitlines()[-1])
    stage = packet["stage"]
    phase = stage["phase"]
    message = packet["input"]["message"]
    if phase == "select":
        assert set(packet) == {"input", "stage"}
        assert set(packet["input"]) == {"app", "message"}
        assert set(stage) == {"conditions", "phase"}
        assert "PrivateMarker" not in prompt
        assert all("mcp_servers" not in a for a in args)
        assert all(rule["model"] not in prompt for rule in PREFERENCES["rules"])
        app = packet["input"]["app"] or DIALOGUE
        expected = [
            rule["condition"]
            for rule in PREFERENCES["rules"]
            if rule["app"] in ("", app)
        ]
        conditions = stage["conditions"]
        assert len(conditions) == len(expected)
        assert all(text.endswith(tail) for text, tail in zip(conditions, expected))
    # Record only successful assertions. A selector exception can legitimately
    # fall back to the default, so a model ID alone cannot prove selection ran.
    with open(log, "a", encoding="utf-8") as stream:
        entry = [message, phase, model]
        for arg in args:
            if arg.startswith("model_reasoning_effort="):
                entry.append(json.loads(arg.split("=", 1)[1]))
        tiers = [a for a in args if a.startswith("service_tier=")]
        if tiers and tiers != ['service_tier="default"']:
            assert tiers == ['service_tier="fast"']
            entry.append("fast")
        print(json.dumps(entry), file=stream)
    if phase == "select":
        if message == "判断できない場合":
            return {"choice": 999}
        return {"choice": expected.index(message) + 1 if message in expected else 0}
    if phase == "plan":
        if message == "章の推敲":
            return {"reply": "", "tasks": ["構成を点検", "言葉の統一を確認"]}
        return {"reply": "直接回答", "tasks": []}
    if phase == "worker":
        return {"report": stage["task"] + "済み"}
    assert phase == "synthesize" and len(stage["reports"]) == 2
    return {"reply": "推敲の提案", "edits": []}


@contextmanager
def server(binary, folder, cli, *, timeout=45):
    env = {"PATH": os.environ["PATH"], "HOME": str(folder), "LANG": "C.UTF-8"}
    cmd = [
        binary,
        "--root",
        folder / "documents",
        "--home",
        folder / "state",
        "--listen",
        "127.0.0.1:0",
        "--codex",
        cli,
    ]
    with subprocess.Popen(
        cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, env=env
    ) as proc:
        timer = Timer(timeout, proc.kill)
        timer.start()
        try:
            line = proc.stdout.readline().decode().strip()
            assert line.startswith("LISTEN 127.0.0.1:"), line
            yield "127.0.0.1", int(line.rsplit(":", 1)[1])
        finally:
            timer.cancel()
            proc.kill()


def settings(address, expect="models", *, op=None, **args):
    # Settings belong to the host. Unlike ordinary requests they have no file.
    data = json.dumps(
        {"op": op or ("set_models" if args else "models"), **args}
    ).encode()
    with (
        socket.create_connection(address, timeout=10) as sock,
        sock.makefile("rb") as f,
    ):
        sock.sendall(len(data).to_bytes(4, "big") + data)
        length = int.from_bytes(f.read(4), "big")
        assert 0 < length < 1 << 20
        reply = json.loads(f.read(length))
        assert reply["result"] == expect, reply
        return reply


def fixture(folder):
    log = folder / "calls.jsonl"
    fake = folder / "fake-codex"
    fake.write_text(
        "#!/usr/bin/env python3\nimport json, runpy, sys\n"
        "if sys.argv[1:] == ['exec', '--help']: print('--sandbox <MODE>'); sys.exit()\n"
        f"tools = runpy.run_path({str(Path(__file__).resolve())!r})\n"
        "if sys.argv[1]=='app-server': tools['catalog'](sys.stdin);sys.exit()\n"
        "mock = tools['mock']\n"
        f"print(json.dumps(mock(sys.argv[1:], sys.stdin.read(), {str(log)!r})))\n",
        encoding="utf-8",
    )
    fake.chmod(0o700)
    return log, fake


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    parser.add_argument("--previous-server", type=Path)
    args = parser.parse_args()
    binary = args.server.resolve(strict=True)
    v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        (folder / "documents").mkdir()
        log, fake = fixture(folder)

        def ask(call, key, message, expected, app=None, *, select=True, effort="", fast=False):
            file = v3["FILE"] if app else DIALOGUE
            params = {}
            if app:
                state = call("sync", "snapshot", file=file, app_id=app)
                params = {
                    "scope": {"app_id": app, "known": state["known"], "selected": []},
                    "app": "-- skill: PrivateMarker\n",
                }
            log.write_text("", encoding="utf-8")
            call("ask", "accepted", file=file, id=key, message=message, **params)
            turn = v3["until_complete"](call, key, file, app_id=app or "")["chat"][-1]
            assert turn["demo"] is False
            assert turn.get("effort", "") == effort
            assert turn.get("fast", False) is fast
            assert turn["phase"] == "done" and turn.get("model", "") == expected, turn
            calls = [json.loads(line) for line in log.read_text().splitlines()]
            stages = ["plan"]
            if message == "章の推敲":
                stages += ["worker", "worker", "synthesize"]
            expected_calls = [[message, s, expected] for s in stages]
            for entry in expected_calls:
                if effort:
                    entry.append(effort)
                if fast:
                    entry.append("fast")
            if select:
                # The selector precedes every answer and always stays cheap.
                expected_calls.insert(0, [message, "select", PREFERENCES["default"], "low"])
            assert calls == expected_calls, calls
            return turn

        with server(binary, folder, fake) as address, v3["client"](address) as call:
            call("create", "saved", source="...\n\nPrivateMarker\n")
            ask(call, "before", "未設定", "", select=False)
            initial = settings(address)
            stale = settings(address)["revision"]
            assert initial["models"] == EMPTY
            saved = settings(address, base=initial["revision"], models=PREFERENCES)
            assert saved["models"] == PREFERENCES and saved["revision"] != stale
            settings(address, "conflict", base=stale, models=EMPTY)
            for invalid in [
                {"default": "--help", "rules": []},
                {"default": "claude:sonnet", "rules": []},
                {"default": "", "rules": [dict(PREFERENCES["rules"][0], model="openrouter:example/model")]},
                {
                    "default": "",
                    "rules": [dict(PREFERENCES["rules"][0], condition=" ")],
                },
            ]:
                settings(address, "error", base=saved["revision"], models=invalid)
            assert settings(address) == saved
            paper = [
                ask(call, "book", "章の推敲", "model-editor", "book"),
                ask(call, "other", "章の推敲", "model-general", "reading"),
                ask(call, "large", "大量の作業", "model-large", "reading"),
                ask(call, "bad", "判断できない場合", "model-general", "research"),
            ]
            talk = ask(call, "date", "日程調整", "model-planner")

        with server(binary, folder, fake) as address, v3["client"](address) as call:
            assert settings(address) == saved
            assert not call("sync", "snapshot")["chat"]
            assert call("sync", "snapshot", app_id="book")["chat"] == paper[:1]
            assert call("sync", "snapshot", app_id="reading")["chat"] == paper[1:3]
            assert call("sync", "snapshot", app_id="research")["chat"] == paper[3:]
            assert call("sync", "snapshot", file=DIALOGUE)["chat"][-1] == talk
            ask(call, "after", "研究の検証", "model-review", "research")
            settings(
                address, base=saved["revision"], models={"default": "new", "rules": []}
            )
            ask(call, "fixed", "軽い依頼", "new", "book", select=False)
            assert call("sync", "snapshot", app_id="book")["chat"][0] == paper[0]
            assert call("sync", "snapshot", app_id="research")["chat"][0] == paper[3]
            listing = settings(address, "model_catalog", op="model_catalog")
            assert [o["model"] for o in listing["options"]] == [
                "model-general",
                "model-editor",
            ]
            assert all(o["efforts"] == ["medium", "high"] for o in listing["options"])
            assert [o.get("supports_fast", False) for o in listing["options"]] == [False, True]
            new = dict(PREFERENCES, effort="medium")
            new["rules"] = [dict(row, effort="high") for row in PREFERENCES["rules"]]
            new["rules"][1]["fast"] = True
            base = settings(address)["revision"]
            settings(address, "error", op="set_model_preferences", base=base,
                     models=dict(EMPTY, fast=True))
            settings(
                address,
                "error",
                op="set_model_preferences",
                base=base,
                models=dict(new, effort="bad"),
            )
            selected = settings(
                address, op="set_model_preferences", base=base, models=new
            )
            assert selected["models"] == new
            assert settings(address)["models"] == PREFERENCES
            assert json.loads((folder / "state/models.json").read_text()) == PREFERENCES
            settings(address, "error", base=selected["revision"], models=PREFERENCES)
        if args.previous_server:
            with server(
                args.previous_server.resolve(strict=True), folder, fake
            ) as address:
                assert settings(address)["models"] == PREFERENCES
        with server(binary, folder, fake) as address, v3["client"](address) as call:
            assert settings(address, op="model_preferences") == selected
            ask(call, "tuned", "章の推敲", "model-editor", "book", effort="high", fast=True)
            ask(call, "untuned", "章の推敲", "model-general", "reading", effort="medium")
            selected = settings(address, op="set_model_preferences", base=selected["revision"],
                                models=dict(default="model-editor", fast=True, rules=[]))
            ask(call, "fast-default", "章の推敲", "model-editor", "book", select=False, fast=True)
            settings(
                address,
                op="set_model_preferences",
                base=selected["revision"],
                models=PREFERENCES,
            )
            assert not list((folder / "state").glob("reasoning-*.json"))
    print(
        "v3 models: persistence, conflict, app scope, CLI selection and turn history passed"
    )


if __name__ == "__main__":
    main()
