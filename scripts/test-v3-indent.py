#!/usr/bin/env python3
"""Check indented Yumark documents with the bundled canvas over the v3 wire."""

import json
import runpy
import sys
import tempfile
import textwrap
from pathlib import Path


EXAMPLES = Path(__file__).resolve().parents[1] / "crates/fuzukue/tests/yumark"
ARTICLE = (EXAMPLES / "article.yu").read_text(encoding="utf-8")
SLIDES = (EXAMPLES / "slides.yu").read_text(encoding="utf-8")


def check_article(call, export, root):
    file = "論文.yu"
    state = call("sync", "snapshot", file=file)
    known = state["known"]
    assert state["source"] == ARTICLE
    full = call("view", "view", file=file, base=known["source"], page=0)
    for marker in ("奇数を", "$4 k", "以上で"):
        at = ARTICLE.encode().index(marker.encode())
        hit = call("locate", "located", file=file, base=known["source"],
                   current=full["revision"], offset=at)["site"]
        assert hit and hit["page"] == 0, (marker, hit)
    tex = export(call, file, known, "tex")
    assert "奇数の平方は奇数" in tex and "以上で" in tex
    assert r"\label{odd}" in tex and r"\ref{odd}" in tex
    export(call, file, known, "pdf")

    # An export sees the latest sibling map, even from the same preview
    # session. The keys do not change input tokens or page positions.
    sidecar = root / (file + ".map.json")
    mapping = {
        "format": "yumark-tex-map", "version": 1, "hash": "sha256",
        "draft": {"path": "papers/" + file, "source": ARTICLE, "revision": known["source"]},
        "items": [{"kind": "theorem", "label": "thm:odd-1", "target": "odd"}],
    }
    sidecar.write_text(json.dumps(mapping), encoding="utf-8")
    restored = tex.replace(r"\label{odd}", r"\label{thm:odd-1}").replace(r"\ref{odd}", r"\ref{thm:odd-1}")
    assert export(call, file, known, "tex") == restored
    assert call("sync", "snapshot", file=file)["known"]["inputs"] == known["inputs"]
    mapped_pdf = export(call, file, known, "pdf")
    assert mapped_pdf.startswith(b"%PDF-")

    # A missing inner body can end right at the outer dedent. The diagnostic
    # must address the original manuscript, and the same client can repair it.
    start = ARTICLE.index("\\proof:")
    bad = ARTICLE[:start] + "\\proof:\n    \\proof:\n外の段落。\n"
    base = call("save", "saved", file=file, base=known["source"], source=bad)["revision"]
    error = call("view", "error", file=file, base=base, page=0, previous=full["revision"])
    message, name, a, b, line = json.loads(error["message"])
    assert "本文" in message and name == "論文.yu", error
    assert a == b == bad.encode().index("外".encode()), error
    assert line == bad[:bad.index("外")].count("\n") + 1, error
    assert call("sync", "snapshot", file=file)["source"] == bad
    fixed = bad.replace("外の段落。", "        内の段落。\n\n外の段落。")
    base = call("save", "saved", file=file, base=base, source=fixed)["revision"]
    view = call("view", "view", file=file, base=base, page=0, previous=full["revision"])
    assert view["count"] == 1 and view["revision"] != full["revision"]
    assert call("sync", "snapshot", file=file)["source"] == fixed

    # A change of delimiters or physical indentation moves source ranges,
    # but the same proof must keep both its typesetting and its TeX.
    body, suffix = ARTICLE[start + len("\\proof:\n"):].split("\n\\my ", 1)
    braced = ARTICLE[:start] + "\\proof{" + textwrap.dedent(body).rstrip() + "}\n\n\\my " + suffix
    tabs = "\ufeff" + ARTICLE.replace("\n    ", "\n\t").replace("\n", "\r\n")
    marks = json.loads(full["frame"]["view"])["pages"]
    for equivalent in (braced, tabs):
        base = call("save", "saved", file=file, base=base, source=equivalent)["revision"]
        snapshot = call("sync", "snapshot", file=file)
        assert snapshot["source"] == equivalent
        view = call("view", "view", file=file, base=base, page=0)
        assert json.loads(view["frame"]["view"])["pages"] == marks
        assert export(call, file, snapshot["known"], "tex") == restored

    # Never follow a link to another map. Corruption or removal must not
    # turn the next export into an error or leak the previous key.
    current = snapshot["known"]
    if sys.platform != "win32":
        other = root.parent / "unrelated.json"
        sidecar.rename(other)
        sidecar.symlink_to(other)
        assert export(call, file, current, "tex") == tex
        sidecar.unlink()
    sidecar.write_text("{", encoding="utf-8")
    assert export(call, file, current, "tex") == tex
    sidecar.unlink()
    assert export(call, file, current, "tex") == tex


