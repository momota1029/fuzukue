#!/usr/bin/env python3
"""Exercise the v3 desktop permission protocol with disposable files and the offline demo."""

import argparse
import hashlib
import json
import runpy
import tempfile
from pathlib import Path


def suite(name):
    return runpy.run_path(str(Path(__file__).with_name(f"test-v3{name}.py")))


v3 = suite("")
project = suite("-project")
cards = suite("-cards")
complete = v3["until_complete"]


def migrate(call, root, key):
    thread = ":dialogue"
    study = root / "study"
    study.mkdir()
    tex = r"\documentclass{article}\begin{document}First $x^2$ and $\unknownLetter{y}$.\end{document}"
    (study / "paper.tex").write_text(tex)
    scope = dict(file=thread, project=project["PROJECT"])
    call("bind_project", "thread", previous="", **scope)
    command = "/tex paper.tex"

    def send(ident, mode, message=command, **extra):
        args = {"permission": mode} if mode else {}
        call("ask", "accepted", id=ident, message=message, **scope, **args, **extra)
        turn = complete(call, ident, thread)["chat"][-1]
        assert turn["phase"] == "done", turn
        assert turn["permission"] == (mode or "confirm")
        return turn

    for mode in ("auto", "allow_all"):
        call("ask", "error", id=mode, message=command, permission=mode, **scope)
        call("ask", "error", id=mode, message=command, permission=mode,
             desktop=dict(key="missing", peers=[]), **scope)
    target = study / "paper.yu"
    for mode in (None, "confirm", "plan", "accept_edits"):
        message = "/tex --review paper.tex" if mode == "accept_edits" else command
        turn = send("preview-" + str(mode), mode, message)
        assert not target.exists() and not list(study.glob("*.map.json")), turn
        if mode == "plan":
            assert not turn.get("suggestions")
        else:
            assert turn["suggestions"][0]["kind"] == "migration"
    # A bound project on a loopback server needs no desktop catalog.
    turn = send("direct", "accept_edits")
    assert "保存しました" in turn["reply"] and not turn.get("suggestions"), turn
    draft = target.read_text()
    assert "First" in draft and (study / "paper.tex").read_text() == tex
    mapping = json.loads((study / "paper.yu.map.json").read_bytes())
    assert mapping["draft"]["source"] == draft
    assert any(p.get("literal") for p in turn["progress"]), turn
    # Re-delivery must not overwrite a user's subsequent edits or repeat a save.
    changed = draft + "\n\n追記\n"
    target.write_text(changed)
    call("ask", "accepted", id="direct", message=command, permission="accept_edits", **scope)
    call("ask", "error", id="direct", message=command, permission="confirm", **scope)
    assert not (study / "paper-2.yu").exists()
    assert target.read_text() == changed
    # An explicit reimport can replace an edited draft, never a similarly
    # named document. Review pins all the old files, even after a restart.
    sidecar = study / "paper.yu.map.json"
    archive = study / "Fuzukue-backups"
    initial_map = sidecar.read_bytes()
    (study / "paper.tex").write_text(tex.replace("First", "Second"))
    call("preview_migration", "error", path="paper.tex", **scope)
    turn = send("review-replace", "accept_edits", "/tex --review --overwrite paper.tex")
    record = turn["suggestions"][0]
    assert record["previous"]["edited"] and "Second" in record["source"]
    assert not archive.exists() and target.read_text() == changed
    packet = dict(file=thread, workspace=scope["project"],
                  **{k: record[k] for k in ("folder", "source", "map", "previous")})
    call("save_migration", "error", **{**packet, "previous": dict(edited=True, files={"paper.tex": "bad"})})
    target.write_text(changed + "more")
    call("save_migration", "error", **packet)
    assert target.read_text() == changed + "more" and not archive.exists()
    target.write_text(changed)
    turn = send("reimport", "accept_edits", "/tex --overwrite paper.tex")
    assert "Fuzukue-backups" in turn["reply"] and not turn.get("suggestions"), turn
    assert "Second" in target.read_text() and "追記" not in target.read_text()
    assert json.loads(sidecar.read_bytes())["draft"]["source"] == target.read_text()
    old, = archive.iterdir()
    assert (old / target.name).read_text() == changed
    assert (old / sidecar.name).read_bytes() == initial_map
    call("save_migration", "error", **packet)
    assert list(archive.iterdir()) == [old]
    (study / "other.tex").write_text(tex)
    (study / "other.yu").write_text("handwritten")
    call("preview_migration", "error", path="other.tex", overwrite=True, **scope)
    (study / "other.yu.map.json").write_bytes(initial_map)
    call("preview_migration", "error", path="other.tex", overwrite=True, **scope)
    assert (study / "other.yu").read_text() == "handwritten"
    for mode in ("auto", "allow_all"):
        (study / (mode + ".tex")).write_text(tex)
        turn = send("write-" + mode, mode, "/tex " + mode + ".tex", desktop=dict(key=key, peers=[]))
        assert (study / (mode + ".yu")).is_file() and not turn.get("suggestions"), turn

    deck = cards["fixture"](study)
    lemma = deck / cards["LEMMA"]
    send("edit-card", "accept_edits", f"/card {cards['DECK']}/{cards['LEMMA']}\n各項\n=>\nすべての項")
    assert "すべての項" in lemma.read_text() and "status: drafted" in lemma.read_text()
    backup, = (deck / ".history").glob("*/" + cards["LEMMA"])
    assert backup.read_text() == cards["PAPER"]
    send("assemble", "accept_edits", "/cards-yu " + cards["DECK"])
    assert (deck / "structure.yu").exists() and (deck / "structure.yu.map.json").exists()
    return call("sync", "snapshot", file=thread)["chat"]


