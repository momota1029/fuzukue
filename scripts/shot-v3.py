"""Run GPUI, the offline v3 service, and desktop editor on a private X server."""

import base64
import ctypes as C
import os
import runpy
import subprocess as sp
import sys
import tempfile
import time
from contextlib import nullcontext
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
helpers = runpy.run_path(str(ROOT / "scripts/test-v3.py"))
PAPER = "観察ノート.yu"
SLIDES = "曲線.yu"
OUT = Path(sys.argv[1]).resolve()
OUT.mkdir(parents=True, exist_ok=True)
x = C.CDLL("libX11.so.6")
xt = C.CDLL("libXtst.so.6")
x.XOpenDisplay.restype = C.c_void_p
display = C.c_void_p(x.XOpenDisplay(None))
assert display.value


def move(a, b):
    xt.XTestFakeMotionEvent(display, -1, a, b, 0)
    x.XFlush(display)
    time.sleep(0.12)


def mouse(pressed):
    xt.XTestFakeButtonEvent(display, 1, int(pressed), 0)
    x.XFlush(display)
    time.sleep(0.12)


def click(a, b):
    move(a, b)
    mouse(True)
    mouse(False)


def key(*keys, delay=0.18):
    codes = [x.XKeysymToKeycode(display, x.XStringToKeysym(k.encode())) for k in keys]
    for code in codes:
        xt.XTestFakeKeyEvent(display, code, 1, 0)
    for code in reversed(codes):
        xt.XTestFakeKeyEvent(display, code, 0, 0)
    x.XFlush(display)
    time.sleep(delay)


def paste(text):
    sp.run(["xsel", "-ib"], input=text.encode(), check=True)
    key("Control_L", "v")


def shot(name):
    time.sleep(0.38)
    assert client.poll() is None
    sp.run(["import", "-window", "root", str(OUT / (name + ".png"))], check=True)


def wait(fn, why):
    until = time.monotonic() + 10
    while not fn():
        assert client.poll() is None
        assert time.monotonic() < until, why
        time.sleep(0.15)


