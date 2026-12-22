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
        with (v3["server"](server, docs, base / "state", desktop={}) as addr, v3["client"](addr) as api):
            for p, text in full.items():
                result = query("read", path=p.as_posix())
                expected = text.replace("status: lean", "status: drafted").replace("induction", "iteration")
                assert (original / p).read_bytes() == text.encode()
                assert (root / p).read_bytes() == expected.encode()
                assert result["header"] + result["body"] == expected
        print(f"Round trip of {len(full)} synthetic cards across {len(counts)} independent manuscripts passed")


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
                launcher_kit(Path(sys.argv[2]).resolve(), base, root)
            else:
                launcher(None, base, root, Path(sys.argv[2]))
    else:
        exercise(sys.argv[1])
        many_cards(sys.argv[1])
