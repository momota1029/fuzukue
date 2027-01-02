#!/usr/bin/env python3
"""Exercise a local v3 server, two independent clients and a real Yumark canvas.

Run with FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS set:
    python3 scripts/test-v3.py /path/to/fuzukue-v3-server

Only the offline demo chat is used. The documents and server state are temporary.
"""

import argparse
import base64
import hashlib
import json
import os
import shutil
import socket
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path
from threading import Timer

APP = "旧 アプリ"
FILE = "原稿.yu"
MEMO = ["句読点の確認\n図の番号", "1"]
PNG = (
    "iVBORw0KGgoAAAANSUhEUgAAABAAAAAICAIAAAB/FOjAAAAAFElEQVQY02P8z0AaYCJR/agGogAA"
    "k1ABD9jine4AAAAASUVORK5CYII="
)
SLIDE = r"""use std::mark::format::*
use std::mark::slides::*

write_presentation manuscript::get()

...

\slide[見本]{
\place(x=42, y=55, width=240, height=180, wrap=false){\image("図.png")}

旧 表示
}
"""


@contextmanager
def server(executable, root, home, *, desktop=None, codex=None, development=False, agents=False):
    cmd = [
        executable,
        "--root",
        root,
        "--home",
        home,
        "--listen",
        "127.0.0.1:0",
        *(["--codex", codex] if codex else ["--agents" if agents else "--demo"]),
        *(["--development"] if development else []),
    ]
    env = os.environ.copy()
    if desktop is not None:
        cmd.append("--desktop")
        env["HOME"] = str(root.parent)
    with subprocess.Popen(
        cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, env=env
    ) as process:
        timer = Timer(15, process.kill)
        timer.start()
        try:
            line = process.stdout.readline().decode().strip()
            timer.cancel()
            assert line.startswith("LISTEN 127.0.0.1:"), line
            if desktop is not None:
                line, key = line.rsplit(" ", 1)
                assert len(key) == 32
                desktop[line.split()[1]] = key
            yield "127.0.0.1", int(line.rsplit(":", 1)[1])
        finally:
            timer.cancel()
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()


@contextmanager
def client(address):
    with (
        socket.create_connection(address, timeout=45) as sock,
        sock.makefile("rb") as stream,
    ):

        def call(op, expect, *, file=FILE, **args):
            request = {"op": op, **args}
            if op not in ("list", "office", "create_thread", "create_research", "create_development", "desktop_idle", "library", "bind_library"):
                request["file"] = file
            data = json.dumps(request, ensure_ascii=False).encode()
            sock.sendall(len(data).to_bytes(4, "big") + data)
            length = int.from_bytes(stream.read(4), "big")
            assert 0 < length <= 32 << 20, (op, length)
            reply = json.loads(stream.read(length))
            assert reply["result"] == expect, (op, expect, str(reply)[:300])
            if expect == "error":
                assert reply["message"], op
            return reply

        yield call


def check_files(root, a, b):
    assert a("list", "files") == {
        "result": "files",
        "files": [],
        "journal": True,
        "thread_settings": True,
        "thread_archive": True,
        "chat_permissions": False,
        "dialogue_commands": True,
        "app_skills": True,
        "drafts": [],
        "demo": True,
        "threads": [{"key": ":dialogue", "title": ""}],
    }
    for name in (
        "../other.yu",
        "a/b.yu",
        r"a\b.yu",
        ".hidden.yu",
        "NUL.yu",
        "book.txt",
    ):
        a("create", "error", file=name, source="invalid")
    assert not (root.parent / "other.yu").exists()
    created = a("create", "saved", source=SLIDE)["revision"]
    b("create", "error", source="duplicate")
    assert b("list", "files")["files"] == [FILE]
    first = b("sync", "snapshot")
    assert first["known"]["source"] == created
    assert first["source"] == SLIDE and first["app"] == first["chat"] == []
    assert first["inputs"] == {}
    known = first["known"]
    unchanged = b("sync", "snapshot", known=known)
    assert unchanged["known"] == known
    assert all(unchanged[field] is None for field in known)

    # Source and notebook have independent compare-and-swap tokens.
    text = SLIDE.replace("旧 表示", "旧 原稿")
    saved = a("save", "saved", base=created, source=text)["revision"]
    notes = b("state", "saved", base=known["app"], state=MEMO)["revision"]
    b("save", "conflict", base=created, source="stale")
    a("state", "conflict", base=known["app"], state=["stale"])
    a("save", "error", base=saved, source="x" * (4 * 1024 * 1024 + 1))
    b("state", "error", base=notes, state=[""] * 257)
    changed = a("sync", "snapshot", known=known)
    assert changed["source"] == text and changed["app"] == MEMO
    assert changed["known"] == {**known, "source": saved, "app": notes}
    assert changed["chat"] is None and changed["inputs"] is None
    assert (root / FILE).read_bytes() == text.encode()
    (root / "補足.txt").write_text("補足", encoding="utf-8")
    inputs = b("sync", "snapshot", known=changed["known"])
    assert inputs["inputs"] == {"補足.txt": "補足"}
    assert inputs["source"] is inputs["chat"] is inputs["app"] is None
    return saved, text


