"""Two clients and the real stdio MCP transport, using only a local test CLI."""

import base64
import json
import os
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
THREAD = ":dialogue"
PROJECT = "原稿/study"
LIBRARY = "原稿/reference"
# One supported macro, a literal fallback and a display in the selected section.
TEX_MATH = r"""\newcommand{\sq}[1]{#1^2}
\begin{document}
\section{序論}

Excluded.

\section{準備}

A lemma. $\sq{x}$ と $\unknown{x}$。

$$
x^2 \geq 0
$$
\end{document}
"""

CHAT_MIGRATION = "talk.tex を分割ファイルごと Yumark に移して"

SLIDE_IMAGES = r"""\documentclass{beamer}
\usepackage{tikz}
\graphicspath{{fig/}}
\begin{document}
\begin{frame}{収束の図}
数列 $a_n = 1/n$ を図で見る。
\centering
\includegraphics[width=.8\textwidth]{plot.png}\\[.1cm]
\small 図の下の説明。
\end{frame}
\begin{frame}{もう一度}
同じ図で確かめる。
\includegraphics{plot.png}
\end{frame}
\begin{frame}{横に並べる}
\begin{columns}[T]
\column{.48\textwidth}
\centering
\includegraphics[width=\linewidth]{plot.png}
\column{.48\textwidth}
右側の説明。
\end{columns}
\end{frame}
\begin{frame}{往復}
\begin{tikzpicture}
\draw[rounded corners] (0,0) rectangle (2,1);
\draw[rounded corners] (5,0) rectangle (7,1);
\draw[->] (2,.5) -- (5,.5);
\draw[->] (6,0) to[bend left=25] node[midway,below]{return} (1,0);
\end{tikzpicture}
\end{frame}
\end{document}
"""

NUMBERED_CLAIMS = r"""\documentclass{jsarticle}
\usepackage{amsmath}
\usepackage{hyperref}
\newcounter{claim}
\newcommand{\Claim}[2]{\refstepcounter{claim}\label{#1}補題\theclaim　#2}
\newcommand{\go}[2]{#1\pageref{#2}}
\begin{document}
\section{収束の判定}
補題\ref{first}と補題\ref{next}を使う。
\Claim{first}{ある数列の収束を考える。}\hfill\go{証明 p.}{proof}
\Claim{next}{$x^2 \geq 0$ を使う。}
比率は $95\%$ である。残りは $\text{5\%}$ である。
\newpage
\section{証明}\label{proof}
補題\ref{first}の証明。
\end{document}
"""

MISSING_REFS = r"""\documentclass{jsarticle}
\usepackage{amsmath}
\title{Erd\H{o}s と \'{S}wiat}
\author{Th\'eodore M{\"u}ller}
\date{}
\begin{document}
\maketitle
\section{Garc\'{\i}a と \L{}ukasz}\label{sec:intro}
最初の節の参照は \ref{sec:intro} と \pageref{sec:intro}。
\pagebreak
確認する参照は \ref{thm:limit}、\eqref{eq:bound}、\pageref{thm:limit}。
ここで $\mathcal{F} * x$ を考える。
\end{document}
"""

SLIDES = r"""\documentclass{beamer}
\title[略題]{\Large 積の極限定理}
\author{研究会}
\date{2026年}
\begin{document}
\begin{frame}[plain]\titlepage\end{frame}
\input{body}
\end{document}
"""

