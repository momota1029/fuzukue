"""Two clients and the real stdio MCP transport, using only a local test CLI."""

import json
import os
import runpy
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
THREAD = ":dialogue"
PROJECT = "原稿/study"
LIBRARY = "原稿/reference"
SAMPLE = """use std::mark::format::*
use std::mark::typeset::*
use std::mark::article::*

write_article manuscript::get()

...

# First lemma

Proof.
"""


def fixture(folder, root):
    study = root / "study"
    cards = study / "harness/cards"
    cards.mkdir(parents=True)
    (cards / "lemma.md").write_text("---\nid: L1\n---\nFirst lemma")
    (study / "main.tex").write_text(r"\section{First lemma}")
    (study / "Proof.lean").write_text("example : True := by trivial")
    (study / "ref.bib").write_text("@book{demo, title={Demo}}")
    (study / "existing.yu").write_text(SAMPLE)
    (study / "private.txt").write_text("Excluded")
    (study / "other").symlink_to(root / "reference", target_is_directory=True)
    for name in ["lemma-2026", "private-key"]:
        directory = root / "reference" / name
        directory.mkdir(parents=True)
        (directory / "ref.toml").write_text('title = "' + name + '"')
    fake = folder / "codex-fixture"
    fake.write_text(
        "#!/usr/bin/env python3\nimport sys,runpy,json\nif sys.argv[1:]==['exec','--help']:print('--no-subagents');sys.exit()\n"
        f"print(json.dumps(runpy.run_path({str(Path(__file__).resolve())!r})['invoke'](sys.argv[1:],sys.stdin.read())))\n"
    )
    fake.chmod(0o700)
    return fake


