#!/usr/bin/env python3
"""Check server drafts with two clients, demo chat and the real canvas.

Set FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS as for test-v3.py, then run
python3 scripts/test-v3-drafts.py /path/to/fuzukue-v3-server
"""

import argparse
import base64
import json
import os
import runpy
import tempfile
from pathlib import Path

folders = runpy.run_path(str(Path(__file__).with_name("test-v3-folders.py")))
v3 = folders["V3"]
client = folders["client"]
server = folders["server"]
ARTICLE = r"""use std::mark::format::*
use std::mark::typeset::*
use std::mark::article::*

write_article manuscript::get()

...

\title: Survey

Rising tides.
"""
SLIDE = v3["SLIDE"].replace("旧 表示", "改訂版")
IMAGES = ("図.png", "補足.png")
NOTES = ["図の番号を点検", "2"]
DECK = "研究/講義/発表.yu"


def create(a, b):
    paper = a("create_draft", "draft", slides=False, source=ARTICLE)["file"]
    slides = b("create_draft", "draft", slides=True, source=v3["SLIDE"])["file"]
    assert paper != slides
    listing = a("list", "files")
    assert not listing["files"] and set(listing["drafts"]) == {paper, slides}
    assert not b("browse", "entries", path="原稿")["entries"]
    for key in (paper, slides):
        assert key.startswith(":draft/")
        b("read_material", "error", path=key)
        b("check_destination", "error", path=key)
        b("write_file", "error", path=key, bytes=folders["encoded"](b"draft"))
    assert b("sync", "snapshot", file=paper)["source"] == ARTICLE
    start = a("sync", "snapshot", file=slides, app_id="studio")
    stale = start["known"]["source"]
    assert start["source"] == v3["SLIDE"] and not start["inputs"]
    b("save", "saved", file=slides, base=stale, source=SLIDE)
    a("save", "conflict", file=slides, base=stale, source="old text")
    a("name_draft", "conflict", file=slides, base=stale, destination=DECK)
    a(
        "state",
        "saved",
        file=slides,
        app_id="studio",
        base=start["known"]["app"],
        state=NOTES,
    )
    for name in IMAGES:
        image = a("import", "imported", file=slides, name=name, bytes=v3["PNG"])
        assert image["name"] == name
    b("image", "error", file=paper, name=IMAGES[0])
    b(
        "ask",
        "accepted",
        file=slides,
        id="one",
        scope={
            "app_id": "studio",
            "known": a("sync", "snapshot", file=slides, app_id="studio")["known"],
            "selected": [],
        },
        app=v3["APP"],
        message="「旧」を「新」に置換",
        attachments=[{"name": "reference.png", "data": v3["PNG"]}],
    )
    (turn,) = v3["until_complete"](a, "one", slides, "studio")["chat"]
    assert turn["phase"] == "proposed"
    state = a("sync", "snapshot", file=slides, app_id="studio")
    assert state["source"] == SLIDE and state["app"] == NOTES
    assert not b("sync", "snapshot", file=slides)["chat"]
    other = b("sync", "snapshot", file=slides, app_id="book")
    assert (
        other["source"] == state["source"] and not other["chat"] and not other["inbox"]
    )
    b("read_inbox", "error", file=slides, app_id="book", name="reference.png")
    b("proposal", "error", file=slides, app_id="book", id="one")
    b(
        "ask",
        "accepted",
        file=slides,
        id="one",
        message="別の対話",
        scope={"app_id": "book", "known": other["known"], "selected": []},
    )
    again = v3["until_complete"](a, "one", slides, "book")
    assert [t["message"] for t in again["chat"]] == ["別の対話"]
    assert not again["inbox"]
    assert not b("sync", "snapshot", file=paper, app_id="studio")["chat"]
    return paper, slides, state


def check_deck(call, key, state):
    assert (
        call("read_inbox", "material", file=key, name="reference.png", app_id="studio")[
            "bytes"
        ]
        == v3["PNG"]
    )
    assert call("sync", "snapshot", file=key, app_id="studio") == state
    proposal = call("proposal", "proposal", file=key, id="one", app_id="studio")
    assert proposal["source"] == "新 アプリ"
    for name in IMAGES:
        assert call("image", "image", file=key, name=name)["bytes"] == v3["PNG"]
    page = call("view", "view", file=key, base=state["known"]["source"], page=0)
    assert json.loads(page["info"])["slides"][0]["title"] == "見本"
    assert [-4, 42, 55, 240, 180, "図.png"] in json.loads(page["frame"]["view"])[
        "pages"
    ][0]
    tex = v3["export"](call, key, state["known"], "tex")
    assert "{beamer}" in tex and "{図.png}" in tex and "改訂版" in tex


def check_paper(call, key):
    current = call("sync", "snapshot", file=key, app_id="studio")
    assert current["source"] == ARTICLE and current["app"] == current["chat"] == []
    pdf = v3["export"](call, key, current["known"], "pdf")
    assert pdf.startswith(b"%PDF-")
    return current["known"]["source"]