def exercise(api, directory):
    def current():
        return api("sync", "snapshot", file=PAPER, app_id="studio")

    before = (directory / "papers" / PAPER).read_text()
    time.sleep(5)
    shot("desk")
    move(530, 840)
    shot("hover")
    sp.run(
        [
            "compare",
            "-metric",
            "AE",
            str(OUT / "desk.png"),
            str(OUT / "hover.png"),
            "null:",
        ],
        stderr=sp.PIPE,
        check=True,
    )
    # Ctrl+L must work even before a paper or code editor has focus.
    key("Control_L", "l", delay=0.8)
    shot("shortcut")
    key("Escape", delay=0.7)
    # Shut off only the paper. The source in the remaining pane must still
    # save, and switching back to two panes must preserve the undo history.
    click(870, 64)
    time.sleep(1.2)
    shot("code-only")
    click(398, 265)
    key("Control_L", "a")
    updated = before.replace("成田てみ", "筆者")
    paste(updated)
    wait(lambda: current()["source"] == updated, "source-only save")
    click(870, 64)
    time.sleep(1.3)
    shot("both")
    key("Control_L", "z")
    wait(lambda: current()["source"] == before, "shared undo across panes")
    time.sleep(0.7)
    click(912, 63)
    time.sleep(0.85)
    # Two clients edit one paper, before the local typing debounce fires.
    click(912, 63)
    time.sleep(0.6)

    def other_edit(local, remote):
        revision = current()["known"]["source"]
        click(388, 364)
        key("Control_L", "a")
        sp.run(["xsel", "-ib"], input=local.encode(), check=True)
        key("Control_L", "v", delay=0.06)
        api("save", "saved", file=PAPER, base=revision, source=remote)

    a = before.replace("半分", "中央")
    b = before.replace("成田てみ", "成田てみ・共著")
    merged = a.replace("成田てみ", "成田てみ・共著")
    other_edit(a, b)
    wait(lambda: current()["source"] == merged, "concurrent merge")
    time.sleep(1.3)
    other_edit(merged.replace("中央", "縦"), merged.replace("中央", "横"))
    time.sleep(2.8)
    shot("conflict")
    click(302, 253)
    time.sleep(1.8)
    shot("resolution")
    wait(
        lambda: current()["source"] == merged.replace("中央", "縦"),
        "conflict resolution",
    )
    api("save", "saved", file=PAPER, base=current()["known"]["source"], source=before)
    time.sleep(2)
    click(912, 63)
    time.sleep(0.7)
    # Two visible rows of the same paragraph share one line in the source.
    click(489, 685)
    key("Down")
    paste("仮組")
    wait(lambda: "仮組" in current()["source"], "move to next visual row")
    written = current()["source"]
    assert "記録" in written and written.index("記録") < written.index(
        "仮組"
    ) < written.index("十回目の厚さ"), written
    shot("down")
    key("Control_L", "z")
    wait(lambda: current()["source"] == before, "undo after visual movement")
    time.sleep(0.6)
    click(515, 446)
    paste("実験")
    wait(lambda: "実験" in current()["source"], "paper typing")
    shot("edited")
    key("Control_L", "z")
    wait(lambda: current()["source"] == before, "undo paper typing")
    time.sleep(0.7)
    click(1156, 842)
    shot("notes")
    click(1160, 158)
    paste("図の位置と本文の折り返しを確認する。")
    time.sleep(0.7)
    click(1100, 371)
    wait(
        lambda: current()["app"] == ["図の位置と本文の折り返しを確認する。", "1"],
        "notebook",
    )
    shot("notebook")
    # Save to the disposable client home, then cancel an overwrite.
    export = directory / "確認用.pdf"
    click(964, 63)
    time.sleep(0.8)
    shot("save-dialog")
    key("Control_L", "a")
    paste(str(export.with_suffix("")))
    key("Return")
    wait(export.exists, "save via the GPUI chooser")
    assert export.read_bytes().startswith(b"%PDF-")
    time.sleep(0.8)
    export.write_bytes(b"keep")
    click(964, 63)
    time.sleep(0.8)
    key("Control_L", "a")
    paste(str(export))
    key("Return", delay=0.8)
    shot("overwrite")
    key("Escape", delay=0.85)
    assert export.read_bytes() == b"keep"
    click(1033, 103)
    # Focus expands the editor column into a chat. No mode selection.
    click(1082, 840)
    move(530, 840)
    time.sleep(0.4)
    click(421, 838)
    shot("writing")
    material = directory / "資料.txt"
    material.write_text("端末から読んだ文章。")
    click(287, 851)
    time.sleep(0.85)
    shot("open-dialog")
    key("Control_L", "a")
    paste(str(material))
    key("Return", delay=0.9)
    shot("opened")
    assert not current()["chat"]
    click(1137, 703)
    sp.run(["xsel", "-ib"], input="資料の抜粋".encode(), check=True)
    click(389, 852)
    shot("clip")
    assert current()["chat"] == []
    click(1137, 703)
    click(510, 852)
    time.sleep(0.55)
    shot("policy")
    click(399, 786)
    paste("「校正待ち」を「確認待ち」に置換")
    shot("prompt")
    click(1001, 800)
    wait(
        lambda: any(t["phase"] == "proposed" for t in current()["chat"]),
        "missing proposal",
    )
    time.sleep(1.2)
    shot("chat")
    click(641, 270)
    time.sleep(0.7)
    shot("review")
    click(926, 110)
    wait(
        lambda: len(list((directory / "local/enabled").glob("*.yu"))) == 1,
        "app installation",
    )
    time.sleep(1.4)
    click(1156, 840)
    shot("approved")

    # Separate cross-device conversation without any manuscript context.
    def dialogue():
        return api("sync", "snapshot", file=":dialogue")["chat"]

    click(26, 842)
    time.sleep(0.95)
    click(415, 796)
    paste("**折り目** と $x^2$\n\n" + chr(96) * 3 + "yu\nsay 42\n" + chr(96) * 3)
    click(1003, 799)
    wait(lambda: len(dialogue()) == 1, "chat history")
    time.sleep(1.2)
    assert len(current()["chat"]) == 1
    shot("markdown")
    move(282, 123)
    mouse(True)
    move(399, 198)
    move(829, 289)
    mouse(False)
    key("Control_L", "c")
    shot("selection")
    copied = sp.check_output(["xsel", "-ob"], timeout=5).decode()
    assert "say 42" in copied and "こんにちは" in copied, repr(copied)
    click(975, 168)
    assert sp.check_output(["xsel", "-ob"], timeout=5).decode().strip() == "say 42"
    click(418, 795)
    paste("読書記録アプリを作って")
    key("Control_L", "Return")
    wait(lambda: any(t["phase"] == "proposed" for t in dialogue()), "global proposal")
    time.sleep(1.1)
    shot("dialogue")
    click(193, 67)
    wait(lambda: len(api("list", "files")["threads"]) == 2, "new thread")
    time.sleep(1.0)
    thread = api("list", "files")["threads"][0]["key"]

    def turns():
        return api("sync", "snapshot", file=thread)["chat"]

    click(423, 792)
    paste("予定を整理\n15:00 面談\n9:00 読書")
    key("Control_L", "Return")
    wait(lambda: turns() and turns()[0]["phase"] == "done", "schedule thread")
    reply = turns()[0]["reply"]
    assert reply.index("9:00") < reply.index("15:00"), reply
    time.sleep(1.1)
    shot("threads")
    click(415, 790)
    paste("未送信の下書き")
    click(106, 193)
    time.sleep(1.15)
    shot("other")
    click(106, 149)
    time.sleep(1.15)
    shot("draft")
    click(430, 63)
    time.sleep(0.6)
    key("Control_L", "a")
    paste("予定の相談")
    click(962, 64)
    wait(lambda: api("list", "files")["threads"][0]["title"] == "予定の相談", "rename")
    time.sleep(0.7)
    shot("renamed")
    assert len(dialogue()) == 2 and len(turns()) == 1
    wait(
        lambda: len(list((directory / "local/peers").glob("*/memory/*.json"))) >= 2,
        "conversation replica",
    )
    click(1238, 20)
    click(490, 271)
    paste("折り目")
    key("Return")
    time.sleep(0.5)
    shot("memory")
    assert current()["source"] == before
    click(1238, 20)

    for x_coord, app in [(129, "book"), (164, "research"), (96, "reading")]:
        click(x_coord, 842)
        time.sleep(1.1)
        shot(app)
    click(1117, 842)
    time.sleep(0.4)
    click(1185, 235)
    time.sleep(1.3)
    shot("materials")
    click(1140, 663)
    time.sleep(0.9)
    shot("pinned")
    click(1108, 795)
    wait(
        lambda: any(t["document_edit"] for t in current()["chat"]), "document proposal"
    )
    assert current()["source"] == before and "1 件" in current()["chat"][-1]["reply"]
    time.sleep(1.15)
    click(1080, 842)
    shot("document-proposal")
    click(1112, 219)
    time.sleep(0.8)
    shot("diff")
    click(942, 111)
    wait(lambda: "読解ノート" in current()["source"], "document edit")
    time.sleep(1.2)
    shot("generated")
    key("Control_L", "z")
    wait(lambda: current()["source"] == before, "undo reviewed proposal")

    click(60, 840)
    time.sleep(0.9)
    click(76, 152)
    time.sleep(2)
    shot("slides")

    def slide():
        return api("sync", "snapshot", file=SLIDES)["source"]

    original = slide()
    move(832, 285)
    mouse(True)
    move(781, 302)
    move(772, 310)
    time.sleep(0.8)
    shot("drag")
    assert slide() == original
    mouse(False)
    wait(lambda: slide() != original, "slide placement")
    time.sleep(1)
    shot("moved")
    key("Control_L", "z")
    wait(lambda: slide() == original, "undo placement")
    click(913, 63)
    time.sleep(0.5)
    shot("source")
    click(198, 842)
    shot("apps")
    click(83, 796)
    time.sleep(0.6)
    shot("market")
    assert current()["source"] == before == (directory / "papers" / PAPER).read_text()
    print(
        "v3 desktop: merge, paper, apps, shared dialogue, selection, materials, proposal, activation, generation, drag and undo passed"
    )