BODY = r"""\begin{frame}{\large 主張}
{\large 原稿の説明}

$\mathcal{F} * x$ と $\mathbb{R}$。

\begin{itemize}
\item 第一段階
\item<2-> 第二段階
\end{itemize}
\end{frame}
"""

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
    if packet["input"]["message"] == "long task":
        time.sleep(150)
        return {"tasks": [], "reply": "still running"}
    assert "First lemma" not in prompt
    options = dict(
        a.split("=", 1) for a in argv if a.startswith("mcp_servers.fuzukue.")
    )
    binary = json.loads(options["mcp_servers.fuzukue.command"])
    env = {name.removeprefix("mcp_servers.fuzukue.env."): json.loads(value)
           for name, value in options.items() if name.startswith("mcp_servers.fuzukue.env.")}
    with subprocess.Popen(
        [binary, "workspace-mcp"],
        env={**os.environ, **env},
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
        assert ("project_access" in packet) == ("project_read" in tools)
        if "project_read" in tools:
            access = packet["project_access"]
            own = call("project_roots")
            assert all(own[name] == value for name, value in access.items())
            automatic = packet["stage"]["phase"] == "act"
            assert access["requires_user_review"] != automatic
            assert access["can_save_directly"] == automatic
            proposals = {"project_edit", "project_yumark", "project_tex_draft",
                         "project_tex_document", "project_card_document", "project_open"}
            assert set(access["proposal_tools"]) == tools & proposals
            worker = packet["stage"]["phase"] == "worker"
            assert access["role"] == ("worker" if worker else "coordinator")
            assert ("You are the project coordinator." in prompt) == (not worker)
            assert bool(access["proposal_tools"]) == (not worker)
        message = packet["input"]["message"]
        assert not message.startswith(("/tex", "/card")), "Direct commands do not need a model"
        if message == "Assemble a card manuscript":
            (deck,) = call("project_cards")["decks"]
            result = call("project_card_document", deck=deck)
            assert result["pending_user_review"] and not result["applied"]
            assert result["draft"]["cards"] == dict(total=3, printed=3, parts=4, warnings=0, dependency_warnings=0)
            return {"reply": "原稿案を作成。", "tasks": []}
        if message == "Check a writing card":
            assert "project_cards" in tools
            deck = call("project_cards")["decks"][0]
            row = call("project_cards", deck=deck)["rows"][0]
            assert row["id"] == "step" and row["proof_position"] == 4
            page = call("project_read", path=row["path"])
            assert "各項" in page["text"]
            args = dict(path=row["path"], revision=page["revision"])
            call("project_edit", True, **args, replacements=[dict(before="verified", after="lean")])
            result = call("project_edit", **args, replacements=[dict(before="各項", after="すべての項")])
            assert result["card"]["status"] == "drafted" and result["card"]["explanations"] == ["example"]
            return {"reply": "補題の変更案を作成。", "tasks": []}
        if message == "TeX coordinated":
            stage = packet["stage"]
            if stage["phase"] == "plan":
                return {"tasks": ["Find the entry", "Check dependencies"], "reply": ""}
            if stage["phase"] == "worker":
                assert not access["proposal_tools"]
                page = call("project_read", path="talk.tex")
                call("project_tex_document", True, path="talk.tex", revision=page["revision"])
                call("project_card_document", True, deck="")
                return {"report": f"Read only for task {stage['index']}: talk.tex"}
            assert stage["phase"] == "synthesize"
            assert stage["reports"] == ["Read only for task 0: talk.tex", "Read only for task 1: talk.tex"]
        if message in ("TeX slides", CHAT_MIGRATION, "TeX coordinated"):
            def checkpoint(stage):
                # The test owns these gates. Wait until the client has seen
                # each update before the fixture sends its final answer.
                gate = Path(sys.argv[0]).with_name("hold-" + stage)
                deadline = time.monotonic() + 25
                while gate.exists():
                    assert time.monotonic() < deadline, stage
                    time.sleep(.05)

            page = call("project_read", path="talk.tex")
            if automatic:
                call("workspace_progress", text=f"talk.tex は {len(page['text'].splitlines())} 行で、本文は body.tex に分かれているよ。両方をつないで変換するね。")
            checkpoint("tex_read")
            if packet["input"]["message"] == "TeX slides":
                call("project_tex_document", True, path="talk.tex", revision="stale")
            result = call("project_tex_document", path="talk.tex", revision=page["revision"])
            assert result["draft"]["inputs"] == 2
            checkpoint("tex_ready")
            if automatic:
                assert result["applied"] and not result["pending_user_review"]
                return {"reply": "talk.tex の隣に talk.yu と対応表を保存したよ。", "edits": []}
            if message == "TeX coordinated":
                return {"reply": "取りまとめ担当が変更案を作成。", "edits": []}
            return {"tasks": [], "reply": "スライドの移行案を用意したよ。内容を確認して保存してね。"}
        if "talk.yu" in packet["input"]["message"]:
            path = next(f["path"] for f in call("project_list", path="")["items"]
                        if f["path"] == "talk.yu")
            revision = call("project_read", path=path)["revision"]
            edit = dict(path=path, revision=revision,
                        replacements=[dict(before="原稿の説明", after="重み付き積の説明")])
            for change in (dict(revision="old"), dict(path="../main.yu"),dict(replacements=[]),
                           dict(replacements=edit["replacements"]*2),
                           dict(replacements=[dict(before=" ", after="x")])):
                call("project_edit", True, **{**edit, **change})
            result = call("project_edit", **edit)
            if automatic:
                assert result["applied"] and not result["pending_user_review"]
                return {"reply": "talk.yu の説明を「重み付き積の説明」に変えたよ。", "edits": []}
            assert result["pending_user_review"] and not result["applied"]
            return {"tasks": [], "reply": "変更案を用意したよ。"}
        if packet["input"]["message"].startswith("TeX"):
            assert "project_tex_sections" in tools and "project_tex_draft" in tools
            if packet["input"]["message"] == "TeX desktop":
                index = call("project_tex_sections", workspace="lab", path="root.tex")
                result = call("project_tex_draft", workspace="lab", path="root.tex",
                              revision=index["revision"], section=index["sections"][0]["start"],
                              folder="chapter")
                if "math" in result["draft"]:
                    assert result["draft"].pop("math") == dict(
                        formulas=0, converted=0, literal=0, definitions=0, uses=0, kinds={}, reasons={}
                    )
                assert result["draft"] == dict(path="chapter/main.yu", items=2, flagged=1,
                    warnings={"bibliography placeholder":1}, review="pending"), result
                proc.stdin.close()
                return {"tasks": [], "reply": "Draft."}
            for path in ("../main.tex", "Proof.lean", "other/main.tex"):
                call("project_tex_sections", True, path=path)
            index = call("project_tex_sections", path="main.tex")
            selected = index["sections"][-1]
            draft = dict(path="main.tex", folder="translation",
                         revision=index["revision"], section=selected["start"])
            for wrong in (dict(revision="stale"), dict(section=999999),
                          dict(folder="../escape"), dict(folder="harness")):
                call("project_tex_draft", True, **{**draft, **wrong})
            result = call("project_tex_draft", **draft)
            assert result["pending_user_review"] and not result["applied"]
            proc.stdin.close()
            if packet["input"]["message"] == "TeX 準備":
                return {"tasks": [], "reply": json.dumps(result["draft"])}
            return {"tasks": [], "reply": "下書きと対応表を用意したよ。"}
        if packet["input"]["message"] in ("desktop", "registered"):
            assert "project_roots" in tools and "project_read" in tools, tools
            roots = call("project_roots")["workspaces"]
            assert all(name in prompt for name in roots)
            assert all(name not in prompt for name in ("WORKSPACE-PRIVATE", "LOCAL-ONLY"))
            call("project_read", True, path="README.md")
            call("project_list", True, workspace="unknown", path="")
            call("project_read", True, workspace="lab", path="../study/main.tex")
            call("project_read", True, workspace="lab", path="reference/private.md")
            assert call("project_read", workspace="lab", path="README.md")["text"] == "LOCAL-ONLY"
            if packet["input"]["message"] == "desktop":
                assert roots == ["WSL:lab", "WSL:yulang", "lab"], roots
                assert call("project_read", workspace="WSL:lab", path="paper.tex")["text"] == "WORKSPACE-PRIVATE"
                source = "WSL:yulang"
            else:
                assert roots == ["lab", "yulang"], roots
                source = "yulang"
            paths = call("project_list", workspace=source, path="spec")["items"]
            assert any(item["path"] == "spec/yumark.md" for item in paths)
            for path in ["spec/yumark.md", "examples/README.md", "examples/yumark_article/main.yu"]:
                page = call("project_read", workspace=source, path=path)
                assert page["text"] and page["project"] == source
                if path.startswith("spec/"):
                    assert page["next"] == 8192
                    tail = call("project_read", workspace=source, path=path, offset=page["next"])
                    assert tail["text"] and tail["revision"] == page["revision"]
            call("project_open", workspace=source, path="examples/yumark_article/main.yu", app="book")
            call("project_yumark", workspace=source, name="output.yu", source=SAMPLE)
            proc.stdin.close()
            return {"tasks": [], "reply": "Markdown、TeX、Yumark を読みました。"}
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


def register(addr, keys, name, directory):
    folders = runpy.run_path(str(Path(__file__).with_name("test-v3-folders.py")))
    key = keys[f"{addr[0]}:{addr[1]}"]
    with folders["client"](addr) as client:
        client("desktop_folders", "desktop_folders", key=key,
               action={"kind": "add", "name": name, "path": str(directory.resolve())})
        assert name in client("list", "files")["desktop_projects"]


def test_registered(server):
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        root = d / "documents"
        fake = fixture(d, root)
        lab, yu = d / "lab", d / "yulang"
        (lab / "reference").mkdir(parents=True)
        (lab / "reference/private.md").write_text("private")
        (lab / "README.md").write_text("LOCAL-ONLY")
        (yu / "spec").mkdir(parents=True)
        (yu / "spec/yumark.md").write_text("数" * 9000)
        (yu / "examples/yumark_article").mkdir(parents=True)
        (yu / "examples/yumark_article/main.yu").write_text(SAMPLE)
        (yu / "examples/README.md").write_text("Example")
        keys = {}
        with v3["server"](server, root, d / "state", desktop=keys, codex=fake) as addr:
            register(addr, keys, "lab", lab)
            register(addr, keys, "yulang", yu)
        folders = runpy.run_path(str(Path(__file__).with_name("test-v3-folders.py")))
        with (
            v3["server"](server, root, d / "state", desktop=keys, codex=fake) as addr,
            v3["client"](addr) as api,
            folders["client"](addr) as call,
        ):
            key = keys[f"{addr[0]}:{addr[1]}"]
            assert api("list", "files")["desktop_projects"] == ["lab", "yulang"]
            args = dict(file=THREAD, id="registered", message="registered", open_apps={"book": "本"})
            api("ask", "error", **args, desktop={"key": "bad", "peers": []})
            desktop = {"key": key, "peers": []}
            api("ask", "accepted", **args, desktop=desktop)
            t = v3["until_complete"](api, "registered", THREAD)["chat"][-1]
            assert t["phase"] == "done" and len(t["suggestions"]) == 2, t
            assert not (yu / "output.yu").exists()
            save = dict(key=key, workspace="yulang", name="output.yu", source=SAMPLE)
            call("save_workspace", "saved", **save)
            call("save_workspace", "conflict", **save)
            if os.environ.get("FUZUKUE_YUMARK_CANVAS"):
                (lab / "root.tex").write_text("\\section{Title}\n\nSee \\cite{demo}.\n")
                for i, command in enumerate(("/tex", "/tex root.tex", "/tex lab :: ../root.tex",
                                             "/tex lab :: root.tex")):
                    name = f"shortcut{i}"
                    api("ask", "accepted", file=THREAD, id=name, message=command, desktop=desktop)
                    t = v3["until_complete"](api, name, THREAD)["chat"][-1]
                    assert t["phase"] == "done" and t["reply"], t
                    if i < 3:
                        assert not t.get("suggestions") and "lab" in t["reply"] and "yulang" in t["reply"], t
                    else:
                        (offer,) = t["suggestions"]
                        assert offer["project"] == "lab" and offer["map"]["draft"]["path"] == "root.yu"
                    assert not (lab / "root.yu").exists()
                api("ask", "accepted", file=THREAD, id="import", message="TeX desktop", desktop=desktop)
                turn = v3["until_complete"](api, "import", THREAD)["chat"][-1]
                assert turn["phase"] == "done", turn
                (offer,) = turn["suggestions"]
                assert offer["project"] == "lab" and not (lab / "chapter").exists()
                packet = dict(file=THREAD, workspace="lab", folder=offer["folder"],
                              source=offer["source"], map=offer["map"])
                call("save_migration", "error", key="bad", **packet)
                call("save_migration", "error", **packet)
                call("save_migration", "saved", key=key, **packet)
                assert (lab / "chapter/main.yu").read_text() == packet["source"]
                assert json.loads((lab / "chapter/main.yu.map.json").read_text()) == packet["map"]
            api("ask", "accepted", file=THREAD, id="stop", message="long task", desktop=desktop)
            call("cancel_turn", "error", file=THREAD, app_id="", id="wrong")
            call("cancel_turn", "accepted", file=THREAD, app_id="", id="stop")
            t = v3["until_complete"](api, "stop", THREAD)["chat"][-1]
            assert t["phase"] == "failed" and t["stopped"] and not t.get("suggestions")
            call("desktop_folders", "desktop_folders", key=key, action={"kind":"remove", "name":"yulang"})
            assert call("list","files")["desktop_projects"] == ["lab"]
            call("save_workspace", "error", **save)
            call("workspace_query", "error", key=key, query={"workspace":"yulang","operation":{
                "kind":"read","path":"spec/yumark.md","offset":0}})
    print("registered desktop workspaces, pagination, restart, cancel and removal passed")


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


def check_math_map(mapping, tex, yu):
    report = mapping["math"]
    (definition,) = report["definitions"]
    assert (definition["name"], definition["yu_name"], definition["arity"]) == ("sq", "sq", 1)
    assert "sq" in yu.encode()[definition["yu_start"]:definition["yu_end"]].decode()
    converted, literal, display = report["formulas"]
    assert converted["kind"] == "inline" and display["kind"] == "display"
    (usage,) = converted["uses"]
    assert tex.encode()[usage["start"]:usage["end"]].decode() == r"\sq"
    assert yu.encode()[usage["yu_start"]:usage["yu_end"]].decode() == "sq"
    assert tex.encode()[literal["start"]:literal["end"]].decode() == r"$\unknown{x}$"
    assert literal["reason"] == r"unsupported command: \unknown"
    assert not literal["uses"]
    assert "literal TeX" in mapping["items"][literal["item"]]["review"]


def check_folder(api, root, text):
    """Walk the bound project, review two whole files, then publish each pair."""
    for folder in ("sub", ".private", "build", "reference"):
        (root / folder).mkdir(exist_ok=True)
        (root / folder / "main.tex").write_bytes(text.encode())
    (root / "bad.TEX").write_bytes(b"\xff")
    link = root / "linked"
    link.symlink_to(root / "sub", target_is_directory=True)
    query = dict(file=THREAD, project=PROJECT)
    api("list_migration", "error", file=THREAD, project=LIBRARY)
    paths = api("list_migration", "migration_files", **query)["paths"]
    assert paths == sorted(paths) and {"main.tex", "sub/main.tex", "bad.TEX"} <= set(paths)
    assert not any(p.startswith(("linked/", ".private/", "reference/", "build/")) for p in paths)
    for bad in ("bad.TEX", "../main.tex", "linked/main.tex", "reference/main.tex"):
        api("preview_migration", "error", **query, path=bad)
    destinations = set()
    for name in ("main.tex", "sub/main.tex"):
        draft = api("preview_migration", "migration_draft", path=name, **query)
        source, mapping, folder = draft["source"], draft["map"], draft["folder"]
        assert "Excluded" in source and "A lemma" in source
        assert mapping["origin"]["path"] == name and mapping["draft"]["review"] == "pending"
        assert not folder and mapping["draft"]["path"] == name[:-4] + ".yu"
        out = root / mapping["draft"]["path"]
        sidecar = out.with_suffix(".yu.map.json")
        assert out not in destinations and not out.exists()
        destinations.add(out)
        save = dict(file=THREAD, workspace=PROJECT, folder=folder, source=source, map=mapping)
        (root / name).write_bytes((text + "changed").encode())
        api("save_migration", "error", **save)
        assert not out.exists()
        (root / name).write_bytes(text.encode())
        for redirected in ("elsewhere.yu", "../elsewhere.yu", "sub/elsewhere.yu"):
            wrong = {**mapping, "draft": {**mapping["draft"], "path": redirected}}
            api("save_migration", "error", **{**save, "map": wrong})
        for conflict in (out, sidecar):
            conflict.write_text("keep me")
            api("preview_migration", "error", **query, path=name)
            api("save_migration", "error", **save)
            assert conflict.read_text() == "keep me"
            conflict.unlink()
            assert not out.exists() and not sidecar.exists()
        api("save_migration", "saved", **save)
        api("save_migration", "error", **save)
        api("preview_migration", "error", **query, path=name)
        assert out.read_bytes() == source.encode()
        assert json.loads(sidecar.read_bytes()) == mapping
        assert (root / name).read_bytes() == text.encode()
    assert not list(root.glob("yumark-*")) and not list(root.rglob(".tmp*"))
    print("TeX folder listing, isolation, siblings, no overwrite and independent pair saves passed")


def check_bibliography(api, root):
    name = "sub/講義.v2.TEX"
    tex = r"""\documentclass{jsarticle}
\begin{document}
\input{intro}
\cite{test}
\bibliography{refs}
\end{document}"""
    original = root / name
    original.write_text(tex)
    (original.parent / "intro.tex").write_text("Study.")
    bib = original.parent / "refs.bib"
    text = r"""@misc{other,title={Uncited $3/16-\varepsilon$}}
@article{test,author={A Test},title={Worked example in $l_p$},year={2008},
  note={\href{https://example.org/a--b}{Study}, \textbf{71}, pp.~8--10}}"""
    bib.write_text(text)
    query = dict(file=THREAD, project=PROJECT, path=name)
    draft = api("preview_migration", "migration_draft", **query)
    dest = "sub/講義.v2.yu"
    assert draft["map"]["draft"]["path"] == dest
    assert draft["map"]["origin"]["path"] == dest + ".tex.snapshot"
    assert 'my references = "講義.v2.yu.bib"' in draft["source"]
    outputs = [root / (dest + end) for end in ("", ".map.json", ".tex.snapshot", ".bib")]
    cmd = dict(file=THREAD, workspace=PROJECT, folder="", source=draft["source"], map=draft["map"])
    for sidecar in outputs[2:]:
        sidecar.write_text("existing")
        api("preview_migration", "error", **query)
        api("save_migration", "error", **cmd)
        assert sidecar.read_text() == "existing"
        sidecar.unlink()
        assert not any(p.exists() for p in outputs)
    bib.write_text(text.replace("2008", "2020"))
    api("save_migration", "error", **cmd)
    assert not any(p.exists() for p in outputs)
    bib.write_text(text)
    api("save_migration", "saved", **cmd)
    assert all(p.is_file() for p in outputs)
    assert "Worked example" in outputs[-1].read_text()
    assert bib.read_text() == text and original.read_text() == tex
    old = {p.name: p.read_bytes() for p in outputs}
    (original.parent / "intro.tex").write_text("A new study.")
    second = api("preview_migration", "migration_draft", overwrite=True, **query)
    assert not second["previous"]["edited"]
    assert set(second["previous"]["files"]) == set(old)
    packet = dict(file=THREAD, workspace=PROJECT, folder="", previous=second["previous"],
                  source=second["source"], map=second["map"])
    outputs[-1].write_text("newer bibliography")
    api("save_migration", "error", **packet)
    outputs[-1].write_bytes(old[outputs[-1].name])
    api("save_migration", "saved", **packet)
    assert "A new study." in outputs[0].read_text()
    assert bib.read_text() == text and original.read_text() == tex
    backup, = (original.parent / "Fuzukue-backups").iterdir()
    assert {p.name: p.read_bytes() for p in backup.iterdir()} == old
    file = PROJECT + "/" + dest
    known = api("sync", "snapshot", file=file)["known"]
    pdf = v3["export"](api, file, known, "pdf")
    exported = v3["export"](api, file, known, "tex")
    for part in (r"  \bibitem{test}", r"$ l_{p} $", r"\href{https://example.org/a--b}{Study}",
                 r"\textbf{71}", "pp.~8--10"):
        assert part in exported, exported
    assert r"\textbackslash" not in exported and "Uncited" not in exported, exported
    if shutil.which("pdftotext"):
        content = subprocess.run(["pdftotext", "-", "-"], input=pdf, stdout=subprocess.PIPE,
                                 check=True).stdout.decode()
        assert "Study" in content and "71" in content and "Uncited" not in content, content
        assert all(token not in content for token in ("$", "href", "textbf", "example.org")), content
    assert bib.read_text() == text and original.read_text() == tex
    print("Nested multi-dot TeX, included file and sibling BibTeX in PDF and LaTeX passed")


def make_reference(api, name):
    result = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT, path=name)
    assert result["map"]["reference_pdf"]["status"] == "missing"
    file = Path(name).stem + "-preview.yu"
    api("create", "saved", file=file, source=result["source"])
    known = api("sync", "snapshot", file=file)["known"]
    return v3["export"](api, file, known, "pdf")


