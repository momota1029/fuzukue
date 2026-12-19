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
    click(878, 28)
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
    click(302, 219)
    time.sleep(1.8)
    shot("resolution")
    wait(
        lambda: current()["source"] == merged.replace("中央", "縦"),
        "conflict resolution",
    )
    api("save", "saved", file=PAPER, base=current()["known"]["source"], source=before)
    time.sleep(2)
    click(878, 28)
    time.sleep(0.5)
    click(515, 415)
    paste("実験")
    wait(lambda: "実験" in current()["source"], "paper typing")
    shot("edited")
    key("Control_L", "z")
    wait(lambda: current()["source"] == before, "undo paper typing")
    time.sleep(0.7)
    click(1197, 840)
    shot("notes")
    click(1160, 158)
    paste("図の位置と本文の折り返しを確認する。")
    time.sleep(0.7)
    click(1100, 339)
    wait(
        lambda: current()["app"] == ["図の位置と本文の折り返しを確認する。", "1"],
        "notebook",
    )
    shot("notebook")
    click(1088, 840)
    move(530, 840)
    time.sleep(0.4)
    click(303, 766)
    click(484, 815)
    paste("「校正待ち」を「確認待ち」に置換")
    shot("prompt")
    click(994, 823)
    time.sleep(1.1)
    move(1068, 336)
    shot("chat")
    wait(lambda: current()["chat"][-1]["phase"] == "proposed", "missing proposal")
    click(1178, 252)
    time.sleep(0.7)
    shot("review")
    click(889, 77)
    wait(
        lambda: len(list((directory / "local/enabled").glob("*.yu"))) == 1,
        "app installation",
    )
    time.sleep(1.6)
    click(1195, 837)
    shot("approved")
    click(1097, 840)
    move(440, 845)
    time.sleep(0.35)
    click(247, 773)
    click(434, 826)
    paste("**折り目** と $x^2$\n\n" + chr(96) * 3 + "yu\nsay 42\n" + chr(96) * 3)
    click(1001, 827)
    time.sleep(1.2)
    wait(lambda: len(current()["chat"]) == 2, "chat history")
    click(1075, 315)
    shot("markdown")
    move(1099, 90)
    mouse(True)
    move(1192, 168)
    move(1326, 278)
    mouse(False)
    key("Control_L", "c")
    shot("selection")
    copied = sp.check_output(["xsel", "-ob"], timeout=5).decode()
    assert "say 42" in copied and "こんにちは" in copied, repr(copied)
    click(1288, 133)
    assert sp.check_output(["xsel", "-ob"], timeout=5).decode().strip() == "say 42"

    wait(
        lambda: len(list((directory / "local/peers").glob("*/memory/*.json"))) >= 2,
        "conversation replica",
    )
    click(1255, 840)
    click(1130, 129)
    paste("折り目")
    key("Return")
    time.sleep(0.5)
    shot("memory")
    assert current()["source"] == before
    click(1082, 841)
    click(93, 132)
    time.sleep(4.0)
    shot("slides")
    click(848, 24)
    time.sleep(2.4)
    shot("local")
    original = api("sync", "snapshot", file=SLIDES)["source"]
    move(832, 245)
    mouse(True)
    move(855, 267)
    move(863, 271)
    mouse(False)
    wait(
        lambda: api("sync", "snapshot", file=SLIDES)["source"] != original,
        "slide placement",
    )
    time.sleep(1)
    shot("moved")
    key("Control_L", "z")
    wait(
        lambda: api("sync", "snapshot", file=SLIDES)["source"] == original,
        "undo placement",
    )
    click(789, 29)
    time.sleep(0.5)
    shot("source")
    click(76, 839)
    shot("apps")
    click(83, 701)
    time.sleep(0.6)
    shot("market")
    assert current()["source"] == before == (directory / "papers" / PAPER).read_text()
    print(
        "v3 desktop: merging and conflict choice, paper typing and undo, notes, proposal, activation, Markdown selection and copy, slide movement and undo passed"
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
