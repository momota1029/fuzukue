#!/usr/bin/env python3
"""Round-trip one disposable workspace through the -4 and -5 v3 servers.

Set FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS as for test-v3.py, then run
python3 scripts/test-v3-compat.py /path/to/old-server /path/to/new-server

Both servers run offline in demo mode. Add --previous-apps pointing at
ce9f382640:crates/fuzukue/src/v3 to exercise the book adapter prototype
with the actual desk-v3 app VM. No desktop is required.
The legacy server should log two unknown draft operations before reconnect.
"""

import argparse
import json
import os
import runpy
import socket
import tempfile
from pathlib import Path

folders = runpy.run_path(str(Path(__file__).with_name("test-v3-folders.py")))
client = folders["client"]
v3 = folders["V3"]
server = v3["server"]
FILE = "測量記録.yu"
NAMED = "新しい原稿.yu"
PAPER = r"""use std::mark::format::*
use std::mark::typeset::*
use std::mark::article::*

write_article manuscript::get()

...

\title: Survey

測量記録。First tide.
"""
REVISED = PAPER.replace("First", "Second")
FINAL = PAPER.replace("First", "Third")
BOOK = ["入門", "海岸\n記録", "1", "", "下書き", "【C1】潮位", "1", "", "1:C1"]
EXTENDED = BOOK + ["句読点は「、。」", "潮位\n観測方法"]
TURN = "review"


def snapshot(call, file=FILE, app="book", **kwargs):
    return call("sync", "snapshot", file=file, app_id=app, **kwargs)


def notes(call, file, book, values, expect="saved"):
    return call(
        "state",
        expect,
        file=file,
        app_id="book",
        base=book["known"]["app"],
        state=values,
    )


def legacy_disconnect(address, **request):
    # -4 cannot deserialize a draft operation. It drops only this connection.
    data = json.dumps(request).encode()
    with socket.create_connection(address, timeout=5) as sock:
        sock.sendall(len(data).to_bytes(4, "big") + data)
        try:
            assert sock.recv(1) == b"", request["op"]
        except ConnectionResetError:
            pass


def check_saved(call, expected, title):
    actual = snapshot(call)
    assert actual == expected
    delta = snapshot(call, known=expected["known"])
    assert all(delta[key] is None for key in expected["known"])
    assert snapshot(call, app="studio")["app"] == v3["MEMO"]
    assert call("proposal", "proposal", file=FILE, id=TURN)["source"] == "新 アプリ"
    known = actual["known"]
    assert title in v3["export"](call, FILE, known, "tex")
    v3["export"](call, FILE, known, "pdf")


def round_trip(old, new, root, home):
    with server(old, root, home) as address, client(address) as call:
        assert "drafts" not in call("list", "files"), "expected -4 first"
        call("create", "saved", file=FILE, source=PAPER)
        blank = snapshot(call)
        notes(call, FILE, blank, BOOK)
        call(
            "state",
            "saved",
            file=FILE,
            app_id="studio",
            base=blank["known"]["app"],
            state=v3["MEMO"],
        )
        call(
            "ask",
            "accepted",
            file=FILE,
            app=v3["APP"],
            message="「旧」を「新」に置換",
            id=TURN,
        )
        v3["until_complete"](call, TURN, FILE)
        initial = snapshot(call)
        assert initial["source"] == PAPER and initial["app"] == BOOK
        check_saved(call, initial, "First tide")

    with server(new, root, home) as address, client(address) as call:
        listing = call("list", "files")
        assert listing["files"] == [FILE] and listing.get("drafts") == [], "expected -5"
        check_saved(call, initial, "First tide")
        base = initial["known"]["source"]
        call("save", "saved", file=FILE, base=base, source=REVISED)
        call("save", "conflict", file=FILE, base=base, source=PAPER)
        notes(call, FILE, initial, EXTENDED)
        notes(call, FILE, initial, BOOK, "conflict")

        # A named draft becomes a regular file readable by -4. A private one
        # stays outside the common folder while the legacy server runs.
        key = call("create_draft", "draft", slides=False, source=PAPER)["file"]
        draft = snapshot(call, key)
        notes(call, key, draft, BOOK)
        call(
            "name_draft",
            "saved",
            file=key,
            base=draft["known"]["source"],
            destination=f"原稿/{NAMED}",
        )
        private = call("create_draft", "draft", slides=False, source=FINAL)["file"]
        hidden = snapshot(call, private)
        assert call("list", "files")["drafts"] == [private]
        named = snapshot(call, NAMED)
        assert named["source"] == PAPER and named["app"] == BOOK and not named["chat"]
        revised = snapshot(call)
        assert revised["source"] == REVISED and revised["app"] == EXTENDED
        assert revised["chat"] == initial["chat"]

    with server(old, root, home) as address:
        with client(address) as call:
            assert set(call("list", "files")["files"]) == {FILE, NAMED}
            call("sync", "error", file=private)
            assert snapshot(call, NAMED) == named
            # Server storage treats all fields as strings. This does not
            # imply that the -4 book app can interpret the two new fields.
            check_saved(call, revised, "Second tide")
        legacy_disconnect(
            address, op="create_draft", slides=False, source="unsupported"
        )
        legacy_disconnect(
            address,
            op="name_draft",
            file=private,
            base=hidden["known"]["source"],
            destination="原稿/未対応.yu",
        )
        with client(address) as call:
            assert snapshot(call) == revised and snapshot(call, NAMED) == named
            notes(call, FILE, initial, BOOK, "conflict")
            call(
                "save",
                "saved",
                file=FILE,
                base=revised["known"]["source"],
                source=FINAL,
            )
            final = snapshot(call)
            assert final["source"] == FINAL and final["app"] == EXTENDED

    with server(new, root, home) as address, client(address) as call:
        listing = call("list", "files")
        assert set(listing["files"]) == {FILE, NAMED} and listing["drafts"] == [private]
        assert snapshot(call, private) == hidden
        call(
            "save", "conflict", file=FILE, base=revised["known"]["source"], source=PAPER
        )
        check_saved(call, final, "Third tide")
        assert snapshot(call, NAMED)["app"] == BOOK
        assert (root / FILE).read_bytes() == FINAL.encode()
        assert (root / NAMED).read_bytes() == PAPER.encode()

        # The old create operation is still valid, without a draft round trip.
        copy = "旧形式.yu"
        call("create", "saved", file=copy, source=PAPER)
        assert snapshot(call, copy)["app"] == []
        call("create", "error", file=copy, source="duplicate")
        assert (root / copy).read_bytes() == PAPER.encode()