def exercise_servers(addr, second, source, target):
    # Two private loopback servers stand in for the Windows and WSL peers.
    settings = runpy.run_path(str(ROOT / "scripts/test-v3-models.py"))["settings"]
    before = source.read_bytes()
    initial = target.read_text()
    time.sleep(5)
    click(1237, 20)
    time.sleep(0.6)
    click(458, 121)
    time.sleep(0.8)
    click(978, 295)
    time.sleep(0.6)
    condition = "論文の推敲や表現の調整をするとき"
    paste(condition)
    click(887, 419)
    paste("example-editor")
    click(978, 827)
    wait(lambda: settings(addr)["models"]["rules"], "model preferences")
    assert settings(addr)["models"]["rules"] == [
        {"app": "", "condition": condition, "model": "example-editor"}
    ]
    assert not settings(second)["models"]["rules"]
    shot("models")
    click(1237, 20)
    time.sleep(1)
    click(152, 65)
    time.sleep(0.75)
    shot("servers")
    click(378, 229)
    time.sleep(1)
    shot("roots")
    click(380, 297)
    time.sleep(0.8)
    click(546, 194)
    time.sleep(0.9)
    click(551, 194)
    time.sleep(0.6)
    shot("directory")
    click(1045, 602)
    time.sleep(3.5)
    shot("editing")
    click(489, 685)
    paste("別の原稿")
    wait(lambda: "別の原稿" in target.read_text(), "second server save")
    assert source.read_bytes() == before
    time.sleep(0.9)
    shot("remote-edit")
    key("Control_L", "z")
    wait(lambda: target.read_text() == initial, "second server undo")
    assert source.read_bytes() == before
    time.sleep(0.9)

    # Export the second server's saved revision onto the first. The client
    # filesystem appears as an extra location only for PDF and TeX.
    for x, ext in [(965, "pdf"), (1013, "tex"), (830, "yu")]:
        click(x, 65)
        time.sleep(0.85)
        offset = 0 if ext == "yu" else 36
        click(375, 192 + offset)
        time.sleep(0.85)
        click(366, 296 + offset)
        time.sleep(0.9)
        shot("save-" + ext)
        click(1035, 587)
        dest = source.parent / target.with_suffix("." + ext).name
        wait(dest.exists, "save to first server: " + ext)
        data = dest.read_bytes()
        if ext == "pdf":
            assert data.startswith(b"%PDF-")
        elif ext == "tex":
            assert b"\\begin{document}" in data
        else:
            assert data == initial.encode()
        assert source.read_bytes() == before and target.read_text() == initial
        time.sleep(1.1)
    print(
        "v3 desktop: settings isolation, server switching, nested editing, undo and cross-server PDF, TeX and manuscript saves passed"
    )


