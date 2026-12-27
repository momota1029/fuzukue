"""Writing harnesses in v3. All documents and projects are disposable."""
import hashlib
import json
import os
import subprocess
import runpy
import sys
import tempfile
from pathlib import Path

project = runpy.run_path(str(Path(__file__).with_name("test-v3-project.py")))
v3 = project["v3"]
THREAD = project["THREAD"]
PROJECT = project["PROJECT"]
DECK = "writing/notes/harness"
LEMMA = "cards/prop/step.md"
BASE = "cards/def/base.md"
PROSE = "cards/expl/example.md"
PAPER = """---
id: step
kind: lemma
title: 有界な列の評価
status: verified  # keep the comment
requires: [base]
lean: [Notes.step]
source: notes.tex:42
questions: []
---
## Statement

各項の絶対値は 1 以下である。

## Proof

仮定から従う。

## Notes

境界の場合も調べる。
"""
ORDER = """sections:
- title: 列と極限
  items:
  - {card: step, proof: later}
  - base
  - example
appendix: [{section: 補遺}, {proof_of: step}]
"""
NEW = "すべての項の絶対値は 1 以下である。"


def fixture(root, deck=DECK):
    folder = root / deck
    digest = hashlib.sha256("各項の絶対値は 1 以下である。 仮定から従う。".encode()).hexdigest()[:8]
    for path, text in {
        "harness.toml": 'language = "ja"\n',
        "structure.yaml": ORDER,
        LEMMA: PAPER,
        BASE: "---\nid: base\nkind: definition\ntitle: 有界性\nstatus: stated\n---\n## Statement\n上界を持つ列。\n",
        PROSE: "---\nid: example\nkind: explanation\ntitle: 具体例と直感\nrole: intro\nexplains: [step]\n"
               f"anchors: {{step: '{digest}'}}\n---\n最初に例を挙げる。\n",
        "paper/cards.tex": "generated\n",
        "source-snapshot/notes.tex": "original\n",
    }.items():
        dest = folder / path
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(text.encode())
    return folder


def copy_cards(server, base, root):
    (root / ".git").mkdir()
    before = {p: p.read_bytes() for p in root.rglob("*") if p.is_file()}

    def copy(dst, ok=False):
        run = subprocess.run([server, "--copy-cards", root, dst], capture_output=True)
        assert (run.returncode == 0) == ok, run

    copy(root / "copy")
    assert not (root / "copy").exists()
    (base / "elsewhere-git").mkdir()
    (base / "elsewhere-git" / ".git").write_text("gitdir: somewhere\n")
    copy(base / "elsewhere-git" / "copy")
    assert not (base / "elsewhere-git" / "copy").exists()
    target = base / "sandbox"
    copy(target, ok=True)
    copy(target)
    manifest = json.loads((target / ".fuzukue-card-copy.json").read_text())
    assert manifest["cards"] == 6 and manifest["manuscripts"] == 2
    assert not (target / ".git").exists()
    assert len(manifest["sha256"]) == 10
    for rel, digest in manifest["sha256"].items():
        assert (target / rel).read_bytes() == before[root / rel]
        assert hashlib.sha256((target / rel).read_bytes()).hexdigest() == digest
    assert not list(target.rglob("*.tex"))
    assert not list(target.rglob("*.py"))
    (target / DECK / LEMMA).write_text("sandbox edit")
    assert all(p.read_bytes() == data for p, data in before.items())