def check_images(a, b):
    for name, data in (("../図.png", PNG), ("図.jpg", PNG), ("図.png", "%%%")):
        a("import", "error", name=name, bytes=data)
    for name in ("図.png", "図-2.png"):
        assert a("import", "imported", name="図.png", bytes=PNG)["name"] == name
        assert b("image", "image", name=name)["bytes"] == PNG
    a("image", "error", name=FILE)
    b("image", "error", name="missing.png")


def until_complete(client, turn_id, file=FILE, app_id=""):
    deadline = time.monotonic() + 20
    while True:
        snapshot = client("sync", "snapshot", file=file, app_id=app_id)
        turn = snapshot["chat"][-1]
        assert turn["id"] == turn_id, turn
        if turn["phase"] not in ("planning", "running", "synthesizing"):
            return snapshot
        assert time.monotonic() < deadline, turn
        time.sleep(0.05)


def check_chat(a, b, base, text):
    message = "「旧」を「新」に置換"
    a("ask", "accepted", app=APP, message=message, id="replace-1")
    snapshot = until_complete(b, "replace-1")
    [turn] = snapshot["chat"]
    assert (
        turn["phase"] == "proposed"
        and turn["base"] == hashlib.sha256(APP.encode()).hexdigest()
    ), turn
    assert turn["message"] == message and turn["reply"]
    assert len(turn["tasks"]) == 2
    assert all(t["started"] and t["report"] for t in turn["tasks"])
    assert snapshot["source"] == text
    assert b("proposal", "proposal", id="replace-1")["source"] == "新 アプリ"
    assert snapshot["app"] == MEMO
    # An acknowledged ID survives an uncertain delivery, even after the edit.
    b("ask", "accepted", app=APP, message=message, id="replace-1")
    b("ask", "error", app=APP, message="別の依頼", id="replace-1")
    assert a("sync", "snapshot") == snapshot
    # A second, read-only turn retains the first turn and the document.
    b("ask", "accepted", message="文字数は？", id="count-2")
    latest = until_complete(a, "count-2")
    first, second = latest["chat"]
    assert first == turn and second["phase"] == "done" and second["reply"]
    assert latest["source"] == snapshot["source"] and latest["app"] == MEMO
    b("save", "saved", base=base, source=text.replace("旧", "新"))
    return a("sync", "snapshot")


def read_page(client, base, expected, *, previous=None, patch=False):
    page = client("view", "view", base=base, page=0, previous=previous)
    assert page["page"] == 0 and page["count"] == 1
    assert json.loads(page["info"])["slides"][0]["title"] == "見本"
    frame = page["frame"]
    assert frame["patch"] is patch
    [runs] = frame["selection"]
    assert expected in "".join(item[-1] for item in runs)
    return page["revision"], json.loads(frame["view"]), frame["paths"]


def splice(old, delta):
    start, end = delta["start"], delta["end"]
    assert 0 <= start <= end <= len(old)
    return old[:start] + delta["items"] + old[end:]