def check_pdf_reference(api, root):
    name = "sub/topic.tex"
    tex = r"""\documentclass{jsarticle}
\begin{document}
\section{原稿と組版の照合}
学会の予稿を編集できるまま、文字の位置やページの切れ目をそろえる。
同じ名前のファイルがある場合には本文を照合する。

元のファイルには変更を加えず、数式 $\mathcal{F} * x$ もそのまま編集できる。
\end{document}"""
    original = root / name
    original.write_text(tex)
    data = make_reference(api, name)
    query = dict(file=THREAD, project=PROJECT, path=name)
    def preview():
        return api("preview_migration", "migration_draft", **query)

    dest = root / "sub/topic.yu"
    output = root / "output/topic.pdf"
    output.parent.mkdir(exist_ok=True)
    output.symlink_to(root / "existing.yu")
    assert preview()["map"]["reference_pdf"]["status"] == "missing"
    output.unlink()
    output.write_bytes(b"%PDF-unreadable")
    assert preview()["map"]["reference_pdf"]["status"] == "unreadable"
    output.write_bytes(data)
    original.write_text(r"\documentclass{jsarticle}\begin{document}まったく違う内容の文書を渡す場合は座標を利用しない。\end{document}")
    other = preview()
    assert other["map"]["reference_pdf"]["status"] == "mismatch"
    assert "guides=" not in other["source"] and "layout_guide" not in other["map"]
    original.write_text(tex)
    # A broken PDF next to the entry must not mask the compiled copy.
    original.with_suffix(".pdf").write_bytes(b"unfinished")
    draft = preview()
    r = draft["map"]["reference_pdf"]
    assert r["status"] == "applied" and r["path"] == "output/topic.pdf", r
    assert r["pages"] == 1 and r["layout"]["matched"] > 40
    guide = draft["map"]["layout_guide"]
    assert guide.startswith("g1.") and "guides=" not in draft["source"] and guide not in draft["source"]
    assert "学会の予稿" in draft["source"] and not dest.exists()
    cmd = dict(file=THREAD, workspace=PROJECT, folder="", source=draft["source"], map=draft["map"])
    output.write_bytes(data + b"\n")
    api("save_migration", "error", **cmd)
    assert not dest.exists()
    output.write_bytes(data)
    api("save_migration", "saved", **cmd)
    assert dest.read_text() == draft["source"] and original.read_text() == tex
    file = PROJECT + "/sub/topic.yu"
    snap = api("sync", "snapshot", file=file)
    assert snap["inputs"][".yumark-reference"] == guide
    v3["export"](api, file, snap["known"], "pdf")
    dest.write_text(draft["source"] + "\n追記。\n")
    changed = api("sync", "snapshot", file=file)
    assert ".yumark-reference" not in changed["inputs"]
    v3["export"](api, file, changed["known"], "pdf")
    print("Automatic PDF matching, output/, safe fallback, stale reference and re-export passed")


def check_slides(api, root):
    query = dict(file=THREAD,project=PROJECT)
    (root/"talk.tex").write_text(SLIDES)
    for bad in ("talk", "../other", "reference/file"):
        (root/"body.tex").write_text(r"\input{" + bad + "}")
        api("preview_migration", "error", **query, path="talk.tex")
    (root/"body.tex").write_text(BODY)
    (root/"output").mkdir(exist_ok=True)
    (root/"output/talk.pdf").write_bytes(make_reference(api, "talk.tex"))
    for name, message in [("coordinator", "TeX coordinated"), ("direct", "/tex talk.tex")]:
        api("ask", "accepted", id=name, message=message, **query)
        current = v3["until_complete"](api, name, THREAD)["chat"][-1]
        assert current["phase"] == "done", current
        (draft,) = current["suggestions"]
        assert draft["project"] == PROJECT and draft["map"]["draft"]["path"] == "talk.yu"
        assert [p["kind"] for p in current["progress"]] == ["tex_read", "tex_converting", "tex_ready"]
        reference = draft["map"]["reference_pdf"]
        ready = current["progress"][-1]
        assert ready["reference"] == reference["status"] == "applied", (name, ready, reference)
        assert reference["path"] == "output/talk.pdf", (name, reference)
        assert ready["reference_pages"] == reference["pages"] == 3, (name, ready, reference)
        assert not (root / "talk.yu").exists()
        if name == "direct":
            assert "数式 2 件" in current["reply"] and "配置を補正" in current["reply"]
    gates = {stage: root.parents[1] / ("hold-" + stage) for stage in ("tex_read", "tex_ready")}
    for gate in gates.values():
        gate.touch()
    api("ask", "accepted", id="slides", message=CHAT_MIGRATION, **query)
    for stage, gate in gates.items():
        deadline = time.monotonic() + 15
        while True:
            current = api("sync", "snapshot", file=THREAD)["chat"][-1]
            assert current["id"] == "slides" and current["phase"] == "planning", current
            assert not current.get("suggestions") and not current["reply"]
            if any(event["kind"] == stage for event in current.get("progress", [])):
                break
            assert time.monotonic() < deadline, (stage, current)
            time.sleep(.05)
        assert not (root / "talk.yu").exists()
        gate.unlink()
    turn = v3["until_complete"](api, "slides", THREAD)["chat"][-1]
    assert turn["phase"] == "done", turn
    (offer,) = turn["suggestions"]
    events = turn["progress"]
    assert [event["kind"] for event in events] == ["tex_read", "tex_converting", "tex_ready"], events
    assert events[-1]["files"] == 2 and events[-1]["formulas"] == 2 and not events[-1]["literal"], events
    assert events[-1]["reference"] == "applied" and events[-1]["reference_pages"] == 3, events
    print("Chat showed TeX read and conversion results before the answer; no files saved")
    source, mapping = offer["source"], offer["map"]
    assert "積の極限定理" in source and "研究会" in source and "第一段階" in source, source
    assert all(command in source for command in (r"\frame", r"\large[", r"\pause()")), source
    assert r"\literal(" not in source and "\ue000" not in source, source
    cmd = dict(file=THREAD, workspace=PROJECT, folder=offer["folder"], source=source, map=mapping)
    assert not offer["folder"] and mapping["draft"]["path"] == "talk.yu"
    target = root / "talk.yu"
    (root/"body.tex").write_text(BODY+"changed")
    api("save_migration","error", **cmd)
    assert not target.exists()
    (root/"body.tex").write_text(BODY)
    api("save_migration","saved", **cmd)
    assert (root / "talk.yu.tex.snapshot").is_file()
    api("ask", "accepted", id="edit",message="talk.yu を編集", **query)
    turn = v3["until_complete"](api, "edit", THREAD)["chat"][-1]
    assert turn["phase"] == "done", turn
    (offer,) = turn["suggestions"]
    assert turn["progress"] == [{"kind": "edit_ready", "changes": 1}]
    assert offer["kind"] == "edit" and target.read_text() == source
    assert offer["lines"] == [source[:source.index("原稿の説明")].count("\n")+1]
    edit = dict(file=THREAD, workspace=PROJECT, edit=offer["edit"])
    api("apply_project_edit","error",key="bad",**edit)
    target.write_text(source+"changed")
    api("apply_project_edit","error",**edit)
    assert target.read_text() == source+"changed"
    target.write_text(source)
    api("apply_project_edit","saved",**edit)
    api("apply_project_edit","error",**edit)
    assert target.read_text() == source.replace("原稿の説明","重み付き積の説明")
    assert json.loads(target.with_name("talk.yu.map.json").read_bytes()) == mapping
    assert (root/"body.tex").read_text() == BODY
    file = PROJECT + "/talk.yu"
    known = api("sync", "snapshot", file=file)["known"]
    v3["export"](api, file, known, "pdf")
    print("Beamer, nested inputs, edit review, revision checks and PDF passed")