def launcher(server, base, original, app=None):
    """Exercise a private first start, edit and resume without a source folder."""
    script = Path(__file__).with_name("open-v3-card-copy.py")
    if app is None:
        app = base / "Fuzukue v3.app"
        programs = app / "Contents/MacOS"
        programs.mkdir(parents=True)
        (programs / "fuzukue-v3-server").symlink_to(Path(server).resolve())
        (programs / "fuzukue").symlink_to(Path(sys.executable).resolve())
    work = base / "独立した 作業先"
    paths = {p: p.read_bytes() for p in original.rglob("*") if p.is_file()}

    def invoke(*params, ok=False):
        run = subprocess.run([sys.executable, "-I", script, "--app", app, "--check", *params],
                             capture_output=True, timeout=60)
        assert (run.returncode == 0) == ok, run
        if ok:
            assert "カード 6 枚" in run.stdout.decode(), run

    if server:
        kit = base / "Fuzukue Card Editor"
        kit.mkdir()
        (kit / "Fuzukue v3.app").symlink_to(app, target_is_directory=True)
        (kit / "open-v3-card-copy.py").symlink_to(script.resolve())
        command = script.parent / "release/cards.command"
        (kit / "カードを編集.command").write_bytes(command.read_bytes())
        (kit / "カードを編集.command").chmod(0o755)
        launcher_kit(kit, base, original)
    alias = base / "alias"
    alias.symlink_to(original, target_is_directory=True)
    invoke("--new", alias, original / "must-not-exist")
    invoke("--new", original, alias / "must-not-exist")
    assert not (original / "must-not-exist").exists()
    invoke(original)
    invoke("--new", original, work, ok=True)
    saved = work / "documents/カード" / DECK / LEMMA
    assert saved.read_text() == PAPER
    revised = PAPER.replace("境界", "端点")
    saved.write_text(revised)
    invoke("--new", original, work)
    hidden = original.rename(base / "away")
    try:
        invoke(work, ok=True)
        assert saved.read_text() == revised
        (work / "documents/カード").rename(work / "safe")
        (work / "documents/カード").symlink_to(hidden, target_is_directory=True)
        invoke(work)
    finally:
        hidden.rename(original)
    assert all(p.read_bytes() == data for p, data in paths.items())
    print("Private desktop copy, resume without the input and link guards passed")


def launcher_kit(kit, base, original):
    """Run the packaged Finder shortcut with a stand-in for the folder dialog."""
    home = base / "test home"
    home.mkdir()
    work = home / "Fuzukue Cards"
    picker = home / "osascript"
    picker.write_text('#!/bin/sh\nprintf "%s/\\n" "$CHOICE"\n', encoding="utf-8")
    picker.chmod(0o700)
    before = {p: p.read_bytes() for p in original.rglob("*") if p.is_file()}

    def invoke(choice, ok):
        env = dict(os.environ, HOME=str(home), CHOICE=str(choice),
                   PATH=str(home) + os.pathsep + os.environ["PATH"])
        result = subprocess.run([kit / "カードを編集.command", "--check"], cwd=home, env=env,
                                capture_output=True, timeout=60)
        assert (result.returncode == 0) == ok, result
        if ok:
            assert "カード 6 枚" in result.stdout.decode(), result

    empty = base / "原稿のない フォルダ"
    empty.mkdir()
    invoke(empty, False)
    assert not work.exists()
    invoke(original, True)
    saved = work / "documents/カード" / DECK / LEMMA
    assert saved.read_text() == PAPER
    revised = PAPER.replace("境界", "端点")
    saved.write_text(revised)
    picker.write_text("#!/bin/sh\nexit 21\n", encoding="utf-8")
    invoke(empty, True)
    assert saved.read_text() == revised
    assert all(p.read_bytes() == data for p, data in before.items())
    print("First launch, retrying an empty choice and reopening with no dialog passed")