def export(client, file, known, fmt, expect="export"):
    reply = client(
        "export",
        expect,
        file=file,
        base=known["source"],
        inputs=known["inputs"],
        format=fmt,
    )
    if expect == "error":
        return reply["message"]
    data = base64.b64decode(reply["bytes"], validate=True)
    assert 0 < len(data) <= 20 << 20
    if fmt == "tex":
        return data.decode()
    if fmt == "zip":
        assert data.startswith(b"PK\x03\x04")
        return data
    assert data.startswith(b"%PDF-") and data.rstrip().endswith(b"%%EOF")
    return data


def check_journal(a, b):
    file = "研究ノート.yu"
    original = (Path(__file__).resolve().parents[1] / "crates/fuzukue/src/v3/notebook.yu").read_text(encoding="utf-8")
    original = original.replace("\n", "\r\n")
    a("create", "saved", file=file, source=original)

    def send(number, message, kind="research", enabled=True):
        known = a("sync", "snapshot", file=file, app_id=kind)["known"]
        scope = {"app_id": kind, "known": known, "selected": []}
        if enabled:
            scope["journal"] = True
        ident = f"entry-{number}"
        a("ask", "accepted", file=file, app=APP, message=message, id=ident, scope=scope)
        return until_complete(b, ident, file, kind)

    for snapshot in [
        send(1, "仮説　A", enabled=False),
        send(2, "仮説　A", kind="studio"),
        send(3, "こんにちは"),
    ]:
        assert snapshot["source"] == original and "journal" not in snapshot["chat"][-1]
    first = send(4, "仮説　厚さの誤差は二倍になる。")
    second = send(5, r"観察　x = 2 // $ \unknown() [x] {a} %")
    for old, new in [(original, first), (first["source"], second)]:
        turn = new["chat"][-1]
        assert turn["phase"] == "done" and turn["journal"]["revision"] == new["known"]["source"]
        assert turn["journal"]["offset"] == len(old.encode())
        assert new["source"].startswith(old) and new["source"].endswith("\r\n")
    assert "# 仮説" in first["source"] and "# 観察" in second["source"]
    assert "厚さの誤差" in second["source"] and r"\unknown" not in second["source"]
    assert "journal" not in send(6, "仮説　追記しない")["chat"][-1]
    export(b, file, second["known"], "pdf")
    a("save", "saved", file=file, source=first["source"], base=second["known"]["source"])
    assert b("sync", "snapshot", file=file)["source"] == first["source"]


def check_research(a, b):
    thread = a("create_research", "thread")["thread"]
    assert thread["research"] and "notebook" not in thread
    file = thread["key"]
    book = "observations.yu"
    text = "write_article manuscript::get()\n\n...\n\nHello"
    a("create", "saved", file=book, source=text)

    def ask(turn, notebook=""):
        a("ask", "accepted", file=file, id=turn, message="観察 A", notebook=notebook)
        return until_complete(b, turn, file)["chat"][-1]

    assert "journal" not in ask("without")
    a("set_notebook", "error", file=":dialogue", previous="", notebook=book)
    a("set_notebook", "error", file=file, previous="", notebook="missing.yu")
    assert (
        a("set_notebook", "thread", file=file, previous="", notebook=book)["thread"][
            "notebook"
        ]
        == book
    )
    b("ask", "error", file=file, message="stale", id="stale")
    assert ask("record", book)["journal"]["text"]
    assert b("sync", "snapshot", file=book)["source"].startswith(text + "\n")
    b("undo_record", "accepted", file=file, id="record")
    assert a("sync", "snapshot", file=book)["source"] == text
    assert ask("again", book)["journal"]["text"]
    s = b("sync", "snapshot", file=book)
    b(
        "save",
        "saved",
        file=book,
        base=s["known"]["source"],
        source=s["source"] + "changed",
    )
    a("undo_record", "error", file=file, id="again")
    a("set_notebook", "thread", file=file, previous=book, notebook="")
    assert "journal" not in ask("stopped")
    assert a("sync", "snapshot", file=book)["source"].endswith("changed")