def book_projection(executable, root, home, previous):
    """Prototype only. No unknown schema or arbitrary app may use this rule."""
    apps = runpy.run_path(str(Path(__file__).with_name("test-v3-apps.py")))
    engine = os.environ.get("FUZUKUE_YUMARK_APP", "yumark-app")
    past = (previous / "apps/book.yu").read_text(encoding="utf-8")
    present = (apps["APPS"] / "book.yu").read_text(encoding="utf-8")

    def edit_goal(base):
        # Only the old app sees the prefix. The server must use the digest
        # of the FULL record for both the read and the following write.
        record = base["app"]
        assert len(record) == 11
        with apps["open_app"](engine, past, record[:9]) as legacy:
            legacy.edit("goal", "講義で例を再現できる")
            assert len(legacy.state) == 9
            return legacy.state + record[9:]

    with (
        server(executable, root, home) as address,
        client(address) as earlier,
        client(address) as later,
    ):
        original = snapshot(earlier)
        assert original["app"] == EXTENDED
        # Only an invisible field changes. A prefix-only version would lose it.
        pending = edit_goal(original)
        with apps["open_app"](engine, present, snapshot(later)["app"]) as current:
            current.edit("depth", "一次関数は既習\n潮位の測り方を詳しく")
            notes(later, FILE, original, current.state)
        notes(earlier, FILE, original, pending, "conflict")
        refreshed = snapshot(earlier)
        assert refreshed["app"] == current.state
        notes(earlier, FILE, refreshed, edit_goal(refreshed))
        result = snapshot(later)
        assert result["app"] == [pending[0], *current.state[1:]]
        with apps["open_app"](engine, present, result["app"]) as restored:
            assert restored.value("goal") == pending[0]
            assert restored.value("cards-text") == BOOK[5]
            assert restored.value("style") == EXTENDED[9]
            assert restored.value("depth") == current.state[10]
    print(
        "prototype: 9-field book preserved the new fields and a concurrent depth edit"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old", type=Path)
    parser.add_argument("new", type=Path)
    parser.add_argument("--previous-apps", type=Path)
    args = parser.parse_args()
    for variable in ("FUZUKUE_YUMARK_CANVAS", "YUMARK_FONTS"):
        if not os.environ.get(variable):
            parser.error(f"set {variable}")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "documents"
        root.mkdir()
        old = args.old.resolve(strict=True)
        new = args.new.resolve(strict=True)
        home = Path(tmp) / "home"
        round_trip(old, new, root, home)
        if args.previous_apps:
            book_projection(new, root, home, args.previous_apps)
    print(
        "v3 -4 → -5 → -4 → -5 passed: saves, notes, proposals, exports, drafts and reconnect"
    )


if __name__ == "__main__":
    main()