def name_slide(a, b, folder, old, state):
    base = state["known"]["source"]

    def name(expect, destination):
        return a("name_draft", expect, file=old, base=base, destination=destination)

    for target in ("未登録/発表.yu", "発表.yu", "原稿/発表.pdf", "原稿/../発表.yu"):
        name("error", target)
    # Even a late collision must leave the entire draft intact and no partial copy.
    collision = folder / IMAGES[1]
    collision.write_bytes(b"existing")
    name("error", DECK)
    assert (
        list(folder.iterdir()) == [collision] and collision.read_bytes() == b"existing"
    )
    check_deck(b, old, state)
    collision.unlink()
    assert name("saved", DECK)["revision"] == base
    assert (folder / "発表.yu").read_bytes() == SLIDE.encode()
    for image in IMAGES:
        assert (folder / image).read_bytes() == base64.b64decode(v3["PNG"])
    check_deck(b, DECK, state)
    b("sync", "error", file=old)
    b("save", "error", file=old, base=base, source="late edit")
    b("proposal", "error", file=old, id="one")
    b("image", "error", file=old, name=IMAGES[0])
    b("name_draft", "error", file=old, base=base, destination="原稿/二重.yu")
    b("name_draft", "error", file=DECK, base=base, destination="原稿/二重.yu")


def upgrade(old, new):
    """The published preview stored every app's transcript under one file key."""
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp) / "papers"
        root.mkdir()
        home = Path(temp) / "history"
        with v3["server"](old, root, home) as addr, v3["client"](addr) as call:
            call("create", "saved", source=ARTICLE)
            start = call("sync", "snapshot", app_id="book")
            assert "previous" not in start
            call(
                "ask",
                "accepted",
                message="以前の相談",
                id="old",
                scope={"app_id": "book", "known": start["known"], "selected": []},
            )
            previous = v3["until_complete"](call, "old")
            assert (
                previous["chat"] == call("sync", "snapshot", app_id="reading")["chat"]
            )
        with v3["server"](new, root, home) as addr, v3["client"](addr) as call:
            for app in ["studio", "book", "reading", "research"]:
                current = call("sync", "snapshot", app_id=app)
                assert (
                    current["previous"] and not current["chat"] and not current["inbox"]
                )
            assert call("sync", "snapshot")["chat"] == previous["chat"]
            call(
                "ask",
                "accepted",
                message="新しい相談",
                id="new",
                scope={"app_id": "research", "known": current["known"], "selected": []},
            )
            new_chat = v3["until_complete"](call, "new", app_id="research")["chat"]
            assert len(new_chat) == 1
        with v3["server"](new, root, home) as addr, v3["client"](addr) as call:
            assert call("sync", "snapshot")["chat"] == previous["chat"]
            assert call("sync", "snapshot", app_id="research")["chat"] == new_chat
            assert not call("sync", "snapshot", app_id="studio")["chat"]
    print("v3 upgrade: unassigned conversations archived separately across restart")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    parser.add_argument("--previous-server", type=Path)
    args = parser.parse_args()
    binary = args.server.resolve(strict=True)
    if args.previous_server:
        upgrade(args.previous_server.resolve(strict=True), binary)
    for variable in ("FUZUKUE_YUMARK_CANVAS", "YUMARK_FONTS"):
        if not os.environ.get(variable):
            parser.error(f"set {variable}")
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        root = work / "documents"
        root.mkdir()
        folder = work / "papers" / "講義"
        folder.mkdir(parents=True)
        cmd = folders["launch"](binary, work, {"研究": "papers"})
        with server(cmd) as address, client(address) as a, client(address) as b:
            paper, slides, state = create(a, b)
            check_paper(b, paper)
            check_deck(a, slides, state)
            assert not list(folder.iterdir())
        with server(cmd) as address, client(address) as a, client(address) as b:
            assert set(a("list", "files")["drafts"]) == {paper, slides}
            check_deck(b, slides, state)
            name_slide(a, b, folder, slides, state)
            assert b("list", "files")["drafts"] == [paper]
            base = check_paper(b, paper)
            # Naming uses a new path, including when the bytes would be identical.
            (root / "既存.yu").write_bytes(ARTICLE.encode())
            a("name_draft", "error", file=paper, base=base, destination="原稿/既存.yu")
            assert b("sync", "snapshot", file=paper)["source"] == ARTICLE
            assert (root / "既存.yu").read_bytes() == ARTICLE.encode()
            saved = b(
                "name_draft", "saved", file=paper, base=base, destination="原稿/論文.yu"
            )
            assert saved["revision"] == base
            a("sync", "error", file=paper)
            check_paper(a, "論文.yu")
        with server(cmd) as address, client(address) as after:
            listing = after("list", "files")
            assert listing["drafts"] == [] and set(listing["files"]) == {
                "既存.yu",
                "論文.yu",
            }
            for old in (paper, slides):
                after("sync", "error", file=old)
            check_deck(after, DECK, state)
            check_paper(after, "論文.yu")
    print(
        "v3 drafts: two clients, naming conflicts, notes, proposals, images, layout and restart passed"
    )


if __name__ == "__main__":
    main()