def check_cached_pages(address):
    # A different client may save a new revision while a reader scrolls.
    # The next page must come from the accepted book, never a mix of both.
    file = "stream.yu"
    paper = SLIDE.split("\\slide")[0] + "\n\n".join(
        rf"\slide[Page {i}]{{Text {i} 本文}}" for i in range(1, 5)
    )
    with client(address) as a, client(address) as b:
        base = a("create", "saved", file=file, source=paper)["revision"]
        full = a("view", "view", file=file, base=base, page=0)
        assert full["cached"] and full["count"] == 4
        assert len(json.loads(full["info"])["slides"]) == 4
        req = dict(file=file, base=base, current=full["revision"])
        target = paper.encode().rindex("本文".encode())
        b("locate", "view_expired", offset=target, **req)
        hit = a("locate", "located", offset=target, **req)["site"]
        assert hit["page"] == 3 and hit["top"] < hit["bottom"], hit
        b("view", "view_expired", page=2, **req)
        for wrong in (dict(base="outdated"), dict(current=0), dict(file=FILE)):
            a("view", "view_expired", page=2, **(req | wrong))
            a("locate", "view_expired", offset=target, **(req | wrong))
        current = b("save", "saved", file=file, base=base,
                    source=paper.replace("Text", "Updated"))["revision"]
        a("view", "error", file=file, base=base, page=1)
        assert a("locate", "located", offset=target, **req)["site"] == hit
        for index in (3, 1, 2):
            page = a("view", "view", page=index, **req)
            assert page["cached"] and "info" not in page
            frame = page["frame"]
            view = json.loads(frame["view"])
            assert view["first"] == index and len(view["pages"]) == 1
            [runs] = frame["selection"]
            text = "".join(item[-1] for item in runs)
            assert "Text" in text and "Updated" not in text, text
        newer = a("view", "view", file=file, base=current, page=1)
        assert newer["info"] and newer["revision"] != full["revision"]
        a("view", "view_expired", page=0, **req)
        # A second checked reader joins the already built second edition.
        # Its own first page and every reader switch need complete outlines.
        same = b("view", "view", file=file, base=current, page=1)
        assert same["revision"] == newer["revision"] > 1
        assert same["frame"]["paths"] and same["info"] == newer["info"]
        shared = dict(file=file, base=current, current=same["revision"])
        for reader in (a, b):
            part = reader("view", "view", page=1, **shared)
            assert "info" not in part and part["frame"]["paths"]
            assert not part["frame"]["patch"]
        # Writing at A must leave the edition held by B available.
        changed = a("save", "saved", file=file, base=current, source=paper)["revision"]
        forked = a("view", "view", file=file, base=changed, page=2, previous=newer["revision"])
        assert forked["revision"] > newer["revision"] and not forked["frame"]["patch"]
        a("view", "view_expired", page=3, **shared)
        kept = b("view", "view", page=3, **shared)
        [runs] = kept["frame"]["selection"]
        assert "Updated" in "".join(item[-1] for item in runs)
        # A client without range support gets full metadata as before.
        assert a("view", "view", file=file, base=changed, page=2)["info"]
        # Prime a separate book with just one sheet. A switch of books
        # releases the last live composer before the next client connects.
        other = "reopen.yu"
        key = a("create", "saved", file=other, source=paper)["revision"]
        first = a("view", "view", file=other, base=key, page=2)
        a("view", "view", file=file, base=changed, page=2)

    # Only page 2 has been viewed on the latest connection. Reopen it,
    # then ask for an uncached page while another reader saves an edit.
    # The server restores the exact archived version, including glyphs.
    with client(address) as c, client(address) as d:
        file, changed = other, key
        saved = c("view", "view", file=file, base=changed, page=2)
        assert saved["revision"] > first["revision"]
        assert saved["frame"]["view"] == first["frame"]["view"]
        assert saved["info"] and saved["frame"]["paths"]
        assert not saved["frame"]["patch"]
        following = dict(file=file, base=changed, current=saved["revision"])
        offset = paper.encode().index(b"Text 3")
        assert c("locate", "located", offset=offset, **following)["site"]["page"] == 2
        replay = c("view", "view", page=2, **following)
        assert "info" not in replay and replay["frame"] == saved["frame"]
        d("save", "saved", file=file, base=changed, source=paper.replace("Text", "New"))
        assert c("locate", "located", offset=target, **following)["site"] == hit
        for n in (0, 1, 3):
            part = c("view", "view", page=n, **following)
            assert part["revision"] == saved["revision"] and "info" not in part
            [runs] = part["frame"]["selection"]
            assert "Text" in "".join(run[-1] for run in runs)