def check_frame_links(api, root):
    original = r"""\documentclass{beamer}
\title{Erd\H{o}s (1920)}
\author{A. M{\"u}ller}
\date{}
\begin{document}
\maketitle
\begin{frame}{Garc\'{\i}a と \L{}ukasz}
\label{one}
次のフレームは \ref{two}、ページは \pageref{two}。
\pause
再表示 $x * y$。
\end{frame}
\begin{frame}[label=two]{次}
前は \ref{one}、そのページは \pageref{one}。
\end{frame}
\end{document}
"""
    entry = root / "frames.tex"
    entry.write_bytes(original.encode())
    proposal = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT, path=entry.name)
    source = proposal["source"]
    assert source.count(r"\slide_label(") == 2 and r"\literal(" not in source
    assert not proposal["map"].get("unresolved_references")
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=source, map=proposal["map"])
    file = PROJECT + "/frames.yu"
    known = api("sync", "snapshot", file=file)["known"]
    pdf = v3["export"](api, file, known, "pdf")
    latex = v3["export"](api, file, known, "tex")
    labels = re.findall(r"\\label\{(one|two)\}", latex)
    assert labels == ["one", "two"], labels
    assert re.findall(r"\\ref\{(one|two)\}", latex) == labels[::-1]
    # A formatted title belongs to the heading, not the number in the prose.
    assert r"次のフレームは \ref{two}" in latex and r"前は \ref{one}" in latex, latex
    # One link around the page number, targeting the same frame as the number.
    assert re.findall(r"\\hyperref\[(one|two)\]\{\\pageref\*\{\1\}\}", latex) == labels[::-1]
    returned = root / "frames-returned.tex"
    returned.write_text(latex, encoding="utf8")
    again = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT, path=returned.name)
    for draft in (source, again["source"]):
        assert r"\slide_link(" not in draft and draft.count(r"\page_ref:") == 2, draft
    assert not again["map"].get("unresolved_references")
    assert entry.read_bytes() == original.encode()
    if shutil.which("pdftotext"):
        text = subprocess.run(["pdftotext", "-layout", "-", "-"], input=pdf,
            stdout=subprocess.PIPE, check=True).stdout.decode()
        compact = "".join(text.split())
        assert compact.count("フレームは3、ページは4。") == 2, compact
        assert "前は2、そのページは2。" in compact
    print("Beamer labels, pages after pauses, draft save and TeX re-export passed")


def check_slide_images(api, root):
    folder = root / "sub"
    entry = folder / "plots.tex"
    entry.write_bytes(SLIDE_IMAGES.encode())
    (folder / "fig").mkdir()
    image = folder / "fig/plot.png"
    original = base64.b64decode(v3["PNG"])
    partial = api("preview_migration", "migration_draft", file=THREAD,
                  project=PROJECT, path="sub/plots.tex")
    assert partial["map"]["project"]["media_outputs"] == []
    assert "sub/fig/plot.png" in partial["map"]["project"]["awaiting_inputs"]
    image.write_bytes(original)
    # A newly arrived picture invalidates the old proposal. Do not save
    # a stale draft or create an image behind the user's back.
    api("save_migration", "error", file=THREAD, workspace=PROJECT, folder="",
        source=partial["source"], map=partial["map"])
    assert not list(folder.glob("plots.yu*")) and not list(folder.glob("plots-figure-*"))
    dest = folder / "plots-figure-1.png"
    target = entry.with_suffix(".yu")
    api("ask", "accepted", id="images", message="/tex sub/plots.tex", file=THREAD, project=PROJECT)
    turn = v3["until_complete"](api, "images", THREAD)["chat"][-1]
    assert turn["phase"] == "done" and "画像を 1 点" in turn["reply"], turn["reply"]
    (draft,) = turn["suggestions"]
    source, mapping = draft["source"], draft["map"]
    assert r'\graphic(width=80, "plots-figure-1.png")' in source, source
    assert r'\graphic("plots-figure-1.png")' in source and r"\place(" not in source
    assert source.count(r"\graphic(") == 3 and source.count(r"\column(") == 2, source
    assert source.index(r"\graphic(") < source.index(r"\vspace(1.0)") < source.index("図の下の説明")
    assert source.index("図の下の説明") < source.index(r"\columns(")
    assert source.index(r"\column(") < source.rindex(r"\graphic(") < source.rindex(r"\column(")
    assert source.count("rounded_rect(") == 2 and "bezier(" in source, source
    assert mapping["project"]["media_outputs"] == [dest.name]
    assert list(mapping["project"]["media"]) == ["sub/fig/plot.png"]
    assert not mapping["project"]["pending"] and not dest.exists() and not target.exists()
    save = dict(file=THREAD, workspace=PROJECT, folder="", source=source, map=mapping)
    image.write_bytes(original + b"different")
    api("save_migration", "error", **save)
    assert not dest.exists() and not target.exists()
    image.write_bytes(original)
    changed = {**mapping["project"], "media_outputs": ["stray.png"]}
    api("save_migration", "error", **{**save, "map": {**mapping, "project": changed}})
    assert not (folder / "stray.png").exists() and not dest.exists()
    dest.write_bytes(b"previous")
    # A new preview may choose the next free filename. The original
    # proposal must still fail closed if a destination became occupied.
    alternative = api("preview_migration", "migration_draft", file=THREAD,
                      project=PROJECT, path="sub/plots.tex")
    spare = folder / "plots-figure-2.png"
    assert alternative["map"]["project"]["media_outputs"] == [spare.name]
    assert alternative["source"].count('plots-figure-2.png') == 3
    assert r"\place(" not in alternative["source"]
    assert not spare.exists()
    api("save_migration", "error", **save)
    assert dest.read_bytes() == b"previous" and not list(folder.glob("plots.yu*"))
    dest.unlink()
    api("save_migration", "saved", **save)
    assert image.read_bytes() == dest.read_bytes() == original
    assert target.read_bytes() == source.encode() and entry.read_bytes() == SLIDE_IMAGES.encode()
    file = PROJECT + "/sub/plots.yu"
    snap = api("sync", "snapshot", file=file)
    assert json.loads(snap["inputs"][".yumark-media"]) == {dest.name: [16, 8]}
    assert not (folder / ".yumark-media").exists()
    known = snap["known"]
    assert b"/Image" in v3["export"](api, file, known, "pdf")
    tex = v3["export"](api, file, known, "tex")
    assert tex.count(dest.name) == 3 and "return" in tex
    assert tex.count(".. controls ") == 9, tex
    print("Chat migration, shared image, stale input, conflict, PDF and TeX passed")


def check_inline_notes(api, root):
    """The mark moves with its line. Keep the note body editable and linked."""
    entry = root / "sub/inline-notes.tex"
    entry.write_text(r"""\documentclass[11pt]{ltjsarticle}
\usepackage{amsmath,hyperref}
\begin{document}
\section{Notes}\label{sec:notes}
Start.\footnote{First with \emph{emphasis} and $x_i^2$.}
Manual.\footnote[7]{A website \url{https://example.org/item?id=2}.}
After.\footnote{Cite Section \ref{sec:notes} and \href{https://example.net/}{the paper}.}
\newpage
Next.\footnote{Last with $\alpha+\beta$.} Done.
\end{document}""", encoding="utf8")
    draft = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                path="sub/inline-notes.tex")
    source = draft["source"]
    for part in [r"Start.\footnote[First with \emph[emphasis] and $ x_i^2 $.]",
                 r"Manual.\footnote(number=7)[A website", r"\number_ref:sec_notes;",
                 r'\link("https://example.net/")[the paper]']:
        assert part in source, source
    assert source.count(r"\footnote") == 4, source
    assert not draft["map"]["project"]["pending"]
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=source, map=draft["map"])
    file = PROJECT + "/sub/inline-notes.yu"
    known = api("sync", "snapshot", file=file)["known"]
    pdf = v3["export"](api, file, known, "pdf")
    assert pdf.count(b"/Link") >= 7
    if shutil.which("pdftotext"):
        text = subprocess.check_output(["pdftotext", "-layout", "-", "-"], input=pdf).decode()
        pages = ["".join(page.split()) for page in text.split("\f") if page.strip()]
        assert len(pages) == 2 and "Start.*1Manual.*7After.*2" in pages[0], pages
        assert "After." in pages[0].split("First")[0] and "First" in pages[0], pages
        assert "Next.*3Done." in pages[1] and "Last" in pages[1] and "Last" not in pages[0], pages
    tex = v3["export"](api, file, known, "tex")
    for part in [r"Start.\footnote{First with \emph{emphasis} and $ x_{i}^{2} $.}",
                 r"Manual.\footnote[7]{A website \url{https://example.org/item?id=2}.}",
                 r"After.\footnote{Cite Section \ref{sec:notes} and \href{https://example.net/}{the paper}.}"]:
        assert part in tex, tex
    assert tex.count(r"\footnote") == 4, tex
    print("Structured inline footnotes, numbering and links passed")