def check_slides(call):
    file = "発表.yu"
    base = call("sync", "snapshot", file=file)["known"]["source"]
    view = call("view", "view", file=file, base=base, page=0)
    first, last = json.loads(view["info"])["slides"]
    data = SLIDES.encode()
    assert view["count"] == 3
    assert first["insertions"] == [data.index(b"\\pause()"), data.index(b"}") + 1], first
    assert last["insertions"] == [len(data.rstrip())], last

    def update(source):
        nonlocal base
        base = call("save", "saved", file=file, base=base, source=source)["revision"]
        view = call("view", "view", file=file, base=base, page=0)
        return [slide.get("insertions", []) for slide in json.loads(view["info"])["slides"]]

    # An indented panel can be the last child of an indented slide.
    # Its text must keep its own source address during a trial drag.
    nested = SLIDES.replace("{本文}", ":\n        本文")
    data = nested.encode()
    text = data.index("本文".encode())
    assert update(nested) == [
        [data.index(b"\\pause()"), text + len("本文".encode())],
        [len(data.rstrip())],
    ]
    view = call("view", "view", file=file, base=base, page=1)
    trial = call("place", "view", file=file, base=base, page=1,
                 revision=view["revision"], panel=0, x=90, y=100)
    for page, x, y in [(view, 42, 55), (trial, 90, 100)]:
        entries = json.loads(page["frame"]["view"])["map"]["entries"]
        pos = next(e["placement"] for e in entries
                   if e["kind"] == "literal" and e["source"]["start"] == text)
        assert abs(pos["left"] - x) < .01 and abs(pos["top"] - y) < .01, pos
    assert call("sync", "snapshot", file=file)["source"] == nested

    # The first line of a braced slide can end in an inner colon. Switch
    # between the two forms without changing the rendered title or body.
    header = "use std::mark::print::*\n" + SLIDES[:SLIDES.index("\\slide")]
    title = "\\slide[区間 $[a,b)$]"
    braced = header + title + "{\\small:\n    本文\n}\n"
    indented = header + title + ":\n    \\small{本文}\n"
    close = braced.encode().rindex(b"}")
    assert update(braced) == [[close]]
    assert update(indented) == [[len(indented.rstrip().encode())]]
    assert update(braced) == [[close]]

    # The same source occurring twice must not advertise an editable site.
    repeated = header + "\\my d:\n    \\slide[同じ]:\n        本文\n\n\\d\n\n\\d\n"
    assert update(repeated) == [[], []]

    frames = r"""use std::mark::format::*
use std::mark::typeset::*
use std::mark::beamer::theme::*
use std::mark::slides::{*,pause}

beamer(manuscript::get())

...

\frame(section="序")[最初]:
    字下げしたテキスト

    \pause()

    \overlay(x=42, y=55, width=140, height=70, wrap=false){本文}

\frame[次]:
    ここから続く。
"""
    data = frames.encode()
    assert update(frames) == [
        [data.index(b"\\pause()"), data.rindex(b"}") + 1],
        [len(data.rstrip())],
    ]


if __name__ == "__main__":
    folders = runpy.run_path(str(Path(__file__).with_name("test-v3-folders.py")))
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        root = work / "documents"
        root.mkdir()
        (root / "論文.yu").write_bytes(ARTICLE.encode())
        (root / "発表.yu").write_bytes(SLIDES.encode())
        cmd = folders["launch"](Path(sys.argv[1]).resolve(strict=True), work, {})
        with folders["server"](cmd) as address, folders["client"](address) as call:
            check_article(call, folders["V3"]["export"], root)
            check_slides(call)
    print("v3: indented theorem, proof, local document, repair, export and slide steps")