def check_exports(root, client):
    # Export a book directly on a fresh revision, without first viewing a page.
    file = "main.yu"
    paper = r"""use std::mark::format::*
use std::mark::typeset::*
use std::mark::article::*

write_article manuscript::get()

...

\title: Survey

\embed mod chapter
"""
    chapter = "emit manuscript::get()\n\n...\n\n測点 $x_1^2+1$ の記録。Spring tides.\n"
    client("create", "saved", file=file, source=paper)
    client("create", "saved", file="chapter.yu", source=chapter)
    known = client("sync", "snapshot", file=file)["known"]
    before = {path.name for path in root.iterdir()}
    export(client, file, known, "html", "error")
    pdf = export(client, file, known, "pdf")
    tex = export(client, file, known, "tex")
    assert r"\title{Survey}" in tex and "測点" in tex and "Spring tides" in tex
    assert "x_{1}^{2}" in tex and r"\end{document}" in tex
    if shutil.which("pdftotext"):
        text = subprocess.check_output(
            ["pdftotext", "-enc", "UTF-8", "-", "-"], input=pdf
        )
        assert "Springtides" in "".join(text.decode().split())

    # A new chapter invalidates both formats even with an identical root text.
    (root / "chapter.yu").write_text(
        chapter.replace("Spring", "Neap"), encoding="utf-8"
    )
    for fmt in ("pdf", "tex", "zip"):
        export(client, file, known, fmt, "error")
    updated = client("sync", "snapshot", file=file)["known"]
    assert updated["source"] == known["source"] and updated["inputs"] != known["inputs"]
    assert "Neap tides" in export(client, file, updated, "tex")
    assert export(client, file, updated, "pdf") != pdf

    # A failed build must not return the last successful book.
    broken = client("save", "saved", file=file, base=known["source"], source="my =")[
        "revision"
    ]
    export(client, file, updated, "tex", "error")
    for fmt in ("pdf", "tex", "zip"):
        export(client, file, {**updated, "source": broken}, fmt, "error")
    repaired = client(
        "save", "saved", file=file, base=broken, source=paper.replace("Survey", "Coast")
    )
    updated["source"] = repaired["revision"]
    export(client, file, updated, "pdf")
    assert r"\title{Coast}" in export(client, file, updated, "tex")
    assert before == {path.name for path in root.iterdir()}


def check_many_manuscripts(root, api):
    document = "book.yu"
    book = r"""use std::mark::format::*
use std::mark::typeset::*
use std::mark::article::*

write_article manuscript::get()

...

\title: A library

\embed mod opening
"""
    chapter = "emit manuscript::get()\n\n...\n\n"
    api("create", "saved", file=document, source=book)
    api("create", "saved", file="opening.yu", source=chapter + "First.\n\n\\embed mod detail\n")
    api("create", "saved", file="detail.yu", source=chapter + "Last.\n")
    for n in range(310):
        (root / f"paper{n}.yu").write_text(f"Unrelated {n}", encoding="utf-8")
    before = api("sync", "snapshot", file=document)
    assert set(before["inputs"]) == {"opening.yu", "detail.yu"}, before["inputs"].keys()
    known = before["known"]
    tex = export(api, document, known, "tex")
    assert "Last." in tex and "First." in tex
    (root / "paper309.yu").write_text("Different", encoding="utf-8")
    same = api("sync", "snapshot", file=document, known=known)
    assert same["known"] == known and same["inputs"] is None
    (root / "detail.yu").write_text(chapter + "Updated.\n", encoding="utf-8")
    export(api, document, known, "zip", "error")
    updated = api("sync", "snapshot", file=document, known=known)["known"]
    assert "Updated." in export(api, document, updated, "tex")