def invoke(argv, prompt):
    packet = json.loads(prompt.splitlines()[-1])
    assert "First lemma" not in prompt
    options = dict(
        a.split("=", 1) for a in argv if a.startswith("mcp_servers.fuzukue.")
    )
    binary = json.loads(options["mcp_servers.fuzukue.command"])
    snapshot = json.loads(options["mcp_servers.fuzukue.env.FUZUKUE_WORKSPACE"])
    with subprocess.Popen(
        [binary, "workspace-mcp"],
        env={**os.environ, "FUZUKUE_WORKSPACE": snapshot},
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    ) as proc:

        def rpc(method, **params):
            print(
                json.dumps(
                    {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
                ),
                file=proc.stdin,
                flush=True,
            )
            return json.loads(proc.stdout.readline())["result"]

        def call(tool, fail=False, **arguments):
            result = rpc("tools/call", name=tool, arguments=arguments)
            assert result["isError"] == fail, (tool, arguments, result)
            if not fail:
                return json.loads(result["content"][0]["text"])

        rpc("initialize", protocolVersion="2025-06-18")
        tools = {t["name"] for t in rpc("tools/list")["tools"]}
        if "reference_read" in tools:
            assert "private-key" not in str(rpc("tools/list"))
            assert call("reference_list", key="lemma-2026", path="")["items"]
            assert (
                call("reference_read", key="lemma-2026", path="ref.toml")["text"]
                == 'title = "lemma-2026"'
            )
            call("reference_read", True, key="private-key", path="ref.toml")
            call(
                "reference_read", True, key="lemma-2026", path="../private-key/ref.toml"
            )
            if packet["input"]["message"] == "reference" and shutil.which("pdftotext"):
                text = call("reference_read", key="lemma-2026", path="paper.pdf")[
                    "text"
                ]
                assert "[PDF p. 1]" in text and "Proof" in text, text

        assert ("Use this migration skill" in prompt) == ("project_read" in tools)
        if "project_read" in tools:
            entries = call("project_list", path="")["items"]
            assert not any(i["path"] in ["private.txt", "other"] for i in entries)
            for name in [
                "main.tex",
                "Proof.lean",
                "harness/cards/lemma.md",
                "ref.bib",
                "existing.yu",
            ]:
                assert call("project_read", path=name)["text"]
            for name in [
                "../reference/lemma-2026/ref.toml",
                "other/lemma-2026/ref.toml",
                "private.txt",
            ]:
                call("project_read", True, path=name)
            call("project_yumark", True, name="existing.yu", source=SAMPLE)
            call("project_yumark", True, name="../new.yu", source=SAMPLE)
            assert (
                call("project_yumark", name="new.yu", source=SAMPLE)["applied"] is False
            )
        if "app_list" in tools:
            tabs = call("app_list")["tabs"]
            target = next(
                t for t in tabs if any(v["name"] == "adjust_checks" for v in t["tools"])
            )
            call("app_call", True, token=target["token"], name="missing", arguments={})
            if packet["input"]["message"].startswith("補題"):
                assert {t["app"] for t in tabs} >= {"執筆", "読解"}, tabs
                reading = next(
                    t
                    for t in tabs
                    if any(v["name"] == "edit_summary" for v in t["tools"])
                )
                assert (
                    target["file"] == reading["file"]
                    and target["token"] != reading["token"]
                )
                assert call(
                    "app_call",
                    token=reading["token"],
                    name="edit_summary",
                    arguments={"text": "第一補題の証明"},
                )["pending_user_review"]
            else:
                assert call(
                    "app_call",
                    token=target["token"],
                    name="adjust_checks",
                    arguments={"delta": 1},
                )["pending_user_review"]
        if "project_open" in tools:
            call("project_open", True, path="existing.yu", app="unknown")
            assert (
                call("project_open", path="existing.yu", app="book")["applied"] is False
            )
        if packet["input"]["message"] == "all" or packet["input"]["message"].startswith(
            "補題"
        ):
            assert {"app_call", "project_yumark", "reference_read"} <= tools, tools
        if packet["input"]["message"] == "reference":
            assert (
                "reference_read" in tools
                and "project_list" not in tools
                and "app_call" not in tools
            )
        proc.stdin.close()
    return {"tasks": [], "reply": "変更案を確認してね。"}


def test(server):
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        root = d / "documents"
        fake = fixture(d, root)
        keys = {}
        with (
            v3["server"](server, root, d / "state", desktop=keys, codex=fake) as addr,
            v3["client"](addr) as a,
            v3["client"](addr) as b,
        ):
            a("bind_library", "error", key="invalid", path=LIBRARY)
            library = a(
                "bind_library", "library", key=next(iter(keys.values())), path=LIBRARY
            )
            assert library["keys"] == ["lemma-2026", "private-key"]
            a("bind_project", "error", file=THREAD, previous="", project=LIBRARY)
            a("bind_project", "thread", file=THREAD, previous="", project=PROJECT)
            b("bind_project", "error", file=THREAD, previous="", project="")
            a("create", "saved", source=SAMPLE)
            tab = {
                "token": "tab-id",
                "server": "WSL",
                "app": "writing",
                "file": v3["FILE"],
                "tools": [{"name": "adjust_checks"}],
            }
            a(
                "ask",
                "error",
                file=THREAD,
                project="原稿",
                message="different",
                id="bad",
            )
            a(
                "ask",
                "error",
                file=THREAD,
                references=["原稿/study"],
                message="different",
                id="bad",
            )
            a(
                "ask",
                "accepted",
                file=THREAD,
                project=PROJECT,
                references=[LIBRARY + "/lemma-2026"],
                tabs=[tab],
                open_apps={"book": "本"},
                message="all",
                id="all",
            )
            turn = v3["until_complete"](b, "all", THREAD)["chat"][-1]
            assert turn["phase"] == "done", turn
            save, change, opened = turn["suggestions"]
            assert (
                opened["kind"] == "open"
                and opened["app"] == "book"
                and opened["path"] == "existing.yu"
            )
            assert save["source"] == SAMPLE and change["arguments"] == {"delta": 1}
            assert not (root / "study/new.yu").exists()
            values = {k: save[k] for k in ("name", "project", "source")}
            a("save_project", "saved", file=THREAD, **values)
            a("save_project", "conflict", file=THREAD, **values)
            new = "原稿/study/new.yu"
            known = b("sync", "snapshot", file=new)["known"]
            pdf = v3["export"](b, new, known, "pdf")
            (root / "reference/lemma-2026/paper.pdf").write_bytes(pdf)
            assert (root / "study/main.tex").read_text() == r"\section{First lemma}"
            assert (root / "study/new.yu").read_text() == SAMPLE
            current = b("sync", "snapshot", app_id="studio")["known"]
            command = {
                "app_id": "studio",
                "base": current["app"],
                "source": current["source"],
                "state": ["", "1"],
            }
            a("commit_action", "conflict", **{**command, "source": "old"})
            a("commit_action", "saved", **command)
            b("commit_action", "conflict", **command)
            current = b("sync", "snapshot", app_id="studio")
            assert current["app"] == ["", "1"]
            assert not current["chat"] and not current["inbox"]
            b(
                "ask",
                "accepted",
                id="refs",
                scope={"app_id": "studio", "known": current["known"], "selected": []},
                message="reference",
                references=[LIBRARY + "/lemma-2026"],
            )
            assert (
                v3["until_complete"](b, "refs", app_id="studio")["chat"][-1]["phase"]
                == "done"
            )
        with (
            v3["server"](server, root, d / "state", desktop={}) as addr,
            v3["client"](addr) as api,
        ):
            assert api("library", "library") == library
            assert api("list", "files")["threads"][0]["project"] == PROJECT
            assert api("sync", "snapshot", file=THREAD)["chat"][-1]["suggestions"] == [
                save,
                change,
                opened,
            ]
            api("bind_project", "thread", file=THREAD, previous=PROJECT, project="")
            api(
                "save_project", "error", file=THREAD, **{**values, "name": "another.yu"}
            )
    print(
        "v3 dialogue: per-tab proposals, research folder, reference key, review, conflict and restart passed"
    )


if __name__ == "__main__":
    test(Path(sys.argv[1]).resolve())
