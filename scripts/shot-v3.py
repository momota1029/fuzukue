"""Run GPUI, the offline v3 service, and desktop editor on a private X server."""

import base64
import ctypes as C
import os
import runpy
import subprocess as sp
import sys
import tempfile
import time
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
    time.sleep(0.5)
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
    # Focus expands the editor column into a chat. No mode selection.
    click(1082, 840)
    move(530, 840)
    time.sleep(0.4)
    click(421, 788)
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
    check_templates(os.environ["V3SERVER"], d)
    root = d / "papers"
    root.mkdir()
    yu = Path(os.environ["YULANG_DIR"])
    for name, example in [(PAPER, "yumark_structure"), (SLIDES, "yumark_slides")]:
        (root / name).write_bytes((yu / "examples" / example / "main.yu").read_bytes())
    with (
        helpers["server"](os.environ["V3SERVER"], root, d / "home") as addr,
        helpers["client"](addr) as api,
    ):
        client = sp.Popen(
            [
                os.environ["V3CLIENT"],
                "--connect",
                f"{addr[0]}:{addr[1]}",
                "--profile",
                d / "local",
                "--file",
                PAPER,
            ]
        )
        try:
            exercise(api, d)
        finally:
            client.terminate()
            client.wait(timeout=5)