def check_templates(server, directory):
    root = directory / "templates"
    root.mkdir()
    with (
        helpers["server"](server, root, directory / "drafts") as addr,
        helpers["client"](addr) as api,
    ):
        for name in ("document.yu", "slides.yu"):
            src = (ROOT / "crates/fuzukue/src/v3" / name).read_text()
            ver = api("create", "saved", file=name, source=src)["revision"]
            assert api("view", "view", file=name, base=ver, page=0)["count"] == 1
            inputs = api("sync", "snapshot", file=name)["known"]["inputs"]
            for ext in ("pdf", "tex"):
                output = api(
                    "export", "export", file=name, base=ver, inputs=inputs, format=ext
                )
                data = base64.b64decode(output["bytes"], validate=True)
                if ext == "pdf":
                    assert data.startswith(b"%PDF-")
                else:
                    assert b"\\begin{document}" in data
    print("v3 templates: both templates render and export PDF and TeX")


with tempfile.TemporaryDirectory() as tmp:
    d = Path(tmp)
    multiple = os.environ.get("V3_SHOT_SERVERS") == "1"
    if not multiple:
        check_templates(os.environ["V3SERVER"], d)
    root = d / "papers"
    root.mkdir()
    yu = Path(os.environ["YULANG_DIR"])
    for name, example in [(PAPER, "yumark_structure"), (SLIDES, "yumark_slides")]:
        (root / name).write_bytes((yu / "examples" / example / "main.yu").read_bytes())
    peer = nullcontext()
    if multiple:
        other = d / "second"
        target = other / "数学" / "月までの距離.yu"
        target.parent.mkdir(parents=True)
        target.write_text(
            (root / PAPER).read_text().replace("成田てみ", "WSL サーバーの原稿")
        )
        peer = helpers["server"](os.environ["V3SERVER"], other, d / "other-home")
    with (
        peer as second,
        helpers["server"](os.environ["V3SERVER"], root, d / "home") as addr,
        helpers["client"](addr) as api,
    ):
        # Do not show the user's home folder or personal files in screenshots.
        home = d / "client"
        docs = home / "Documents"
        (home / ".config").mkdir(parents=True)
        (home / ".config/user-dirs.dirs").write_text(
            'XDG_DOCUMENTS_DIR="$HOME/Documents"\n'
        )
        (docs / "参考資料").mkdir(parents=True)
        (docs / "章ごとの原稿").mkdir()
        (docs / "読書メモ.txt").write_text("資料の覚え書き。")
        (docs / "参考文献.bib").write_text("")
        extras = ["--server", f"WSL={second[0]}:{second[1]}"] if second else []
        client = sp.Popen(
            [
                os.environ["V3CLIENT"],
                "--connect",
                f"{addr[0]}:{addr[1]}",
                *extras,
                "--profile",
                d / "local",
                "--file",
                PAPER,
            ],
            env={
                **os.environ,
                "HOME": str(home),
                "XDG_CONFIG_HOME": str(home / ".config"),
            },
        )
        try:
            if second:
                exercise_servers(addr, second, root / PAPER, target)
            else:
                exercise(api, d)
        finally:
            client.terminate()
            client.wait(timeout=5)