def check_title_and_page_space(api, root):
    """A title leaf consumes physical space but the next printed page is 1."""
    entry = root / "sub/leaf.tex"
    entry.write_text(r"""\documentclass{ltjsarticle}
\usepackage{needspace,hyperref}
\begin{document}
\begin{titlepage}\centering
Cover
\end{titlepage}
Start.
\smallskip
\needspace{2\baselineskip}
Short.
\Needspace{50\baselineskip}
Later.
\medskip
\Needspace*{2\baselineskip}
After.
\bigskip
End.
\end{document}""", encoding="utf8")
    draft = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                path="sub/leaf.tex")
    source = draft["source"]
    assert '\\titlepage(align="center"):\n    Cover' in source, source
    assert r"\need_lines(2)" in source and r"\need_lines(exact=true, 50)" in source
    assert r"\need_lines(fill=true, 2)" in source
    assert not draft["map"]["project"]["pending"]
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=source, map=draft["map"])
    file = PROJECT + "/sub/leaf.yu"
    known = api("sync", "snapshot", file=file)["known"]
    pdf = v3["export"](api, file, known, "pdf")
    if shutil.which("pdftotext"):
        text = subprocess.check_output(["pdftotext", "-", "-"], input=pdf).decode()
        pages = ["".join(page.split()) for page in text.split("\f") if page.strip()]
        assert len(pages) == 3 and "Cover" in pages[0], pages
        assert all(part in pages[1] for part in ["1", "Start", "Short"]), pages
        assert all(part in pages[2] for part in ["2", "Later", "After"]), pages
    tex = v3["export"](api, file, known, "tex")
    assert tex.count(r"\begin{titlepage}") == tex.count(r"\end{titlepage}") == 1, tex
    assert "\\begin{titlepage}\n  \\hypersetup{pageanchor=false}\n  \\centering" in tex, tex
    assert tex.count(r"\usepackage{needspace}") == 1, tex
    for skip in ["smallskip", "medskip", "bigskip"]:
        assert f"\\{skip}()" in source and f"\\par\\{skip}" in tex, tex
    for part in [r"\needspace{2\baselineskip}", r"\Needspace{50\baselineskip}",
                 r"\Needspace*{2\baselineskip}"]:
        assert part in tex, tex
    print("Title leaf, printed page numbers and conditional page breaks passed")


def check_heading_navigation(api, root):
    """The same heading is a single editable item, even with a bookmark and a label."""
    entry = root / "sub/navigation.tex"
    entry.write_text(r"""\documentclass[a4paper,11pt]{ltjsarticle}
\usepackage{needspace,bookmark}
\hypersetup{bookmarksnumbered=true,bookmarksdepth=3,bookmarksopen=true,bookmarksopenlevel=2}
\newcommand{\Detail}[2]{\par\needspace{5\baselineskip}\paragraph{#2}\phantomsection\pdfbookmark[5]{#2}{trial-ltsa:detail:#1}}
\newcommand{\Role}[2]{\par\needspace{6\baselineskip}\subsubsection*{#2}\phantomsection\label{trial-ltsa:role:#1}\pdfbookmark[4]{#2}{trial-ltsa:role-bookmark:#1}}
\newcommand{\TranslationLevel}{5}
\makeatletter
\newcommand{\entrymark}[3]{%
 \phantomsection\label{item:#2}%
 \bookmarksetup{depth=8}\bookmark[level=#1,dest=\@currentHref]{#3}\bookmarksetup{depth=3}%
}
\newcommand{\topicentry}[3]{%
 \par\needspace{4\baselineskip}%
 \@startsection{topichead}{#1}{\z@}%
 {1.6ex plus .4ex minus .2ex}{.5ex}%
 {\normalfont\normalsize\bfseries}*{%
 \entrymark{#1}{#2}{#3}#3}%
}
\makeatother
\begin{document}
\section{Parent}
Start.
\pdfbookmark[0]{A reader's guide}{guide}
\pdfbookmark[\TranslationLevel]{R and Julia}{languages}
Explanatory text.
\topicentry{2}{a}{First topic}
Short.
\begin{itemize}\setlength{\itemsep}{0pt}\setlength{\parskip}{0pt}
\item One
\item Two
\end{itemize}
\newpage
\topicentry{3}{b}{Second topic}
Later.
\Role{one}{A small role}
Role text.
\Detail{two}{A fine detail}Here is the main body.
\phantomsection\label{lead}\pdfbookmark[2]{Introduction}{lead}
\subsection*{Introduction}
After.
\pdfbookmark[\TranslationLevel]{R note}{rcode}
\subsubsection*{Long R note}
After again.
\subsection*{References and original notes}
\phantomsection\label{refs}\pdfbookmark[1]{References}{navref}
More.
See page \pageref{item:a} and \pageref{item:b}.
\end{document}""", encoding="utf8")
    draft = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                path="sub/navigation.tex")
    source = draft["source"]
    assert source.count("my topichead = heading_style(") == 1, source
    assert r'\bookmarks(numbered=true, depth=3, open=2)' in source
    assert r"""\bookmark("A reader's guide")""" in source
    assert r'\bookmark(level=5, "R and Julia")' in source
    assert r'\topichead(level=2, ref="item:a")[First topic]' in source
    assert r'\topichead(level=3, ref="item:b")[Second topic]' in source
    assert r'\paragraph_title(bookmark=5)[A fine detail]' in source
    assert source.count("Introduction") == 1 and source.count("A fine detail") == 1, source
    assert r'bookmark_title="R note"' in source and r'bookmark_title="References"' in source
    assert not draft["map"]["project"]["pending"]
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=source, map=draft["map"])
    file = PROJECT + "/sub/navigation.yu"
    known = api("sync", "snapshot", file=file)["known"]
    pdf = v3["export"](api, file, known, "pdf")
    assert b"/Outlines" in pdf
    tex = v3["export"](api, file, known, "tex")
    assert tex.count(r"\newcommand{\topichead}") == 1 and r"\topichead{2}{First topic}\label{item:a}" in tex, tex
    assert tex.count(r"\usepackage{bookmark}") == 1 and "bookmarksnumbered=true" in tex
    assert r"""\pdfbookmark[0]{A reader's guide}""" in tex
    assert r"\pdfbookmark[5]{R and Julia}" in tex
    assert r"\paragraph{A fine detail}" in tex and r"\pdfbookmark[5]{A fine detail}" in tex, tex
    assert r"\pdfbookmark[5]{R note}" in tex and r"\pdfbookmark[1]{References}" in tex
    assert r"\pageref{item:b}" in tex
    # Simulate a return trip from a collaborator, including an edited
    # heading and a label moved to its own line.
    edited = tex.replace(r"{2}{First topic}\label", "{3}{Revised topic}\n" + r"\label")
    (entry.parent / "revised.tex").write_text(edited, encoding="utf-8")
    revised = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                  path="sub/revised.tex")
    again = revised["source"]
    assert again.count("my topichead = heading_style(") == 1
    assert r'\topichead(level=3, ref="item:a")[Revised topic]' in again, again
    assert r'\topichead(level=3, ref="item:b")[Second topic]' in again
    assert r"\literal(" not in again and not revised["map"]["project"]["pending"]
    print("Reusable heading styles, manual PDF bookmarks and linked page references passed")


def check_terms_and_listings(api, root):
    """Terms can contain math. Only captioned listings advance the code counter."""
    entry = root / "sub/terms.tex"
    entry.write_text(r"""\documentclass[11pt]{ltjsarticle}
\usepackage{listings,hyperref,caption}
\renewcommand{\lstlistingname}{コード}
\begin{document}
\begin{description}
\item[] First item.
\item[Key] Short entry.
\item[{$F_i$}] Value with formula in its heading.
\item[{[S]}] \phantomsection\label{s} Reference.
\end{description}
See \ref{code:first} on p.\pageref{code:first} and \pageref{s}.
\begin{lstlisting}[language=Python,firstnumber=3,numbers=left,caption={First, $x$ with \ref{code:second}},label={code:first}]
def first(x):
    return x + 1
\end{lstlisting}
\begin{lstlisting}[language=Python]
pass
\end{lstlisting}
\newpage
\begin{lstlisting}[language=Python,caption={Second after \ref{code:first}},label=code:second]
print("Hello #")  # line
\end{lstlisting}
After. See \ref{code:second}.
\end{document}""", encoding="utf8")
    draft = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                path="sub/terms.tex")
    source = draft["source"]
    assert "\\description:\n    - First item." in source
    assert r"- \term[Key] Short entry." in source and r"- \term[$ F_i $] Value" in source, source
    assert r'- \term[\chars("[S]")] \anchor("s") Reference.' in source
    assert source.count('my codecaption = listing_caption("コード")') == 1
    assert source.count(r"\codecaption(") == 2
    assert 'def first(x):\n    return x + 1\n' in source
    assert not draft["map"]["project"]["pending"]
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=source, map=draft["map"])
    file = PROJECT + "/sub/terms.yu"
    known = api("sync", "snapshot", file=file)["known"]
    pdf = v3["export"](api, file, known, "pdf")
    assert b"/Link" in pdf
    tex = v3["export"](api, file, known, "tex")
    assert "\\begin{description}\n  \\item[] First item." in tex, tex
    assert r"\item[$ F_{i} $] Value" in tex and r"\item[{[S]}] \phantomsection\label{s} Reference." in tex
    assert tex.count(r"\renewcommand{\lstlistingname}{コード}") == 1
    assert tex.count(r"\usepackage{caption}") == 1
    assert tex.count(r"\begin{lstlisting}") == 3 and tex.count("caption={") == 2
    assert r"caption={First, $ x $ with \ref{code:second}},label={code:first}" in tex
    assert r"caption={Second after \ref{code:first}},label={code:second}" in tex
    assert "def first(x):\n    return x + 1\n" in tex
    assert r"\pageref{code:first}" in tex
    print("Definition terms, listing captions, unchanged indentation and forward references passed")