def packaged_edits(kit, base, original):
    """Use the actual bundled tools, the private demo and the copy the shortcut created."""
    from unittest.mock import patch

    launch = runpy.run_path(str(kit / "open-v3-card-copy.py"))
    client, data = launch["locations"](kit / "Fuzukue v3.app")
    server = client.with_name("fuzukue-v3-server")
    work = base / "test home/Fuzukue Cards"
    docs = work / "documents"
    folder = docs / "カード" / DECK
    env = launch["environment"](client.parent, data, work)
    args = dict(file=THREAD, project=launch["PROJECT"])
    save = dict(file=THREAD, workspace=args["project"])
    before = {p: p.read_bytes() for p in original.rglob("*") if p.is_file()}
    target = folder / "structure.yu"
    with patch.dict(os.environ, env, clear=True):
        with (v3["server"](server, docs, work / "state") as address, v3["client"](address) as api):
            launch["prepare"](address)

            def propose(name, message):
                api("ask", "accepted", id=name, message=message, **args)
                turn = v3["until_complete"](api, name, THREAD)["chat"][-1]
                assert turn["phase"] == "done", turn
                return turn["suggestions"][0], [p["kind"] for p in turn["progress"]]

            card, progress = propose("card", f"/card {DECK}/{LEMMA}\n各項\n=>\nすべての項")
            assert progress == ["edit_ready"]
            current = (folder / LEMMA).read_bytes()
            assert "各項" in current.decode()
            api("apply_project_edit", "saved", edit=card["edit"], **save)
            assert next((folder / ".history").glob("*/" + LEMMA)).read_bytes() == current
            draft, progress = propose("book", f"/cards-yu {DECK}")
            assert progress == ["cards_converting", "cards_ready"] and not target.exists()
            assert "すべての項" in draft["source"]
            saved = api("save_migration", "saved", folder="", map=draft["map"], source=draft["source"], **save)
            assert target.read_text() == draft["source"]
            edit = dict(path=DECK + "/structure.yu", revision=saved["revision"],
                        replacements=[dict(before="最初に", after="はじめに")])
            api("apply_project_edit", "saved", edit=edit, **save)
        with (v3["server"](server, docs, work / "state") as address, v3["client"](address) as api):
            launch["prepare"](address)
            assert target.read_text() == draft["source"].replace("最初に", "はじめに")
            assert "最初に" in (folder / PROSE).read_text()
            assert "すべての項" in (folder / LEMMA).read_text()
            assert api("sync", "snapshot", file=THREAD)["chat"][-1]["suggestions"] == [draft]
            exported_card(api, args["project"], DECK, "はじめに", "すべての項")
    assert all(p.read_bytes() == data for p, data in before.items())
    print("Bundled demo tools: card edit, backup, manuscript proposal, reviewed save, edit and restart passed")