def edit(call, root):
    file = v3["FILE"]
    call("create", "saved", file=file, source="旧 原稿\n")
    for mode in ("plan", "confirm", "accept_edits"):
        known = call("sync", "snapshot", file=file, app_id="studio")["known"]
        scope = {"app_id": "studio", "known": known, "selected": []}
        call("ask", "accepted", app="アプリ", scope=scope, permission=mode,
             message="「旧」を「新」に置換", id="doc-" + mode)
        result = complete(call, "doc-" + mode, file, "studio")
        turn = result["chat"][-1]
        assert turn["phase"] == ("proposed" if mode == "confirm" else "done"), turn
        expected = "新 原稿\n" if mode == "accept_edits" else "旧 原稿\n"
        assert result["source"] == expected == (root / file).read_text(), turn

    # Only the initiating desktop can actually install a local change.
    # Record a receipt for the exact bytes, then ensure it cannot be replayed.
    thread = call("create_research", "thread")["thread"]["key"]
    guide = suite("-workspace")["guides"]("research")[0]["research"]
    call("ask", "accepted", id="skill", file=thread, permission="accept_edits",
         message="/skill 研究 追記 実行条件を記す。", skills={"research": guide})
    turn = complete(call, "skill", thread)["chat"][-1]
    assert turn["phase"] == "proposed" and "差分を確認" not in turn["reply"]
    updated = call("proposal", "skill_proposal", file=thread, id="skill")["source"]
    assert "実行条件を記す。" in updated
    ack = dict(file=thread, app_id="research", id="skill", action=False)
    call("applied_local", "error", revision="stale", **ack)
    digest = hashlib.sha256(updated.encode()).hexdigest()
    call("applied_local", "accepted", revision=digest, **ack)
    assert call("sync", "snapshot", file=thread)["chat"][-1]["phase"] == "done"
    call("applied_local", "error", revision=digest, **ack)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    binary = parser.parse_args().server.resolve(strict=True)
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder) / "papers"
        root.mkdir()
        state = Path(folder) / "state"
        keys = {}
        with v3["server"](binary, root, state, desktop=keys) as address, v3["client"](address) as call:
            assert call("list", "files")["chat_permissions"] is True
            turns = migrate(call, root, keys["%s:%s" % address])
            edit(call, root)
        with v3["server"](binary, root, state) as address, v3["client"](address) as call:
            assert call("sync", "snapshot", file=":dialogue")["chat"] == turns
            assert call("sync", "snapshot", app_id="studio")["source"] == "新 原稿\n"
    print("v3 permissions: modes, review overrides, partial TeX, cards, documents, skills and restart passed")


if __name__ == "__main__":
    main()