def check_minipage_code(api, root):
    """A program's indentation belongs to it, even under a nested block."""
    entry = root / "sub/minipage.tex"
    entry.write_text(r"""\documentclass[11pt]{ltjsarticle}
\usepackage{xcolor,listings,hyperref}
\lstset{basicstyle=\ttfamily\footnotesize,columns=fullflexible,breaklines=true,keepspaces=true,
    numbers=left,numberstyle=\tiny,frame=single,backgroundcolor=\color{black!3},tabsize=4}
\begin{document}
\section{Samples}
Start. See \pageref{pre} below and \pageref{end} for the end.
\par\noindent\begin{minipage}{\linewidth}\phantomsection\label{pre}
\begin{lstlisting}[language=C,frame=tlr,caption={Two lines and a brace},label={code:first}]
int main() {
    return 1;
}
\end{lstlisting}
\par\nopagebreak[4]\phantomsection\label{end}
\noindent\begin{minipage}{\linewidth}{\small\textbf{Postscript.} See the sample. $x$ is not part of it.}\end{minipage}\end{minipage}
\par\noindent Following.
\par\noindent\begin{minipage}[t]{.45\linewidth}
Left. $x + y$
\end{minipage}\hfill\vrule\hfill%
\begin{minipage}[t]{.5\linewidth}
Right.
\end{minipage}
\par After. See \ref{code:first}.
\begin{lstlisting}[language=C,frame=blr,xleftmargin=2em,numbersep=5pt,firstnumber=10]
int more() {
    return 2;
}
\end{lstlisting}
\end{document}""".replace("    return", "\treturn"), encoding="utf8")
    draft = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                path="sub/minipage.tex")
    source = draft["source"]
    assert not draft["map"]["project"]["pending"]
    assert source.count(r"\minipage:") == 2
    assert 'listing_caption(small=true, "Listing")' in source
    assert '    ```listing C frame=tlr shade=3 first=1 numbers=tiny tabsize=4\n    int main() {\n    \treturn 1;\n    }\n    ```' in source
    assert r"\minipages(widths=(0.45, 0.5), divider=true, left_pane):" in source
    assert "frame=blr shade=3 first=10 numbers=tiny sep=5pt indent=2em tabsize=4" in source
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=source, map=draft["map"])
    file = PROJECT + "/sub/minipage.yu"
    known = api("sync", "snapshot", file=file)["known"]
    assert b"/Link" in v3["export"](api, file, known, "pdf")
    tex = v3["export"](api, file, known, "tex")
    assert tex.count(r"\begin{minipage}") == tex.count(r"\end{minipage}") == 4
    assert r"\end{minipage}\hfill\vrule\hfill%" in tex, tex
    assert "int main() {\n\treturn 1;\n}\n" in tex
    assert "int more() {\n\treturn 2;\n}\n" in tex
    assert tex.count("xleftmargin=") == 1 and "numbersep=5pt,xleftmargin=2em" in tex
    assert "frame=tlr" in tex and "frame=blr" in tex and "frame=single" not in tex
    assert tex.count(r"backgroundcolor=\color{black!3}") == tex.count(r"numberstyle=\tiny") == 2
    print("Single, nested and adjacent minipages and exact listing tabs passed")


def check_article_images(api, root):
    folder = root / "sub"
    entry = folder / "paper-figures.tex"
    entry.write_text(r"""\documentclass{ltjsarticle}
\usepackage{graphicx,caption,hyperref}
\graphicspath{{fig/}}
\begin{document}
\hyperref[sec:start]{Go to the figure}.
\phantomsection\label{sec:start}\pdfbookmark[2]{Illustration}{nav}
\subsection*{Illustration}
\begin{figure}[htbp]\centering
\includegraphics[width=.8\linewidth]{plot.png}
\caption*{A note.}
\caption{One}\label{fig:one}
\end{figure}
After. See \ref{fig:one}.
\includegraphics[width=40mm,keepaspectratio]{plot.png}
\includegraphics[page=2]{absent.pdf}
\end{document}""", encoding="utf-8")
    draft = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                path="sub/" + entry.name)
    source, mapping = draft["source"], draft["map"]
    image = "paper-figures-figure-1.png"
    assert mapping["project"]["media_outputs"] == [image]
    assert mapping["project"]["pending"] == [r"\includegraphics[page=2]{absent.pdf}"]
    assert r'\graphic(width=80, "' + image + '")' in source and source.count(image) == 2
    assert r'\figure_block(place="htbp"):' in source and "\n    \\figcaption(" in source
    assert r'\link_to("sec_start")[Go to the figure]' in source, source
    assert source.count("Illustration") == 1 and "numbered=false" in source
    assert "points=113." in source and r"\place(" not in source
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=source, map=mapping)
    file = PROJECT + "/sub/paper-figures.yu"
    snap = api("sync", "snapshot", file=file)
    assert json.loads(snap["inputs"][".yumark-media"]) == {image: [16, 8]}
    assert not (folder / ".yumark-media").exists()
    assert b"/Image" in v3["export"](api, file, snap["known"], "pdf")
    tex = v3["export"](api, file, snap["known"], "tex")
    figure = tex.split(r"\begin{figure}[htbp]", 1)[1].split(r"\end{figure}", 1)[0]
    assert r"\hyperref[sec:start]{Go to the figure}" in tex, tex
    assert tex.count(r"\subsection*{Illustration}\label{sec:start}") == 1
    assert tex.count(r"\pdfbookmark[2]{Illustration}") == 1 and tex.count("Illustration") == 2
    assert "\n  \\caption*{A note.}\n  \\caption{One}" in figure, figure
    assert figure.count(image) == 1 and r"\centering" in figure
    assert r"\caption{One}\label{fig:one}" in figure and r"\captionof{figure}" not in tex
    assert r"\ref{fig:one}" in tex
    assert tex.count(image) == 2 and r"width=0.8\linewidth" in tex
    assert (folder / image).read_bytes() == (folder / "fig/plot.png").read_bytes()
    print("Article figures, proportions, repeated images, missing PDF and TeX export passed")


def plot_sheet(size=1200):
    """A single page with a real RGB stream exceeding 4 MiB by default."""
    draw = b"q 90 0 0 90 0 0 cm /Plot Do Q"
    pixels = b"\x33\x88\xee" * (size * size)
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 90 90] "
        b"/Resources << /XObject << /Plot 4 0 R >> >> /Contents 5 0 R >>",
        b"<< /Type /XObject /Subtype /Image /Width %d /Height %d "
        b"/ColorSpace /DeviceRGB /BitsPerComponent 8 /Length %d >>\nstream\n" % (size, size, len(pixels))
        + pixels + b"\nendstream",
        b"<< /Length %d >>\nstream\n" % len(draw) + draw + b"\nendstream",
    ]
    data = bytearray(b"%PDF-1.4\n")
    offsets = []
    for i, body in enumerate(objects, 1):
        offsets.append(len(data))
        data.extend(b"%d 0 obj\n" % i + body + b"\nendobj\n")
    table = len(data)
    data.extend(b"xref\n0 6\n0000000000 65535 f \n")
    for offset in offsets:
        data.extend(b"%010d 00000 n \n" % offset)
    data.extend(b"trailer\n<< /Root 1 0 R /Size 6 >>\nstartxref\n%d\n%%%%EOF\n" % table)
    return data


def check_cropped_plot(api, root):
    # Three views of the same page. Two equivalent crops share a vector file.
    raw = plot_sheet(4)
    (root / "figures/regions.pdf").write_bytes(raw)
    entry = root / "sub/regions.tex"
    entry.write_text(r"""\documentclass{ltjsarticle}
\usepackage{graphicx}
\newcommand{\PlotWidth}{.8}
\renewcommand{\PlotWidth}{.72}
\begin{document}
\includegraphics[page=1,trim=5 10 15 20,clip,width=\PlotWidth\linewidth]{figures/regions.pdf}
\includegraphics[width=.98\linewidth,clip=true,trim={5bp 10 15 20}]{figures/regions.pdf}
\includegraphics[clip,pagebox=mediabox,trim=0 0 0 0]{figures/regions.pdf}
\includegraphics[trim=55 10 55 10,clip]{figures/regions.pdf}
\end{document}""", encoding="utf8")
    draft = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                path="sub/regions.tex")
    source, mapping = draft["source"], draft["map"]
    names = ["regions-figure-1.pdf", "regions-figure-2.pdf"]
    assert sorted(mapping["project"]["media_outputs"]) == names, mapping["project"]
    assert len(mapping["project"]["pending"]) == 1 and "trim=55" in mapping["project"]["pending"][0]
    assert source.count(names[0]) == 2 and source.count(names[1]) == 1, source
    assert r'\graphic(width=72, "regions-figure-1.pdf")' in source, source
    assert "図の倍率" not in json.dumps(mapping, ensure_ascii=False)
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=source, map=mapping)
    assert (root / "figures/regions.pdf").read_bytes() == raw
    file = PROJECT + "/sub/regions.yu"
    snap = api("sync", "snapshot", file=file)
    assert json.loads(snap["inputs"][".yumark-media"]) == {
        names[0]: [70 * 16, 60 * 16], names[1]: [90 * 16, 90 * 16]
    }
    cropped = (entry.parent / names[0]).read_bytes()
    assert b"1 0 0 1 -5 -10 cm" in cropped and b"/Form" in cropped
    pdf = v3["export"](api, file, snap["known"], "pdf")
    assert b"/Form" in pdf
    tex = v3["export"](api, file, snap["known"], "tex")
    assert tex.count(names[0]) == 2 and tex.count(names[1]) == 1
    print("Cropped and full PDF views, preamble width and invalid crop passed")


def check_large_plot(api, root):
    # Do not convert a heavy vector page to its low-resolution screen preview.
    (root / "figures/large-plot.pdf").write_bytes(plot_sheet())
    entry = root / "sub/largeplots.tex"
    entry.write_text(r"""\documentclass{ltjsarticle}
\usepackage{graphicx}
\begin{document}Plot\par
\noindent\includegraphics[width=.4\linewidth,height=.84\textheight,keepaspectratio]{figures/large-plot.pdf}
\includegraphics[width=.3\linewidth]{figures/large-plot.pdf}
\end{document}""", encoding="utf8")
    api("ask", "accepted", id="largeplots", message="/tex sub/largeplots.tex",
        permission="accept_edits", file=THREAD, project=PROJECT)
    turn = v3["until_complete"](api, "largeplots", THREAD)["chat"][-1]
    assert turn["phase"] == "done", turn["reply"]
    file = PROJECT + "/sub/largeplots.yu"
    name = "largeplots-figure-1.pdf"
    source = entry.with_suffix(".yu").read_text(encoding="utf8")
    assert source.count(name) == 2 and not (entry.parent / "largeplots-figure-2.pdf").exists(), source
    assert r'\graphic(width=40, height_percent=84, "largeplots-figure-1.pdf")' in source, source
    assert 4 << 20 < (entry.parent / name).stat().st_size <= 8 << 20
    preview = base64.b64decode(api("image", "image", file=file, name=name)["bytes"])
    assert preview.startswith(b"\x89PNG\r\n\x1a\n") and len(preview) <= 4 << 20
    known = api("sync", "snapshot", file=file)["known"]
    pdf = v3["export"](api, file, known, "pdf")
    assert b"/Image" in pdf and b"/Form" in pdf
    tex = v3["export"](api, file, known, "tex")
    assert tex.count(name) == 2 and r"height=0.84\textheight" in tex, tex
    assert "Plot\n\n\\noindent\\includegraphics" in tex and tex.count(r"\noindent") == 1, tex
    print("Large PDF page, shared copy, raster preview and vector export passed")