def many_cards(server):
    """Multiple manuscripts can reuse IDs. Include CRLF, BOM, Lean and pagination."""
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        docs = base / "docs"
        original = base / "original"
        counts = [52, 23, 67]
        full = {}
        for series, count in enumerate(counts):
            deck = original / f"writing/series-{series}/harness"
            folder = deck / "cards/prop"
            folder.mkdir(parents=True)
            (deck / "harness.toml").write_text('language = "ja"\n')
            ids = [f"step-{i}" for i in range(count)]
            order = "sections:\n- title: Work\n  items:\n"
            for i, cid in enumerate(ids):
                order += f"  - {cid}\n"
                deps = "" if not i else ids[i - 1]
                source = (
                    f"---\nid: {cid}\nkind: lemma\ntitle: Test {series}/{i}\nstatus: lean\n"
                    f"lean: [Section.step{i}]\nrequires: [{deps}]\noriginal: {{line: {i+1}}}\n---\n"
                    f"## Statement\nFact {series}/{i}.\n## Proof\nBy induction.\n"
                )
                if series == 1:
                    source = "\ufeff" + source.replace("\n", "\r\n")
                f = folder / f"{cid}.md"
                f.write_bytes(source.encode())
                full[f.relative_to(original)] = source
            (deck / "structure.yaml").write_text(order)
        root = docs / "study"
        docs.mkdir()
        subprocess.run([server, "--copy-cards", original, root], check=True)
        args = dict(file=THREAD, project=PROJECT)
        editions = {}
        with (v3["server"](server, docs, base / "state", desktop={}) as addr, v3["client"](addr) as api):
            api("bind_project", "thread", previous="", **args)

            def query(kind, **params):
                return api("project_cards", "cards", **args, query=dict(kind=kind, **params))["page"]

            decks = query("decks")["decks"]
            assert len(decks) == len(counts)
            for deck, count in zip(decks, counts):
                rows = []
                while True:
                    index = query("index", deck=deck, offset=len(rows))
                    rows.extend(index["rows"])
                    if index["next"] is None:
                        break
                    assert index["next"] == len(rows)
                assert [r["id"] for r in rows] == [f"step-{i}" for i in range(count)]
                for row in rows:
                    p = row["path"]
                    original_doc = query("read", path=p)
                    updated = original_doc["body"].replace("\r\n", "\n").replace("induction", "iteration")
                    edit = query("preview", path=p, revision=original_doc["revision"], body=updated)["edit"]
                    assert edit["card"]["status"] == "drafted"
                    api("apply_project_edit", "saved", file=THREAD, workspace=PROJECT, edit=edit)
                request = f"series{count}"
                api("ask", "accepted", id=request, message=f"/cards-yu {deck}", **args)
                turn = v3["until_complete"](api, request, THREAD)["chat"][-1]
                assert turn["phase"] == "done" and turn["progress"][-1] == dict(
                    kind="cards_ready", cards=count, printed=count, formulas=0, literal=0, pending=0)
                draft, = turn["suggestions"]
                record = draft["map"]["project"]["card_manuscript"]
                assert record["printed"] == count and len(record["parts"]) == 2 * count
                assert {r["id"]: (r["status"], r["lean"]) for r in record["cards"]} == {
                    f"step-{i}": ("drafted", [f"Section.step{i}"]) for i in range(count)}
                assert draft["source"].count("By iteration.") == count
                api("save_migration", "saved", file=THREAD, workspace=PROJECT, folder="",
                    source=draft["source"], map=draft["map"])
                editions[deck] = draft["source"].encode()
        with (v3["server"](server, docs, base / "state", desktop={}) as addr, v3["client"](addr) as api):
            for deck, encoded in editions.items():
                path = f"{deck}/structure.yu"
                assert query("index", deck=deck)["manuscript"] == dict(
                    path=path, revision=hashlib.sha256(encoded).hexdigest())
                assert (root / path).read_bytes() == encoded
                assert not (original / path).exists()
            for p, text in full.items():
                result = query("read", path=p.as_posix())
                expected = text.replace("status: lean", "status: drafted").replace("induction", "iteration")
                assert (original / p).read_bytes() == text.encode()
                assert (root / p).read_bytes() == expected.encode()
                assert result["header"] + result["body"] == expected
        print(f"Round trip of {len(full)} synthetic cards across {len(counts)} independent manuscripts passed")


def exported_card(api, project, deck, *expected):
    """Exercise the actual Writing export requests on the saved file."""
    if not os.environ.get("FUZUKUE_YUMARK_CANVAS") or not os.environ.get("YUMARK_FONTS"):
        return
    path = f"{project}/{deck}/structure.yu"
    state = api("sync", "snapshot", file=path)
    v3["export"](api, path, state["known"], "pdf")
    tex = v3["export"](api, path, state["known"], "tex")
    assert tex.endswith("\\end{document}\n")
    assert "境界の場合" not in tex and "隠す注記" not in tex
    for part in expected:
        assert part in tex, part
    print("Reopened and exported the saved manuscript to PDF and TeX")
    return tex