def check_session(address, root):
    with client(address) as a, client(address) as b:
        base, text = check_files(root, a, b)
        check_images(a, b)
        rev, full, paths = read_page(a, base, "旧")
        assert paths and [-4, 42, 55, 240, 180, "図.png"] in full["pages"][0]
        # A drag trial belongs only to the current view on this connection.
        placement = {"base": base, "page": 0, "panel": 0, "x": 220, "y": 160}
        b("place", "error", revision=rev, **placement)
        a("place", "error", revision=rev + 1, **placement)
        trial = a("place", "view", revision=rev, **placement)
        assert trial["revision"] == rev and not trial["frame"]["patch"]
        moved = json.loads(trial["frame"]["view"])["pages"][0]
        assert [-4, 220, 160, 240, 180, "図.png"] in moved
        assert b("sync", "snapshot")["source"] == text
        known = a("sync", "snapshot")["known"]
        # Only images used by the canonical pages are requested, not the
        # trial placement, unused files or stale data from a previous PDF.
        picture = root / "図.png"
        image = picture.read_bytes()
        (root / "図-2.png").write_bytes(b"unused")
        try:
            pdf = export(a, FILE, known, "pdf")
            assert b"/Image" in pdf
            picture.unlink()
            assert "画像" in export(a, FILE, known, "pdf", "error")
            picture.write_bytes(image[:20])
            assert "画像" in export(a, FILE, known, "pdf", "error")
        finally:
            picture.write_bytes(image)
            (root / "図-2.png").write_bytes(image)
        assert b"/Image" in export(a, FILE, known, "pdf")
        slides = export(a, FILE, known, "tex")
        assert "{beamer}" in slides and "{図.png}" in slides and "旧 原稿" in slides
        # Export (including a rejected one) must preserve the canvas patch base.
        latest = check_chat(a, b, base, text)
        current = latest["known"]["source"]
        assert current != base
        a("place", "error", revision=rev, **placement)
        b("view", "error", base=base, page=0)
        new_rev, delta, extra = read_page(a, current, "新", previous=rev, patch=True)
        assert new_rev > rev
        # A new transport has no baseline. Its complete page must agree with
        # the previous connection's patch, including the source map.
        with client(address) as fresh:
            _, view, all_paths = read_page(fresh, current, "新", previous=new_rev)
        assert view["first"] == delta["first"] == 0
        assert view["pages"][0] == splice(full["pages"][0], delta["pages"][0])
        assert view["map"]["entries"] == splice(
            full["map"]["entries"], delta["entries"]
        )
        assert 0 < len(extra) < len(all_paths)
        assert dict(extra).keys().isdisjoint(dict(paths))
        cached = {**dict(paths), **dict(extra)}
        assert all(cached[key] == glyph for key, glyph in all_paths)
        return latest


def check_restart(client, latest):
    first = latest["chat"][0]
    client("ask", "accepted", app=APP, message=first["message"], id=first["id"])
    assert client("sync", "snapshot") == latest
    assert client("image", "image", name="図.png")["bytes"] == PNG

    # Identical manuscripts still own distinct notebooks and chat histories.
    copy = "複製.yu"
    client("create", "saved", file=copy, source=latest["source"])
    blank = client("sync", "snapshot", file=copy)
    assert blank["app"] == blank["chat"] == []
    client("state", "saved", file=copy, base=blank["known"]["app"], state=["別紙", "0"])
    document = client("sync", "snapshot")
    assert document["app"] == MEMO and document["chat"] == latest["chat"]
    assert document["inputs"][copy] == document["source"]


def thread_index(client):
    return {t["key"]: t for t in client("list", "files")["threads"]}