def check_pdf_figures(api, root):
    slides = root / "drawing-pages.tex"
    slides.write_text(r"""\documentclass{ltjsarticle}
\begin{document}FirstDrawing\newpage SecondDrawing\end{document}""", encoding="utf8")
    original = make_reference(api, slides.name)
    folder = root / "figures"
    folder.mkdir(exist_ok=True)
    pdf = folder / "drawing.pdf"
    pdf.write_bytes(original)
    bitmap = folder / "photo.png"
    bitmap.write_bytes(base64.b64decode(v3["PNG"]))
    entry = root / "sub/vector.tex"
    entry.write_text(r"""\documentclass{ltjsarticle}
\usepackage{graphicx}
\graphicspath{{figures/}}
\begin{document}Before.
\includegraphics[page=2,width=.4\linewidth]{drawing.pdf}
\includegraphics[page=1,width=.3\linewidth]{drawing}
\includegraphics[page=2,width=.25\linewidth]{drawing.pdf}
\includegraphics[width=.2\linewidth]{photo.png}
\includegraphics[page=9]{drawing.pdf}
After.\end{document}""", encoding="utf8")
    preview = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                  path="sub/vector.tex")
    pdf.write_bytes(original + b"%change\n")
    api("save_migration", "error", file=THREAD, workspace=PROJECT, folder="",
        source=preview["source"], map=preview["map"])
    target = entry.with_suffix(".yu")
    assert not target.exists()
    pdf.write_bytes(original)
    api("ask", "accepted", id="vector", message="/tex sub/vector.tex",
        permission="accept_edits", file=THREAD, project=PROJECT)
    turn = v3["until_complete"](api, "vector", THREAD)["chat"][-1]
    assert turn["phase"] == "done" and not turn.get("suggestions"), turn["reply"]
    source = target.read_text(encoding="utf-8")
    mapping = json.loads(entry.with_suffix(".yu.map.json").read_bytes())["project"]
    assert sorted(mapping["media"]) == ["figures/drawing.pdf", "figures/photo.png"], mapping
    assert len(mapping["pending"]) == 1 and "page=9" in mapping["pending"][0]
    assert source.count("vector-figure-1.pdf") == 2 and source.count("vector-figure-2.pdf") == 1
    assert "vector-figure-3.png" in source and pdf.read_bytes() == original
    file = PROJECT + "/sub/vector.yu"
    for i, word in [(1, "SecondDrawing"), (2, "FirstDrawing")]:
        name = f"vector-figure-{i}.pdf"
        image = base64.b64decode(api("image", "image", file=file, name=name)["bytes"])
        assert image.startswith(b"\x89PNG\r\n\x1a\n")
        data = target.with_name(name).read_bytes()
        assert data.startswith(b"%PDF-") and data != original
        if shutil.which("pdftotext"):
            text = subprocess.check_output(["pdftotext", "-", "-"], input=data).decode()
            assert word in "".join(text.split()) and text.count("Drawing") == 1, text
    known = api("sync", "snapshot", file=file)["known"]
    out = v3["export"](api, file, known, "pdf")
    assert b"/Form" in out and b"/Image" in out
    tex = v3["export"](api, file, known, "tex")
    assert tex.count("vector-figure-1.pdf") == 2 and tex.count("vector-figure-2.pdf") == 1
    print("Selected vector pages, root graphicspath, image preview and PDF/TeX re-export passed")


def check_author_resources(api, root):
    # Even an unused command with a literal path should not add a dependency.
    folder = root / "sub"
    entry = folder / "notes.tex"
    original = r"""\documentclass{ltjsarticle}
\usepackage{listings,graphicx}
\newcommand{\assets}{fig}
\newcommand{\photo}[2][.5]{\includegraphics[width=#1\linewidth,keepaspectratio]{\assets/#2}}
\newcommand{\sample}[4]{\lstinputlisting[language=Python,firstline=#2,lastline=#3,caption={#4}]{\assets/#1}}
\newcommand{\unused}{\lstinputlisting{unused.py}}
\newcommand{\symbolrow}[3]{\par\noindent\begin{minipage}{\linewidth}
\setbox2=\hbox{$#2$}\ifdim\wd2>.45\linewidth
#1\hfill#3\par\nobreak\noindent\hspace{1em}\box2
\else\makebox[.4\linewidth][l]{#1}\box2\hfill#3\fi\end{minipage}\par\vspace{5pt}}
\begin{document}
\photo{plot.png}
\sample{code.py}{2}{3}{One, two}
\symbolrow{面積}{\mathcal{A}=\pi r^2}{第一}
\end{document}"""
    entry.write_text(original, encoding="utf-8")
    (folder / "unused.py").write_text("unreachable\n")
    snippet = "raise Exception()\nx = 42\nprint(x)\nraise Exception()\n"
    code = folder / "fig/code.py"
    code.write_text(snippet)
    preview = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                  path="sub/notes.tex")
    inputs = preview["map"]["project"]["inputs"]
    assert set(inputs) == {"sub/notes.tex", "sub/fig/code.py"}, inputs
    code.write_text(snippet + "# changed\n")
    api("save_migration", "error", file=THREAD, workspace=PROJECT, folder="",
        source=preview["source"], map=preview["map"])
    target = entry.with_suffix(".yu")
    assert not target.exists()
    code.write_text(snippet)
    api("ask", "accepted", id="wrapped", message="/tex sub/notes.tex",
        permission="accept_edits", file=THREAD, project=PROJECT)
    turn = v3["until_complete"](api, "wrapped", THREAD)["chat"][-1]
    assert turn["phase"] == "done" and not turn.get("suggestions"), turn["reply"]
    source = target.read_text(encoding="utf-8")
    head, body = source.split("\n...\n", 1)
    assert "my symbolrow = formula_entry(" in head
    assert r"\symbolrow[面積][$ cal(A)=" in body
    assert r'\graphic(width=50, "notes-figure-1.png")' in body
    assert "One, two" in body and "x = 42\nprint(x)" in body and "raise" not in body
    assert r"\literal(" not in body and entry.read_text(encoding="utf-8") == original
    assert code.read_text() == snippet
    assert not json.loads(entry.with_suffix(".yu.map.json").read_bytes())["project"]["pending"]
    file = PROJECT + "/sub/notes.yu"
    known = api("sync", "snapshot", file=file)["known"]
    assert b"/Image" in v3["export"](api, file, known, "pdf")
    tex = v3["export"](api, file, known, "tex")
    assert "notes-figure-1.png" in tex and "print(x)" in tex and r"\ifdim" in tex
    print("Author file arguments, formula index, line range, stale source and chat save passed")


def check_local_style(api, root):
    directory = root / "talk"
    assets = directory / "style"
    assets.mkdir(parents=True)
    entry = directory / "talk.tex"
    entry.write_text(r"""\documentclass[aspectratio=169,10pt]{beamer}
\IfFileExists{./style/page.sty}{%
 \def\input@path{{./style/}}%
 \graphicspath{{./style/}}%
}{}
\usepackage{page}
\begin{document}
\begin{frame}[plain]
\begin{gdpage}
\GDrect{0}{0}{1600}{900}{FCFCFC}
\GDtext{50}{60}{1200}{l}{30}{123456}{\textbf{Numbers 1--3}}
\GDpanel{200}{400}{350}{250}{800}{600}{40bp 60bp 80bp 120bp}{example.png}
\end{gdpage}
\note{Speaker only.\par Second note.}
\end{frame}
\end{document}""")
    original = base64.b64decode(v3["PNG"])
    (assets / "example.png").write_bytes(original)
    style = assets / "page.sty"
    definition = r"""\RequirePackage{graphicx}
\setbeamercolor{normal text}{fg=black,bg=white}
\setbeamertemplate{footline}{}
\newenvironment{gdpage}{\setlength{\unitlength}{0.1mm}\begin{picture}(1600,900)}{\end{picture}}
\endinput
This must never appear."""
    style.write_text(definition)
    draft = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT, path="talk/talk.tex")
    source, mapping = draft["source"], draft["map"]
    assert "use std::mark::beamer::theme::*" in source
    assert r"\frame(plain = true)" in source and r"\rect_at(0, 0, 160, 90" in source
    assert r"\text_box(bold = true, 5, 6, 120, 3," in source
    assert r"\image_at(trim = crop(0.05, 0.2, 0.1, 0.1)" in source
    assert "This must never appear" not in source
    assert mapping["project"]["styles"] == ["talk/style/page.sty"]
    assert not mapping["project"]["pending"]
    args = dict(file=THREAD, workspace=PROJECT, folder="", source=source, map=mapping)
    style.write_text(definition.replace("0.1mm", "0.2mm"))
    api("save_migration", "error", **args)
    assert not entry.with_suffix(".yu").exists()
    style.write_text(definition)
    api("save_migration", "saved", **args)
    file = PROJECT + "/talk/talk.yu"
    known = api("sync", "snapshot", file=file)["known"]
    pdf = v3["export"](api, file, known, "pdf")
    tex = v3["export"](api, file, known, "tex")
    assert b"/Image" in pdf and r"\clipbox{" in tex and r"\SlideText{" in tex
    assert r"\note{" in tex and tex.count("Speaker only.") == 1
    if shutil.which("pdftotext"):
        text = subprocess.run(["pdftotext", "-", "-"], input=pdf,
                              stdout=subprocess.PIPE, check=True).stdout.decode()
        assert "1–3" in "".join(text.split()) and "Speaker" not in text, text
    assert (assets / "example.png").read_bytes() == original and style.read_text() == definition
    print("Local package resolution, dependency conflicts, editable picture, crop, notes and re-export passed")