def manuscript(server):
    """Both the coordinator and the local command require a reviewed new edition."""
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        docs = base / "documents"
        fake = project["fixture"](base, docs)
        root = docs / "study"
        folder = fixture(root)
        (folder / "macros.tex").write_text("\\newcommand{\\cardA}{a_n}\n")
        (folder / "preamble.tex").write_text("\\documentclass{jsarticle}\n")
        (folder / PROSE).write_text((folder / PROSE).read_text() + "例は $\\cardA = 1/n$。\n")
        before = {p: p.read_bytes() for p in folder.rglob("*") if p.is_file()}
        args = dict(file=THREAD, project=PROJECT)
        save = dict(file=THREAD, workspace=PROJECT)
        target = folder / "structure.yu"

        with (v3["server"](server, docs, base / "state", desktop={}, codex=fake) as addr,
              v3["client"](addr) as api):
            api("bind_project", "thread", previous="", **args)

            def ask(name, message):
                api("ask", "accepted", id=name, message=message, **args)
                turn = v3["until_complete"](api, name, THREAD)["chat"][-1]
                assert turn["phase"] == "done", turn["phase"]
                return turn

            for i, cmd in enumerate(("/cards-yu ..", "/cards-yu ../wrong", "/cards-yu .\nignored")):
                assert not ask(f"baddeck{i}", cmd).get("suggestions")
            direct = ask("localcards", "/cards-yu")
            assert direct["progress"] == [dict(kind="cards_converting"), dict(
                kind="cards_ready", cards=3, printed=3, formulas=1, literal=0, pending=0)]
            assert "新規保存" in direct["reply"]
            via_tool = ask("toolcards", "Assemble a card manuscript")
            (proposal,) = via_tool["suggestions"]
            assert proposal == direct["suggestions"][0]
            assert not target.exists()
            assert proposal["kind"] == "migration" and proposal["folder"] == ""
            draft, mapping = proposal["source"], proposal["map"]
            assert mapping["draft"]["path"] == DECK + "/structure.yu"
            assert draft.index("各項") < draft.index("最初に") < draft.index("仮定")
            assert "境界の場合" not in draft and "境界の場合" not in str(mapping)
            info = mapping["project"]
            assert info["entry"] == DECK + "/structure.yaml"
            assert len(info["inputs"]) == 7
            record = info["card_manuscript"]
            assert record["printed"] == 3 and record["edition"] == 1
            assert record["cards"][0]["proof_position"] == 4
            assert [s["id"] for s in record["parts"]] == ["step", "base", "example", "step"]
            for s in record["parts"]:
                original = before[root / s["path"]]
                raw = original[s["start"]:s["end"]].decode()
                assert raw.strip() and s["excerpt"] == " ".join(raw.split())
                assert s["item_start"] < s["item_end"] and s["tex_start"] < s["tex_end"]
                block = draft.encode()[s["yu_start"]:s["yu_end"]].decode()
                assert raw.split("。")[0] in block
                assert s["line"] == original[:s["start"]].count(b"\n") + 1

            def latest():
                page = api("project_cards", "cards", **args, query=dict(kind="index", deck=DECK))["page"]
                return page.get("manuscript")

            assert latest() is None
            first = dict(save, source=draft, map=mapping, folder="")
            for rel in ("structure.yaml", "harness.toml", "macros.tex", "preamble.tex", PROSE, LEMMA):
                p = folder / rel
                p.write_bytes(before[p] + b"\n")
                api("save_migration", "error", **first)
                p.write_bytes(before[p])
                assert not target.exists()
            for tamper in (dict(printed=2), dict(edition=3), dict(parts=[])):
                changed = {**mapping, "project": {**info, "card_manuscript": {**record, **tamper}}}
                api("save_migration", "error", **{**first, "map": changed})
            api("save_migration", "error", **{**first, "source": draft + "extra"})
            assert not list(folder.glob("structure*.yu*"))
            saved = api("save_migration", "saved", **first)
            api("save_migration", "error", **first)
            assert target.read_text() == draft
            assert json.loads((folder / "structure.yu.map.json").read_bytes()) == mapping
            assert "境界の場合" not in (folder / "structure.yu.tex.snapshot").read_text()
            edit = dict(path=mapping["draft"]["path"], revision=saved["revision"],
                        replacements=[dict(before="最初に", after="はじめに")])
            api("apply_project_edit", "saved", edit=edit, **save)
            api("apply_project_edit", "error", edit=edit, **save)
            assert target.read_text() == draft.replace("最初に", "はじめに")
            assert latest() == dict(path=DECK + "/structure.yu",
                                    revision=hashlib.sha256(target.read_bytes()).hexdigest())
            assert all(p.read_bytes() == data for p, data in before.items())

        with (v3["server"](server, docs, base / "state", desktop={}, codex=fake) as addr,
              v3["client"](addr) as api):
            assert api("sync", "snapshot", file=THREAD)["chat"][-1]["suggestions"] == [proposal]
            exported_card(api, PROJECT, DECK, "はじめに", "列と極限", "仮定から")
            fresh = ask("fresh", f"/cards-yu {PROJECT} :: {DECK}")["suggestions"][0]
            assert fresh["map"]["draft"]["path"] == DECK + "/structure-2.yu"
            assert fresh["map"]["project"]["card_manuscript"]["edition"] == 2
            api("save_migration", "saved", source=fresh["source"], map=fresh["map"], folder="", **save)
            assert (folder / "structure-2.yu").read_text() == draft
            assert latest()["path"] == DECK + "/structure-2.yu"
            orphan = folder / "structure-10.yu"
            orphan.write_text("no matching map")
            assert latest()["path"] == DECK + "/structure-2.yu"
            orphan_map = folder / "structure-10.yu.map.json"
            orphan_map.write_text(json.dumps(fresh["map"]))
            assert latest() is None
            orphan_map.unlink()
            orphan.unlink()
            assert target.read_text() == draft.replace("最初に", "はじめに")
            extra = "writing/other/harness"
            other = fixture(root, extra)
            choices = ask("choose", "/cards-yu")
            assert not choices.get("suggestions") and f"/cards-yu {PROJECT} :: {DECK}" in choices["reply"]

            # The first part supplies a heading label. A later pageref to an
            # unnumbered point shortens the normalized TeX before a theorem
            # and an appendix tag. Both the kinds and all ranges must survive.
            (other / "structure.yaml").write_text(
                "sections:\n- title: 出発点\n  items: [example, base, {card: step, proof: appendix}]\n")
            note = (other / PROSE).read_text().replace("最初に例を挙げる。", r"""\label{sec:first}
最初に例を挙げる。stepの証明 (2) と \eqref{eq:sum} を見る。
\[x+y=z \label{eq:sum}\]
\[z=2\tag{P}\label{eq:orig}\]
\phantomsection\label{app:point}次の式。
\begin{align}
 f(x)&=\bigl[x\bigr]\label{eq:lin}\\
 g(x)&=x^2\label{eq:sq}
\end{align}
\eqref{eq:lin} と \eqref{eq:sq} を比較する。
## Notes
隠す注記。""")
            (other / PROSE).write_text(note)
            (other / LEMMA).write_text(PAPER.replace("仮定から従う。", r"""(1) 仮定 \ref{sec:first} から従う。$f(1)$。
(2) (1) と \pageref{app:point} ページより。
\[x=1 \label{eq:app}\]"""))
            (other / BASE).write_text((other / BASE).read_text().replace(
                "上界を持つ列。", r"上界を持つ列。\pageref{app:point} と \eqref{eq:orig} と \eqref{eq:app}。"))
            labelled = ask("labels", f"/cards-yu {PROJECT} :: {extra}")["suggestions"][0]
            text = labelled["source"]
            mapped = labelled["map"]
            assert "隠す注記" not in text and "隠す注記" not in str(mapped)
            parts = mapped["project"]["card_manuscript"]["parts"]
            assert [s["part"] for s in parts] == ["body", "Statement", "Statement", "Proof"]
            blocks = [text.encode()[s["yu_start"]:s["yu_end"]].decode() for s in parts]
            assert all(a["yu_end"] <= b["yu_start"] for a, b in zip(parts, parts[1:]))
            assert "の証明のStep 2" in blocks[0]
            assert all(r'\tag("' + tag + '")' in blocks[0] for tag in ["1.1", "P"])
            assert 'my definition = newtheorem("定義", "theorem", "section")' in text
            assert r'\anchor_page("app:point")' in blocks[1] and r"\definition(" in blocks[1]
            assert 'newtheorem("補題", "theorem", "section")' in text
            assert r"\lemma(" in blocks[2]
            assert r'\tag("A.1")' in blocks[3]
            assert all(r"\textit[Step " + str(i) + ".]" in blocks[3] for i in (1, 2))
            assert "Step 1 と" in blocks[3] and "$ f(1) $" in blocks[3]
            api("save_migration", "saved", source=text, map=mapped, folder="", **save)
            assert (other / "structure.yu").read_text() == text
            assert r"\align" in text
            tex = exported_card(api, PROJECT, extra, r"\begin{align}", r"\bigl[", r"\bigr]",
                                r"\appendix", r"\tag{A.1}", r"\eqref{", r"\textit{Step 2.}")
            if tex is not None:
                # The sibling map restores the author's key. A page anchor
                # has one destination and two callers in different cards.
                assert tex.count(r"\label{app:point}") == 1
                assert tex.count(r"\pageref{app:point}") == 2
                assert "point-app:point" not in tex
            assert (other / PROSE).read_text() == note
            assert all(p.read_bytes() == data for p, data in before.items())
            print("Card manuscript via MCP and chat, progress, stale inputs, save, edit, restart and new edition passed")

            # One missing target can be cited repeatedly across different
            # cards. Show only the distinct count in the progress journal.
            pending = "writing/pending/harness"
            incomplete = fixture(root, pending)
            (incomplete / "preamble.tex").write_text("\\documentclass{jsarticle}\n")
            for name, extra_text in (
                (PROSE, r"式 \eqref{eq:later} と \ref{sec:later}。"),
                (BASE, r"続きは \pageref{sec:later} ページ。"),
            ):
                path = incomplete / name
                path.write_text(path.read_text() + "\n" + extra_text + "\n")
            turn = ask("pending", f"/cards-yu {PROJECT} :: {pending}")
            ready = turn["progress"][-1]
            assert ready["kind"] == "cards_ready" and ready["unresolved"] == 2, ready
            assert "キーが 2 件" in turn["reply"]
            assert "sec:later" not in json.dumps(turn["progress"])
            (draft,) = turn["suggestions"]
            mapping = draft["map"]
            assert mapping["unresolved_references"] == ["eq:later", "sec:later"]
            assert draft["source"].count(r"\missing(") == 3
            assert not (incomplete / "structure.yu").exists()
            api("save_migration", "saved", source=draft["source"], map=mapping, folder="", **save)
            assert (incomplete / "structure.yu").read_text() == draft["source"]
            exported_card(api, PROJECT, pending, r"\eqref{eq:later}", r"\ref{sec:later}",
                          r"\pageref{sec:later}")
            print("Unresolved targets in card manuscripts survive review, save and re-export")