def check_threads(address):
    with client(address) as a, client(address) as b:
        original = a("list", "files")["threads"]
        assert [t["key"] for t in original] == [":dialogue"]
        mail = a("create_thread", "thread")["thread"]["key"]
        plan = b("create_thread", "thread")["thread"]["key"]
        assert mail != plan and mail.startswith(":dialogue:")
        a("sync", "error", file=":dialogue:" + "0" * 32)
        a("ask", "error", file=":dialogue:unknown", app=None, id="m", message="bad")
        first = a("sync", "snapshot", file=mail)
        assert first["inputs"] == {} and first["chat"] == [] and first["source"] == ""
        pending = b("close_thread", "thread", file=mail, after_minutes=5)["thread"]
        a(
            "ask",
            "error",
            file=mail,
            app=APP,
            id="m",
            message="bad scope",
            scope={"app_id": "studio", "known": first["known"], "selected": []},
        )
        assert thread_index(b)[mail] == pending
        a(
            "ask",
            "accepted",
            file=mail,
            app=APP,
            id="m",
            message="メールの下書き\n青木様\n打合せの日程\n候補日は火曜日です。",
        )
        b(
            "ask",
            "accepted",
            file=plan,
            app=APP,
            id="m",
            message="「旧」を「予定」に置換",
        )
        mail_chat = until_complete(b, "m", mail)["chat"]
        assert "closed_at" not in thread_index(b)[mail]
        assert "未送信" in mail_chat[0]["reply"]
        assert until_complete(a, "m", plan)["chat"][0]["phase"] == "proposed"
        a("proposal", "error", file=mail, id="m")
        assert b("proposal", "proposal", file=plan, id="m")["source"] == "予定 アプリ"
        assert b("sync", "snapshot", file=":dialogue")["chat"] == []
        threads = a("list", "files")["threads"]
        assert threads[1]["title"] == "メールの下書き"
        times = {row["key"]: row["completed_at"] for row in threads if row["key"] in (mail, plan)}
        assert times[mail] > 0 and times[plan] > 0 and times[mail] != times[plan]
        assert all(not row.get("running") for row in threads)
        b(
            "rename_thread",
            "thread",
            file=plan,
            previous=threads[0]["title"],
            title="予定",
        )
        a(
            "rename_thread",
            "error",
            file=plan,
            previous=threads[0]["title"],
            title="別名",
        )
        a("rename_thread", "error", file=plan, previous="予定", title=" ")
        b("rename_thread", "error", file=FILE, previous="", title="原稿")
        a("save", "error", file=plan, base=first["known"]["source"], source="fake")
        opened = thread_index(a)
        assert list(opened) == [plan, mail, ":dialogue"]
        assert opened[plan] == {"key": plan, "title": "予定", "completed_at": times[plan]}
        a("close_thread", "error", file=FILE, after_minutes=5)
        a("archive_thread", "error", file=FILE, archived=True)
        closed = {}
        start_ms = time.time_ns() // 1_000_000
        for file, minutes in ((mail, 5), (plan, 30), (":dialogue", None)):
            thread = a("close_thread", "thread", file=file, after_minutes=minutes)["thread"]
            assert start_ms <= thread["closed_at"] <= time.time_ns() // 1_000_000 + len(closed), thread
            assert "archived" not in thread
            if minutes is None:
                assert "archive_at" not in thread
            else:
                assert thread["archive_at"] - thread["closed_at"] == minutes * 60_000
            closed[file] = thread
        assert thread_index(b) == closed
        archived = b("archive_thread", "thread", file=mail, archived=True)["thread"]
        assert archived["archived"] and archived["closed_at"] == closed[mail]["closed_at"]
        closed[mail] = archived
        return mail, plan, mail_chat, opened, closed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    args = parser.parse_args()
    for variable in ("FUZUKUE_YUMARK_CANVAS", "YUMARK_FONTS"):
        if not os.environ.get(variable):
            parser.error(f"set {variable}")
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp) / "documents"
        home = Path(temp) / "home"
        root.mkdir()
        with server(args.server, root, home) as address:
            latest = check_session(address, root)
            mail, plan, mail_chat, opened, closed = check_threads(address)
        with server(args.server, root, home) as address, client(address) as after:
            assert thread_index(after) == closed
            # Reopen the scheduled conversation before its deadline as well.
            for file in (plan, mail, ":dialogue"):
                restored = after("archive_thread", "thread", file=file, archived=False)
                assert restored["thread"] == opened[file]
            assert thread_index(after) == opened
            assert after("sync", "snapshot", file=mail)["chat"] == mail_chat
            assert (
                after("proposal", "proposal", file=plan, id="m")["source"]
                == "予定 アプリ"
            )
            check_restart(after, latest)
            check_exports(root, after)
            check_cached_pages(address)
            with client(address) as peer:
                check_journal(after, peer)
                check_research(after, peer)
            check_many_manuscripts(root, after)
            assert (root / FILE).read_bytes() == latest["source"].encode()
    print(
        "v3 server: two clients, CAS, imports, canvas patches, PDF/TeX, concurrent threads, demo chat, research journal and restart passed"
    )


if __name__ == "__main__":
    main()