def check_claims(api, root):
    entry = root / "lemmas.tex"
    entry.write_bytes(NUMBERED_CLAIMS.encode())
    draft = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT, path=entry.name)
    source = draft["source"]
    assert source.count(r"\claim(") == 2 and r"\literal(" not in source
    assert '\\lemma(ref="lem_first")' in source and '\\lemma(ref="lem_next")' in source
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=source, map=draft["map"])
    file = PROJECT + "/lemmas.yu"
    known = api("sync", "snapshot", file=file)["known"]
    pdf = v3["export"](api, file, known, "pdf")
    tex = v3["export"](api, file, known, "tex")
    # A single, document-wide counter produces 1 and 2, even inside
    # section 1. A conventional lemma should be editable in LaTeX.
    assert r"\newtheorem{lemma}{補題}" in tex.splitlines()
    assert r"\setcounter{lemma}" not in tex and r"\renewcommand{\section}" not in tex
    for name in ("first", "next"):
        assert rf"\begin{{lemma}}\label{{{name}}}" in tex and rf"\ref{{{name}}}" in tex
    assert tex.count(r"\end{lemma}") == 2 and r"\pageref{proof}" in tex and r"\hfill" in tex
    assert r"\textbackslash{}go" not in tex
    # Quoted math atoms are literal. A string escape would print as source.
    assert source.count('"%"') == 2 and r'\u{25}' not in source, source
    assert tex.count(r"\%") == 2 and r"\textbackslash{}u" not in tex, tex
    if shutil.which("pdftotext"):
        text = subprocess.run(["pdftotext", "-layout", "-", "-"], input=pdf,
                              stdout=subprocess.PIPE, check=True).stdout.decode()
        tight = "".join(text.split())
        for value in ("証明p.2", "95%", "残りは5%"):
            assert value in tight, text
    print("Numbered lemmas, links and live TeX page references passed")


def check_literal_commands(api, root):
    entry = root / "legacy.tex"
    original = r"""\documentclass{ltjsarticle}
\begin{document}
\section{Notes}
資料：\LegacyMark{A} と \LegacyMark{B}。

\MinorHint{再検査}。ここはサンプル \verb|\IgnoredCommand|。
\end{document}
"""
    entry.write_text(original, encoding="utf8")
    api("ask", "accepted", id="legacy", message="/tex legacy.tex", file=THREAD, project=PROJECT)
    turn = v3["until_complete"](api, "legacy", THREAD)["chat"][-1]
    assert turn["phase"] == "done", turn["reply"]
    assert "本文に TeX のまま残った命令が 3 件" in turn["reply"], turn["reply"]
    assert "LegacyMark" not in json.dumps(turn["progress"]), turn["progress"]
    (draft,) = turn["suggestions"]
    mapping = draft["map"]
    report = mapping["literal_commands"]
    assert report["total"] == 3
    assert [(r["name"], r["count"]) for r in report["commands"]] == [
        ("LegacyMark", 2), ("MinorHint", 1)]
    for command in report["commands"]:
        (i,) = command["items"]
        item = mapping["items"][i]
        text = draft["source"].encode()[item["yu_start"]:item["yu_end"]].decode()
        assert command["name"] in text
    assert not entry.with_suffix(".yu").exists()
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=draft["source"], map=mapping)
    assert entry.read_text(encoding="utf8") == original
    saved = json.loads(entry.with_suffix(".yu.map.json").read_bytes())
    assert saved["literal_commands"] == report
    print("Unconverted commands are counted independently of math, comments and verbatim examples")


def check_unresolved_references(api, root):
    entry = root / "references.tex"
    target = entry.with_suffix(".yu")
    entry.write_bytes(MISSING_REFS.encode())
    api("ask", "accepted", id="refs", message="/tex references.tex", file=THREAD, project=PROJECT)
    turn = v3["until_complete"](api, "refs", THREAD)["chat"][-1]
    assert turn["phase"] == "done" and not target.exists(), turn
    (draft,) = turn["suggestions"]
    ready = turn["progress"][-1]
    assert ready["kind"] == "tex_ready" and ready["unresolved"] == 2
    assert "キーが 2 件" in turn["reply"] and "thm:limit" not in json.dumps(turn["progress"])
    source, mapping = draft["source"], draft["map"]
    assert mapping["unresolved_references"] == ["eq:bound", "thm:limit"]
    assert any("unresolved label" in (item.get("review") or []) for item in mapping["items"])
    assert r"\literal(" not in source
    for text in ("Erdős", "Świat", "Théodore Müller", "García と Łukasz", r"\newpage()"):
        assert text in source, text
    assert source.count(r"\missing(") == 3 and " §" not in source
    api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
        source=source, map=mapping)
    assert target.read_bytes() == source.encode() and entry.read_bytes() == MISSING_REFS.encode()
    file = PROJECT + "/references.yu"
    known = api("sync", "snapshot", file=file)["known"]
    v3["export"](api, file, known, "pdf")
    latex = v3["export"](api, file, known, "tex")
    for ref in (r"\ref{thm:limit}", r"\eqref{eq:bound}", r"\pageref{thm:limit}",
                r"\ref{sec:intro}", r"\pageref{sec:intro}"):
        assert ref in latex, ref
    # These accents compose in OT1. Keep Computer Modern and let jsclasses
    # format the section instead of switching the entire paper to Latin Modern.
    assert latex.startswith("% !TeX program = uplatex\n") and "]{jsarticle}" in latex
    assert "{fontenc}" not in latex and "{lmodern}" not in latex, latex
    assert "Erdős と Świat" in latex and "Théodore Müller" in latex, latex
    assert r"\section{García と Łukasz}\label{sec:intro}" in latex
    assert r"\renewcommand{\section}" not in latex
    # An explicit Latin Modern request still needs the T1 metrics on export.
    modern = root / "modern.tex"
    modern.write_text(r"""\documentclass{amsart}
\usepackage{lmodern}
\begin{document}
Th\'eodore M{\"u}ller
\end{document}
""", encoding="utf8")
    draft = api("preview_migration", "migration_draft", file=THREAD, project=PROJECT,
                path=modern.name)
    assert "lmodern=true" in draft["source"], draft["source"]
    file = "modern-preview.yu"
    api("create", "saved", file=file, source=draft["source"])
    known = api("sync", "snapshot", file=file)["known"]
    latex = v3["export"](api, file, known, "tex")
    assert r"\usepackage[T1]{fontenc}" in latex and r"\usepackage{lmodern}" in latex, latex
    assert "Théodore Müller" in latex
    # The generic article path uses only two Japanese fonts by default.
    article = root / "names.tex"
    article.write_text(MISSING_REFS.replace("jsarticle", "article"))
    pdf = make_reference(api, article.name)
    if shutil.which("pdftotext"):
        text = subprocess.run(["pdftotext", "-", "-"], input=pdf,
            stdout=subprocess.PIPE, check=True).stdout.decode()
        for name in ("Erdős", "Świat", "Théodore", "Müller", "García", "Łukasz"):
            assert name in text, text
    print("Accented names, live references, review of distinct missing keys and re-export passed")


def test_tex(server):
    """Real local canvas, project MCP, server commit, and stale revisions."""
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        root = d / "documents"
        fake = fixture(d, root)
        path = root / "study/main.tex"
        text = TEX_MATH
        path.write_bytes(text.encode())
        target = path.parent / "translation"
        with (v3["server"](server, root, d / "state", desktop={}, codex=fake) as addr,
              v3["client"](addr) as api):
            api("bind_project", "thread", file=THREAD, previous="", project=PROJECT)
            api("ask", "accepted", file=THREAD, id="tex", project=PROJECT, message="TeX 準備")
            turn = v3["until_complete"](api, "tex", THREAD)["chat"][-1]
            assert turn["phase"] == "done", turn
            (offer,) = turn["suggestions"]
            assert offer["kind"] == "migration" and not target.exists()
            source, mapping = offer["source"], offer["map"]
            assert "Excluded" not in source and "A lemma" in source
            assert mapping["format"] == "yumark-tex-map" and mapping["version"] == 1
            assert mapping["draft"]["path"] == "translation/main.yu"
            assert mapping["draft"]["source"] == source
            assert mapping["draft"]["review"] == "pending"
            assert mapping["origin"]["section_start"] == text.encode().rindex(b"\\section")
            summary = json.loads(turn["reply"])
            assert ("math" in summary) == ("math" in mapping)
            if "math" in mapping:
                assert summary["math"] == dict(
                    formulas=3, converted=2, literal=1, definitions=1, uses=1,
                    kinds={"inline": 2, "display": 1}, reasons={r"unsupported command: \unknown": 1}
                ), summary
                assert "literal TeX" in summary["warnings"]
                check_math_map(mapping, text, source)
            for item in mapping["items"]:
                assert text.encode()[item["start"]:item["end"]].decode() == item["original"]
                assert source.encode()[item["yu_start"]:item["yu_end"]].decode().strip()
            cmd = dict(file=THREAD, workspace=PROJECT, folder=offer["folder"],
                       source=source, map=mapping)
            for wrong in (dict(folder="../unsafe"), dict(source="say 0"), dict(key="wrong")):
                api("save_migration", "error", **{**cmd, **wrong})
            invalid = json.loads(json.dumps(mapping))
            invalid["items"][0]["yu_start"] = 0
            api("save_migration", "error", **{**cmd, "map": invalid})
            if "math" in mapping:
                invalid = json.loads(json.dumps(mapping))
                invalid["math"]["formulas"][1]["reason"] = "edited"
                api("save_migration", "error", **{**cmd, "map": invalid})
            assert not target.exists()
            path.write_bytes((text + "edit").encode())
            api("save_migration", "error", **cmd)
            assert not target.exists()
            path.write_bytes(text.encode())
            api("save_migration", "saved", **cmd)
            api("save_migration", "error", **cmd)
            assert set(p.name for p in target.iterdir()) == {"main.yu", "main.yu.map.json"}
            assert (target / "main.yu").read_bytes() == source.encode()
            assert json.loads((target / "main.yu.map.json").read_text()) == mapping
            assert path.read_bytes() == text.encode()
            assert not list(path.parent.glob(".fuzukue-*"))
            check_slides(api, path.parent)
            check_folder(api, path.parent, text)
            check_bibliography(api, path.parent)
            check_pdf_reference(api, path.parent)
            check_literal_commands(api, path.parent)
            check_unresolved_references(api, path.parent)
            check_frame_links(api, path.parent)
            check_slide_images(api, path.parent)
            check_local_style(api, path.parent)
            check_inline_notes(api, path.parent)
            check_title_and_page_space(api, path.parent)
            check_heading_navigation(api, path.parent)
            check_terms_and_listings(api, path.parent)
            check_minipage_code(api, path.parent)
            check_article_images(api, path.parent)
            check_claims(api, path.parent)
            check_author_resources(api, path.parent)
            check_pdf_figures(api, path.parent)
            check_cropped_plot(api, path.parent)
            check_large_plot(api, path.parent)
    print("TeX section selection, proposal, revision checks and paired save passed")


if __name__ == "__main__":
    if os.environ.get("FUZUKUE_YUMARK_CANVAS"):
        test_tex(Path(sys.argv[1]).resolve())
    test_registered(Path(sys.argv[1]).resolve())
    test(Path(sys.argv[1]).resolve())