def exercise(server):
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        docs = base / "documents"
        fake = project["fixture"](base, docs)
        root = docs / "study"
        folder = fixture(root)
        copy = fixture(root, "writing/other/harness")
        copy_cards(server, base, root)
        launcher(server, base, root)
        path = f"{DECK}/{LEMMA}"
        before = {p: p.read_bytes() for p in root.rglob("*") if p.is_file()}
        args = dict(file=THREAD, project=PROJECT)
        with (v3["server"](server, docs, base / "state", desktop={}, codex=fake) as addr,
              v3["client"](addr) as api):
            api("bind_project", "thread", previous="", **args)

            def query(kind, expect="cards", **params):
                return api("project_cards", expect, **args, query=dict(kind=kind, **params)).get("page")

            def apply(edit, result="error"):
                return api("apply_project_edit", result, file=THREAD, workspace=PROJECT, edit=edit)

            api("project_cards", "error", file=THREAD, project="原稿", query=dict(kind="decks"))
            assert query("decks")["decks"] == [DECK, "writing/other/harness"]
            query("index", "error", deck="../other")
            query("read", "error", path=f"{DECK}/source-snapshot/notes.tex")
            rows = query("index", deck=DECK)["rows"]
            assert [r["id"] for r in rows] == ["step", "base", "example"]
            assert rows[0]["proof_position"] == 4 and rows[0]["explained_by"] == ["example"]
            assert not any(r["warnings"] for r in rows)
            original = query("read", path=path)
            assert original["header"] + original["body"] == PAPER
            revised = original["body"].replace("各項", "すべての項")
            revision = original["revision"]
            query("preview", "error", path=path, revision="old", body=revised)
            query("preview", "error", path=path, revision=revision, body="")
            offer = query("preview", path=path, revision=revision, body=revised)
            assert sorted(offer["lines"]) == [5, 13], offer
            edit = offer["edit"]
            assert edit["card"]["status"] == "drafted" and edit["card"]["fact_changed"]
            assert len(edit["replacements"]) == 2
            assert not (folder / ".history").exists()
            assert (folder / LEMMA).read_text() == PAPER
            apply(dict(edit, replacements=edit["replacements"][:1]))
            apply(dict(edit, card=None))
            apply(dict(edit, replacements=[dict(before="step\nkind", after="bad\nkind")]))
            apply(dict(edit, replacements=[dict(before="verified", after="lean")]))
            changed = folder / LEMMA
            changed.write_bytes((PAPER + "changed").encode())
            apply(edit)
            assert changed.read_text().endswith("changed")
            changed.write_bytes(PAPER.encode())
            structure = folder / "structure.yaml"
            structure.write_text(ORDER.replace("step, proof: later", "missing, proof: later"))
            apply(edit)
            structure.write_bytes(ORDER.encode())
            outside = base / "elsewhere"
            outside.mkdir()
            (folder / ".history").symlink_to(outside, target_is_directory=True)
            apply(edit)
            assert not list(outside.iterdir())
            (folder / ".history").unlink()
            def ask(name, message):
                api("ask", "accepted", id=name, message=message, **args)
                turn = v3["until_complete"](api, name, THREAD)["chat"][-1]
                assert turn["phase"] == "done", turn
                return turn

            assert f"/cards {PROJECT} :: {DECK}" in ask("decks", "/cards")["reply"]
            assert f"/card {PROJECT} :: {path}" in ask("order", f"/cards {PROJECT} :: {DECK}")["reply"]
            assert "verified" in ask("one", f"/card {path}")["reply"]
            for index, message in enumerate((
                f"/card {path}\nverified\n=>\nlean",
                f"/card {path}\n。\n=>\n!",
                "/card ../outside.md\nA\n=>\nB",
                f"/card {path}\n各項\n=>\nすべての項\n=>\n再修正",
            )):
                assert not ask(f"invalid{index}", message).get("suggestions")
            direct = ask("direct", f"/card {path}\n各項\n=>\nすべての項")
            assert "drafted" in direct["reply"]
            assert direct["progress"] == [{"kind": "edit_ready", "changes": 2}]
            assert direct["suggestions"][0]["edit"]["card"] == edit["card"]
            api("ask", "accepted", id="cards", message="Check a writing card", **args)
            turn = v3["until_complete"](api, "cards", THREAD)["chat"][-1]
            assert turn["phase"] == "done", turn
            (suggestion,) = turn["suggestions"]
            assert suggestion["edit"]["card"] == edit["card"]
            assert turn["progress"] == [{"kind": "edit_ready", "changes": 2}], turn["progress"]
            assert all(p.read_bytes() == data for p, data in before.items())
            saved = apply(suggestion["edit"], "saved")
            apply(edit)
            assert changed.read_text() == PAPER.replace("各項", "すべての項").replace("verified", "drafted")
            assert (copy / LEMMA).read_text() == PAPER
            backups = list((folder / ".history").glob("*/" + LEMMA))
            assert len(backups) == 1 and backups[0].read_bytes() == PAPER.encode()
            assert all(p == changed or p.read_bytes() == data for p, data in before.items())
        with (v3["server"](server, docs, base / "state", desktop={}, codex=fake) as addr,
              v3["client"](addr) as api):
            assert query("read", path=path)["revision"] == saved["revision"]
            assert query("index", deck=DECK)["rows"][2]["warnings"] == ["STALE step"]
            turn = api("sync", "snapshot", file=THREAD)["chat"][-1]
            assert turn["suggestions"][0] == suggestion
            print("Card ordering, review, status reset, stale prose, history, isolation and restart passed")


if __name__ == "__main__":
    if sys.argv[1:2] in (["--app"], ["--kit"]):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            root = base / "original"
            fixture(root)
            fixture(root, "writing/other/harness")
            (root / ".git").mkdir()
            if sys.argv[1] == "--kit":
                kit = Path(sys.argv[2]).resolve()
                launcher_kit(kit, base, root)
                packaged_edits(kit, base, root)
            else:
                launcher(None, base, root, Path(sys.argv[2]))
    else:
        manuscript(sys.argv[1])
        exercise(sys.argv[1])
        many_cards(sys.argv[1])
