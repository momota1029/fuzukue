"""Run GPUI, the offline v3 service, and desktop editor on a private X server."""

import base64
import ctypes as C
import hashlib
import json
import os
import runpy
import select
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile
import time
from contextlib import nullcontext
from http.server import ThreadingHTTPServer
from pathlib import Path
from threading import Thread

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
# On a heavily loaded Xvfb machine software rendering can span multiple
# input events. Scale the input cadence without changing the assertions.
PACE = max(1, min(10, int(os.environ.get("V3_SHOT_PACE", "1"))))


def move(a, b):
    xt.XTestFakeMotionEvent(display, -1, a, b, 0)
    x.XFlush(display)
    time.sleep(0.12 * PACE)


def mouse(pressed):
    xt.XTestFakeButtonEvent(display, 1, int(pressed), 0)
    x.XFlush(display)
    time.sleep(0.12 * PACE)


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
    time.sleep(delay * PACE)


def paste(text):
    sp.run(["xsel", "-ib"], input=text.encode(), check=True)
    key("Control_L", "v")


def shot(name, *, delay=0.38):
    time.sleep(delay * PACE)
    assert client.poll() is None
    sp.run(["import", "-window", "root", str(OUT / (name + ".png"))], check=True)


def wait(fn, why, timeout=10):
    until = time.monotonic() + timeout * PACE
    while not fn():
        assert client.poll() is None
        assert time.monotonic() < until, why
        time.sleep(0.15)


def team_fixture(directory, root):
    # Keep the scenario offline. Like the service, the worker can edit only
    # the disposable checkout. The scenario verifies the explicit apply step.
    agents = runpy.run_path(str(ROOT / "scripts/test-v3-agents.py"))
    fake = agents["fixture"](directory, root)
    fake.write_text(r"""#!/usr/bin/env python3
import json, sys
from pathlib import Path
args = sys.argv[1:]
if args == ["exec", "--help"]:
    print("--json --no-subagents --output-last-message")
    sys.exit()
if args[0] == "app-server":
    import time
    init = json.loads(sys.stdin.readline())
    print(json.dumps(dict(id=init["id"], result={})), flush=True)
    assert json.loads(sys.stdin.readline())["method"] == "initialized"
    request = json.loads(sys.stdin.readline())
    if request["method"] == "account/rateLimits/read":
        with Path(__file__).with_name("limit-checks").open("a") as log:
            print("checked", file=log)
        result = dict(ordinaryUsageAllowed=True, rateLimits=dict(
            primary=dict(usedPercent=48, resetsAt=int(time.time())+7200),
            secondary=dict(usedPercent=79, resetsAt=int(time.time())+10800)))
        print(json.dumps(dict(id=request["id"], result=result)), flush=True)
    sys.exit()
packet = json.loads(sys.stdin.read().splitlines()[-1])
if "read-only" in args:
    phase = packet["stage"]["phase"]
    data = json.loads(packet["input"]["message"])
    if phase == "survey":
        if data["files"]:
            result = dict(read=[], report="answer.py の現在値は 41。")
        else:
            result = dict(read=["answer.py"], report="")
    elif phase == "dispatch":
        message = data["request"]["message"]
        if data["git"]:
            result = dict(reply="計算を直して差分を確認します。", tasks=[
                dict(task="返り値を 42 に修正", choice=0, paths=["answer.py"])])
        elif "判断への回答" in message:
            result = dict(reply="指定された表記にそろえます。", tasks=[])
        else:
            question = "見出しの数字は全角にしますか？" if "見出し" in message else "本文の文体は常体でそろえますか？"
            result = dict(reply="[decision] " + question, tasks=[])
    elif phase == "consult":
        result = dict(to=0, question="期待値は 42 で合っていますか？")
    elif phase == "rework":
        result = dict(task="")
    else:
        assert phase == "respond"
        result = dict(reply="計算を 42 に修正し、差分を確認しました。" if "worker_reports" in data else "はい。仕様通り 42 です。")
    result = json.dumps(result)
else:
    assert "workspace-write" in args
    task = json.loads(packet["message"])["assignment"]
    if "返り値" in task:
        Path("answer.py").write_text("answer = 42\n")
    result = "対象箇所を確認しました。"
Path(args[args.index("--output-last-message") + 1]).write_text(result)
print(json.dumps(dict(type="turn.completed", usage=dict(input_tokens=24, output_tokens=8))))
""")
    return fake


def exercise_tex_batch(root, automatic=False, overwrite=False):
    sample = runpy.run_path(str(ROOT / "scripts/test-v3-project.py"))["TEX_MATH"]
    originals = {"main.tex": sample, "sub/main.tex": sample.replace("A lemma", "Another lemma")}
    (root / "sub").mkdir()
    for path, text in originals.items():
        (root / path).write_bytes(text.encode())
    click(647, 63)  # TeX import for the selected folder
    time.sleep(0.7)
    shot("tex-list")
    click(924, 145)  # select both
    click(966, 843)  # prepare
    time.sleep(1.5)
    shot("tex-drafts")
    if not automatic:
        click(1005, 195)
        time.sleep(0.75)
        shot("tex-review")
        assert not list(root.rglob("main.yu.map.json"))
        click(256, 114)  # back to the list
        time.sleep(0.8)
        click(977, 839)  # save both
    wait(lambda: len(list(root.rglob("main.yu.map.json"))) == 2, "two migration pairs")
    shot("tex-saved")
    seen = set()
    for path in root.rglob("main.yu.map.json"):
        mapping = json.loads(path.read_bytes())
        source = mapping["origin"]["path"]
        seen.add(source)
        assert (root / source).read_bytes() == originals[source].encode()
        assert mapping["draft"]["review"] == "pending"
        assert mapping["draft"]["path"] == source[:-4] + ".yu"
        draft = path.with_name("main.yu").read_text()
        assert mapping["draft"]["source"] == draft
        assert ("Another lemma" if source.startswith("sub/") else "A lemma") in draft
    assert seen == set(originals)
    if overwrite:
        target = root / "main.yu"
        edited = target.read_text() + "\n移行後に手元で追記した文。\n"
        target.write_text(edited)
        before = (root / "main.yu.map.json").read_bytes()
        tex = originals["main.tex"].replace("A lemma", "Updated theorem")
        (root / "main.tex").write_text(tex)
        click(1007, 63)
        click(647, 63)
        time.sleep(.7)
        click(337, 840)  # back up and overwrite
        click(924, 145)
        shot("tex-reimport")
        click(966, 843)
        wait(lambda: all(list(p.glob("Fuzukue-backups/*/main.yu")) and
                         (p / "main.yu").is_file() for p in (root, root / "sub")),
             "two sibling migrations backed up", timeout=30)
        shot("tex-overwritten")
        old, = root.glob("Fuzukue-backups/*/main.yu")
        assert old.read_text() == edited
        assert (old.parent / "main.yu.map.json").read_bytes() == before
        assert "Updated theorem" in target.read_text() and "追記" not in target.read_text()
        assert "Another lemma" in (root / "sub/main.yu").read_text()
        assert (root / "main.tex").read_text() == tex
        assert json.loads((root / "main.yu.map.json").read_bytes())["draft"]["source"] == target.read_text()
        print("v3 UI: two migrations replaced with the edited draft and map preserved")
    print("v3 UI: two independent drafts saved with the same input filename, automatic =", automatic)


def exercise_permission_defaults(directory, api):
    record = directory / "local/chat-permissions.json"
    time.sleep(2.2 * PACE)
    click(1238, 18)
    time.sleep(.8 * PACE)
    click(434, 183)
    shot("permission-choices", delay=1)
    click(481, 354)
    wait(lambda: record.exists() and json.loads(record.read_text()).get("default") == "allow_all",
         "global permission")
    shot("default-permission", delay=1)
    click(1010, 65)
    time.sleep(.6 * PACE)
    click(27, 842)
    time.sleep(1.5 * PACE)
    click(892, 776)
    shot("inherited", delay=1.2)
    choose_permission(directory, 688, "plan")
    previous = json.loads(record.read_text())
    count = len(api("list", "files")["threads"])
    click(222, 63)
    click(127, 102)
    wait(lambda: len(api("list", "files")["threads"]) > count, "new thread")
    time.sleep(1.5 * PACE)
    click(892, 776)
    shot("new-permission", delay=1.2)
    assert json.loads(record.read_text()) == previous
    key("Escape")
    click(140, 190)
    time.sleep(1.2 * PACE)
    click(876, 776)
    shot("permission-override", delay=1.2)
    click(727, 603)
    wait(lambda: json.loads(record.read_text()) == {"default": "allow_all"}, "reset override")
    shot("permission-reset")
    print("v3 UI: inherit, override, open a new thread, reset an existing thread")


def continuous_manuscript():
    prefix = """use std::mark::format::*
use std::mark::typeset::*
use std::mark::*
use std::mark::ams::theorem::*
use std::mark::js::*
use std::mark::print::*

jsarticle(margin=20, manuscript::get())

...

"""
    titles = ["写像と距離", "三角不等式", "有界な関数", "確率測度", "近似と極限",
              "連続な曲線", "関数の合成", "補足と展望"]
    pages = []
    for i, name in enumerate(titles, 1):
        head = f"# {name}\n\nここは第{i}ページの本文。紙面を続けて読む。\n\n"
        pages.append(head + "".join(
            f"この段落では、空間の二点を結ぶ経路を考える。距離は常に非負であり、"
            f"互いに異なる二点の距離がゼロになることはない。第{i}章の例{j}。\n\n"
            for j in range(1, 18)))
    return prefix + "\\newpage()\n\n".join(pages)


def locator_manuscript():
    prefix = continuous_manuscript().split("...", 1)[0] + "...\n\n"
    sections = [
        "# 距離空間\n\n二点の間の距離を考える。",
        "# 三角不等式\n\n$d(x,z) <= d(x,y) + d(y,z)$",
        "# 写像の合成\n\n連続写像の合成は連続である。",
        "# 確率測度\n\n有限集合上の一様分布を例にとる。",
        "# 近似と極限\n\n関数列の極限を考える。",
        "# 補足と展望\n\n可測集合の族を $mathcal(F)$ と書く。",
    ]
    return prefix + "\n\n\\newpage()\n\n".join(sections) + "\n"


def control_click(a, b):
    code = x.XKeysymToKeycode(display, x.XStringToKeysym(b"Control_L"))
    xt.XTestFakeKeyEvent(display, code, 1, 0)
    click(a, b)
    xt.XTestFakeKeyEvent(display, code, 0, 0)
    x.XFlush(display)


def exercise_locator(path):
    def read_region(box):
        return sp.check_output([
            "import", "-window", "root", "-crop", box, "-depth", "8", "rgb:-",
        ])

    def position():
        return read_region("42x18+743+55")

    def marked(name, previous):
        # The marker lasts two seconds regardless of the Xvfb input
        # cadence. Capture it as soon as the requested page is visible.
        def moved():
            return (bytes.fromhex("128365") * 3 in read_region("22x110+614+397")
                    and position() != previous)

        wait(moved, "source marker on a different page")
        shot(name, delay=0)
        return position()

    # First launch can still be drawing the window or typesetting the
    # document. Wait for dark title glyphs on white paper before clicking.
    def first_page():
        pixels = read_region("156x60+312+200")
        return min(pixels) < 75 and max(pixels) == 255

    wait(first_page, "first rendered heading", timeout=45)
    shot("locate-start")
    click(912, 64)
    time.sleep(.5 * PACE)
    shot("locate-source")
    first = position()
    key("Control_L", "End")
    shot("locate-end")
    key("Control_L", "s", delay=0)
    last = marked("locate-saved", first)
    control_click(368, 300)
    second = marked("locate-math", last)
    click(375, 539)
    shot("locate-plain")
    assert position() == second, "ordinary click scrolled the preview"
    key("End")
    paste("ここに追記。")
    wait(lambda: "ここに追記。" in path.read_text(), "save from source")
    fourth = marked("locate-auto", second)
    assert len({first, second, fourth, last}) == 4, "source jumps selected the same page"
    key("Control_L", "z")
    wait(lambda: "ここに追記。" not in path.read_text(), "undo on the same editor")
    control_click(382, 780)
    assert marked("locate-final", fourth) == last, "final math formula should be on the last page"
    click(870, 63)
    time.sleep(.4)
    shot("locate-hidden")
    control_click(362, 300)
    assert marked("locate-shown", last) == second, "clicking in code-only view must open the paper"
    click(1238, 20)
    shot("locate-settings")
    click(482, 235)
    click(1006, 64)
    time.sleep(.5)
    click(375, 539)
    key("End")
    paste("手動。")
    wait(lambda: "手動。" in path.read_text(), "save with automatic preview disabled")
    time.sleep(.9)
    shot("locate-disabled")
    assert position() == second, "autosave should respect manual mode"
    key("Control_L", "z")
    wait(lambda: "手動。" not in path.read_text(), "undo with follow disabled")
    control_click(375, 539)
    assert marked("locate-manual", second) == fourth, "manual jump should still work"
    assert path.read_text() == locator_manuscript()


def tex_pair(root):
    draft = root / PAPER
    draft.unlink()
    entry = draft.with_suffix(".tex")
    entry.write_text(r"""\documentclass{amsart}
\usepackage{amsmath,amssymb}
\title{A note on metric spaces}
\author{Author A and Author B}
\begin{document}
\maketitle
\section{A simple bound}
This is a short paragraph about a metric space $X$.
\input{sections/proof}
\end{document}
""")
    part = root / "sections/proof.tex"
    part.parent.mkdir()
    part.write_text(r"""\begin{proof}
The proof follows from the triangle inequality.
\[
  d(x,z) \le d(x,y) + d(y,z).
\]
\end{proof}
""")
    sp.run([os.environ["V3SERVER"], "--tex-sync", "--root", str(root), str(entry)],
           check=True, timeout=90, stdout=sp.DEVNULL)
    assert draft.is_file()


def exercise_tex_sync(root):
    draft, part = root / PAPER, root / "sections/proof.tex"
    entry = draft.with_suffix(".tex")
    original = entry.read_bytes()
    time.sleep(4 * PACE)
    shot("tex-sync-open")
    part.write_text(part.read_text().replace("The proof", "The conclusion"))
    wait(lambda: "The conclusion" in draft.read_text(), "external TeX follow", timeout=20)
    time.sleep(1.1 * PACE)
    shot("tex-sync-follow")
    assert entry.read_bytes() == original
    click(912, 64)
    time.sleep(.6)
    key("Control_L", "a")
    paste(draft.read_text().replace("short", "long"))
    wait(lambda: "long" in draft.read_text(), "save local draft")
    assert entry.read_bytes() == original
    entry.write_text(entry.read_text().replace("short", "tiny"))
    time.sleep(5 * PACE)
    assert "tiny" in entry.read_text() and "long" in draft.read_text()
    shot("tex-sync-badge")
    click(766, 63)
    time.sleep(.8)
    shot("tex-sync-choose")
    click(342, 340)
    wait(lambda: "long" in entry.read_text(), "choose the Yumark edit")
    assert entry.read_bytes() == original.replace(b"short", b"long")
    assert "The conclusion" in draft.read_text() and "The conclusion" in part.read_text()
    time.sleep(.7 * PACE)
    shot("tex-sync-done")
    click(1238, 20)
    shot("tex-sync-settings")
    click(491, 296)  # notify
    click(1006, 64)
    saved = draft.read_bytes()
    part.write_text(part.read_text().replace("The conclusion", "The assertion"))
    time.sleep(5 * PACE)
    assert draft.read_bytes() == saved, "notification mode must not import changes"
    shot("tex-sync-notify")
    click(766, 63)
    wait(lambda: "The assertion" in draft.read_text(), "acknowledge a TeX update", timeout=20)
    click(1238, 20)
    click(554, 296)  # off
    shot("tex-sync-off")
    click(1006, 64)
    saved = draft.read_bytes()
    part.write_text(part.read_text().replace("The assertion", "The estimate"))
    time.sleep(5 * PACE)
    assert draft.read_bytes() == saved, "off must not update the paired draft"
    shot("tex-sync-paused")
    click(1238, 20)
    click(401, 296)  # resume
    click(1006, 64)
    wait(lambda: "The estimate" in draft.read_text(), "resume following", timeout=20)
    assert entry.read_bytes() == original.replace(b"short", b"long")
    time.sleep(.8 * PACE)
    shot("tex-sync-resumed")


def exercise_continuous(path):
    def wheel(steps):
        move(732, 670)
        for _ in range(abs(steps)):
            for k in (1, 0):
                xt.XTestFakeButtonEvent(display, 5 if steps > 0 else 4, k, 0)
            x.XFlush(display)
            time.sleep(.033 * PACE)
        time.sleep(.7 * PACE)

    source = continuous_manuscript()
    time.sleep(5 * PACE)
    shot("first-page")
    wheel(10)
    shot("first-boundary")
    click(427, 676)
    for k in "abcxyz":
        key(k, delay=.045)
    wait(lambda: "abcxyz" in path.read_text(), "paper input")
    text = path.read_text()
    assert text.replace("abcxyz", "", 1) == source
    assert text.index("# 三角不等式") < text.index("abcxyz") < text.index("# 有界な関数")
    time.sleep(.8)
    shot("second-page-edit")
    key("Control_L", "z")
    wait(lambda: path.read_text() == source, "undo on the second page")
    wheel(19)
    shot("later-pages")
    wheel(-19)
    shot("second-page-undo")
    print("v3 UI: one column, edit and undo on the lower page across a boundary")


def choose_permission(directory, y, name):
    record = directory / "local/chat-permissions.json"
    previous = json.loads(record.read_text()) if record.exists() else {}
    click(813, y)
    wait(lambda: record.exists() and any(
        v == name and previous.get(k) != v for k, v in json.loads(record.read_text()).items()
    ), name)
    time.sleep(.35)


def request_review(directory, *, row=776):
    # All five rows remain visible even when the server denies commands.
    click(883, row)
    time.sleep(.5)
    choose_permission(directory, row - 146, "confirm")


def open_suggestion(index):
    # Mock Codex sends one progress line before its single-line reply.
    click(635, 240 + 42 * index)


def first_project_frame():
    # Xvfb exposes a black root before the software renderer paints its
    # first frame. Do not send the scenario's clicks to an empty display.
    pixels = sp.check_output(["import", "-window", "root", "-resize", "34x22!",
                              "-depth", "8", "gray:-"])
    return len(pixels) == 34 * 22 and max(pixels) - min(pixels) > 8


def exercise_project(api, directory):
    wait(first_project_frame, "first rendered project frame", timeout=90)
    time.sleep(2 * PACE)
    click(96, 842)
    time.sleep(0.9)
    open_manuscript(PAPER)
    time.sleep(1)
    writing = api("sync", "snapshot", file=PAPER, app_id="studio")["app"]
    click(26, 842)
    time.sleep(1)

    def folder(path):
        time.sleep(0.45)
        click(601, 548)
        key("Control_L", "a")
        paste(path)
        key("Return", delay=0.7)

    click(440, 63)
    shot("chooser")
    folder("原稿/study")
    shot("project")
    scenario = os.environ.get("V3_SHOT_TEX")

    if scenario == "permissions":
        root = directory / "papers/study"
        tex = root / "direct.tex"
        tex.write_text(r"\documentclass{article}\begin{document}First $x^2 + \notSupported{y}$.\end{document}")
        click(452, 828)
        paste("/tex direct.tex")
        key("Control_L", "Return")
        wait(lambda: (root / "direct.yu").exists(), "automatic .yu")
        assert (root / "direct.yu.map.json").is_file()
        time.sleep(1)
        shot("automatic")
        click(883, 776)
        time.sleep(.5)
        shot("permissions")
        choose_permission(directory, 740, "allow_all")
        shot("full")
        click(883, 776)
        time.sleep(.5)
        choose_permission(directory, 686, "plan")
        shot("plan")
        assert tex.read_text().startswith(r"\documentclass")
        return
    if scenario in ("auto-batch", "reimport"):
        exercise_tex_batch(directory / "papers/study", automatic=True, overwrite=scenario == "reimport")
        return
    if scenario == "vector":
        sample = runpy.run_path(str(ROOT / "scripts/test-v3-diagnostics.py"))
        root = directory / "papers/study"
        (root / "plot.pdf").write_bytes(sample["plot_pdf"]())
        (root / "curves.tex").write_text(r"""\documentclass{ltjsarticle}
\usepackage{graphicx}
\begin{document}
\section{二つの曲線}
時刻 $t$ に対する観測値の変化を比較する。
\begin{figure}[htbp]
\centering
\includegraphics[width=.86\linewidth]{plot.pdf}
\caption{観測値の推移}
\end{figure}
\end{document}
""")
        click(452, 828)
        paste("/tex curves.tex")
        key("Control_L", "Return")
        target = root / "curves.yu"
        wait(target.is_file, "save vector figure")
        assert "curves-figure-1.pdf" in target.read_text()
        assert (root / "curves-figure-1.pdf").read_bytes().startswith(b"%PDF-")
        time.sleep(1)
        shot("vector-chat")
        click(554, 229)
        time.sleep(2)
        shot("vector-opened")
        return
    if scenario in ("auto-chat", "frames"):
        sample = runpy.run_path(str(ROOT / "scripts/test-v3-project.py"))
        root = directory / "papers/study"
        (root / "talk.tex").write_text(sample["SLIDES"])
        (root / "body.tex").write_text(sample["BODY"])
        gate = directory / "hold-tex_ready"
        gate.touch()
        def last():
            turns = api("sync", "snapshot", file=":dialogue")["chat"]
            return turns[-1] if turns else {}
        click(452, 828)
        paste(sample["CHAT_MIGRATION"])
        key("Control_L", "Return")
        target = root / "talk.yu"
        wait(target.is_file, "MCP automatic file save")
        wait(lambda: any(p["kind"] == "message" for p in last().get("progress", [])), "coordinator text")
        assert not last()["reply"] and last()["phase"] == "planning"
        time.sleep(.75)
        shot("talking")
        gate.unlink()
        wait(lambda: last().get("phase") == "done", "final response")
        time.sleep(.75)
        shot("chat-saved")
        click(452, 828)
        paste("talk.yu の「原稿の説明」を「重み付き積の説明」にして")
        key("Control_L", "Return")
        wait(lambda: "重み付き積の説明" in target.read_text(), "MCP edited file")
        time.sleep(1)
        shot("chat-edited")
        if scenario == "frames":
            click(554, 426)
            time.sleep(2)
            shot("frames-opened")
            original = target.read_text()
            click(726, 64)
            time.sleep(1.1)
            click(779, 63)
            shot("frames-menu")
            click(534, 111)
            time.sleep(1.8)
            shot("frames-circle")
            wait(lambda: r"\overlay(" in target.read_text(), "insert floating circle")
            assert "draw(circle(" in target.read_text()
            circle = target.read_text()
            move(625, 390)
            mouse(True)
            move(751, 444)
            move(816, 493)
            mouse(False)
            wait(lambda: target.read_text() != circle, "move inserted circle")
            time.sleep(1)
            shot("frames-moved")
            key("Control_L", "z")
            wait(lambda: target.read_text() == circle, "undo panel movement")
            key("Control_L", "z")
            wait(lambda: target.read_text() == original, "undo floating panel")
            time.sleep(1.2)
            click(779, 63)
            click(274, 111)
            time.sleep(1.8)
            shot("frames-inserted")
            wait(lambda: target.read_text().count(r"\frame[") == original.count(r"\frame[")+1,
                 "insert frame after the last step")
            assert target.read_text().rindex(r"\frame[") > target.read_text().rindex(r"\pause()")
        return
    # Keep exercising the opt-in proposal UI.
    request_review(directory)
    if os.environ.get("V3_SHOT_TEX") in ("refs", "images"):
        sample = runpy.run_path(str(ROOT / "scripts/test-v3-project.py"))
        images = os.environ["V3_SHOT_TEX"] == "images"
        stem = "plots" if images else "references"
        entry = directory / f"papers/study/{stem}.tex"
        source = sample["SLIDE_IMAGES" if images else "MISSING_REFS"].encode()
        entry.write_bytes(source)
        if images:
            (entry.parent / "fig").mkdir()
            (entry.parent / "fig/plot.png").write_bytes(base64.b64decode(helpers["PNG"]))

        def last_turn():
            turns = api("sync", "snapshot", file=":dialogue")["chat"]
            return turns[-1] if turns else {}

        click(452, 828)
        paste("/tex " + entry.name)
        key("Control_L", "Return")
        wait(lambda: bool(last_turn().get("suggestions")), "missing migration proposal")
        if images:
            assert "画像を 1 点" in last_turn()["reply"]
            assert last_turn()["suggestions"][0]["map"]["project"]["media_outputs"] == ["plots-figure-1.png"]
        else:
            assert last_turn()["progress"][-1]["unresolved"] == 2
        time.sleep(.7)
        shot(stem + "-chat")
        click(595, 338)
        wait(lambda: sp.check_output([
            "import", "-window", "root", "-crop", "1x1+254+141", "-depth", "8", "rgb:-",
        ]) == bytes([226, 241, 235]), "reference review overview")
        shot(stem + "-review")
        assert entry.read_bytes() == source
        assert not (entry.parent / "plots-figure-1.png").exists()
        assert not entry.with_suffix(".yu").exists()
        print("v3 UI: reviewed", stem, "before saving")
        return
    if os.environ.get("V3_SHOT_TEX") == "cards-yu":
        sample = runpy.run_path(str(ROOT / "scripts/test-v3-cards.py"))
        folder = sample["fixture"](directory / "papers/study")
        prose = folder / sample["PROSE"]
        prose.write_text(prose.read_text() + "例として $a_n = 1/n$ とする。\n")
        originals = {p: p.read_bytes() for p in folder.rglob("*") if p.is_file()}
        click(733, 63)
        time.sleep(.65)
        shot("cards-list")
        click(898, 115)
        time.sleep(.55)
        shot("cards-yu-command")
        key("Control_L", "Return")

        def latest():
            turns = api("sync", "snapshot", file=":dialogue")["chat"]
            return turns[-1] if turns else {}

        wait(lambda: latest().get("suggestions"), "missing card manuscript proposal")
        assert [p["kind"] for p in latest()["progress"]] == ["cards_converting", "cards_ready"]
        assert latest()["progress"][-1]["formulas"] == 1
        target = folder / "structure.yu"
        time.sleep(.65)
        shot("cards-yu-ready")
        click(595, 284)

        def selected(x_tab):
            return sp.check_output([
                "import", "-window", "root", "-crop", f"1x1+{x_tab}+141",
                "-depth", "8", "rgb:-",
            ]) == bytes([226, 241, 235])

        for x_tab, section in [(254, "review"), (317, "blocks"), (402, "source"), (485, "map")]:
            if section != "review":
                click(x_tab, 153)
            wait(lambda: selected(x_tab), f"review tab {section}", timeout=35)
            shot("cards-yu-" + section)

        def page_number():
            return sp.check_output([
                "import", "-window", "root", "-crop", "30x19+965+146",
                "-depth", "8", "rgb:-",
            ])

        first = page_number()
        click(1018, 155)
        wait(lambda: page_number() != first, "second map page")
        shot("cards-yu-map-next")
        second = page_number()
        click(402, 153)
        wait(lambda: selected(402), "return to manuscript source")
        click(485, 153)
        wait(lambda: selected(485) and page_number() == second, "retain map page across tabs")
        assert not target.exists()
        click(893, 116)
        wait(target.is_file, "reviewed card manuscript was not saved")
        proposal, = latest()["suggestions"]
        assert json.loads((folder / "structure.yu.map.json").read_bytes()) == proposal["map"]
        draft = target.read_text()
        assert draft == proposal["source"]
        assert draft.index("各項") < draft.index("最初に") < draft.index("仮定")
        assert "境界の場合" not in draft
        assert all(p.read_bytes() == data for p, data in originals.items())

        def edit_prose(name):
            # Wait for ink on the example line below the title and statements.
            # The empty author and date still leave a tabular in jsarticle.
            def line_ready():
                line = sp.check_output([
                    "import", "-window", "root", "-crop", "96x16+361+556",
                    "-depth", "8", "gray:-",
                ])
                return sum(v < 130 for v in line) > 30

            wait(line_ready, "example line in the composed manuscript", timeout=35)
            shot(name)
            click(403, 564)
            paste("具体")

        edit_prose("cards-yu-saved")
        wait(lambda: "最初に具体例" in target.read_text(), "editing a saved card manuscript in Writing")
        assert target.read_text() == draft.replace("最初に例", "最初に具体例")
        assert all(p.read_bytes() == data for p, data in originals.items())
        time.sleep(.8)
        shot("cards-yu-edited")
        key("Control_L", "z")
        wait(lambda: target.read_text() == draft, "undo paper edit")
        time.sleep(.8)
        click(27, 842)
        time.sleep(.9)
        shot("cards-yu-return")
        click(883, 63)  # Cards after the conversation has a title
        time.sleep(.9)
        shot("cards-yu-versions")
        click(902, 63)
        edit_prose("cards-yu-reopened")
        wait(lambda: "最初に具体例" in target.read_text(), "reopen latest manuscript from Cards")
        assert target.read_text() == draft.replace("最初に例", "最初に具体例")
        assert not (folder / "structure-2.yu").exists()
        assert all(p.read_bytes() == data for p, data in originals.items())
        print("v3 UI: review, save, edit in Writing, undo, reopen from Cards and edit again")
        return
    if os.environ.get("V3_SHOT_TEX") == "cards":
        sample = runpy.run_path(str(ROOT / "scripts/test-v3-cards.py"))
        folder = sample["fixture"](directory / "papers/study")
        source = folder / sample["LEMMA"]
        click(733, 63)
        time.sleep(0.5)
        shot("cards-list")
        click(430, 174)
        time.sleep(0.45)
        shot("card-edit")
        click(445, 375)
        key("Control_L", "a")
        paste(sample["PAPER"].split("---\n", 2)[2].replace("各項", "すべての項"))
        shot("card-dirty")
        click(971, 115)
        time.sleep(0.5)
        shot("card-review")
        assert source.read_text() == sample["PAPER"]
        click(970, 115)
        time.sleep(0.55)
        shot("card-saved")
        expected = sample["PAPER"].replace("各項", "すべての項").replace("verified", "drafted")
        assert source.read_text() == expected, source.read_text()
        assert len(list((folder / ".history").glob("*/" + sample["LEMMA"]))) == 1
        click(267, 145)
        time.sleep(0.5)
        shot("cards-impact")
        click(1004, 65)
        time.sleep(0.7)
        click(452, 828)
        paste(f"/card {sample['DECK']}/{sample['PROSE']}\n最初に例を挙げる。\n=>\nまず具体例を考える。")
        key("Control_L", "Return")
        wait(lambda: any(turn.get("suggestions") for turn in api("sync", "snapshot", file=":dialogue")["chat"]),
             "missing direct card proposal")
        time.sleep(0.7)
        shot("card-chat")
        click(595, 328)
        time.sleep(0.6)
        shot("card-chat-review")
        prose = folder / sample["PROSE"]
        assert "最初に例を挙げる。" in prose.read_text()
        click(983, 116)
        wait(lambda: "まず具体例を考える。" in prose.read_text(), "apply reviewed explanation")
        time.sleep(0.6)
        shot("card-chat-saved")
        assert source.read_text() == expected
        print("v3 UI: reviewed and applied card edits in the editor and in chat")
        return
    if os.environ.get("V3_SHOT_TEX") == "chat":
        root = directory / "papers/study"
        sample = runpy.run_path(str(ROOT / "scripts/test-v3-project.py"))
        (root / "talk.tex").write_text(sample["SLIDES"])
        (root / "body.tex").write_text(sample["BODY"])
        (root / "output").mkdir(exist_ok=True)
        (root / "output/talk.pdf").write_bytes(sample["make_reference"](api, "talk.tex"))

        def latest():
            turns = api("sync", "snapshot", file=":dialogue")["chat"]
            return turns[-1] if turns else {}

        for stage in ("tex_read", "tex_ready"):
            (directory / ("hold-" + stage)).touch()
        click(452, 828)
        paste(sample["CHAT_MIGRATION"])
        key("Control_L", "Return")
        for stage in ("tex_read", "tex_ready"):
            wait(lambda: any(p["kind"] == stage for p in latest().get("progress", [])), stage)
            assert latest()["phase"] == "planning" and not latest()["reply"]
            time.sleep(.8)
            shot(stage)
            (directory / ("hold-" + stage)).unlink()
        wait(lambda: bool(latest().get("suggestions")), "TeX migration proposal")
        assert latest()["progress"][-1]["reference"] == "applied"
        assert latest()["suggestions"][0]["map"]["reference_pdf"]["path"] == "output/talk.pdf"
        assert not (root / "talk.yu").exists()
        time.sleep(.7)
        shot("chat-migration")
        click(595, 295)
        time.sleep(1.8)
        shot("chat-migration-review")
        click(983, 116)
        target = root / "talk.yu"
        wait(target.is_file, "chat saved migration")
        assert (root / "talk.yu.map.json").is_file()
        assert "原稿の説明" in target.read_text()
        time.sleep(.7)
        shot("chat-migration-saved")
        click(1026, 107)
        click(452, 828)
        paste("talk.yu の「原稿の説明」を「重み付き積の説明」にして")
        key("Control_L", "Return")
        wait(lambda: any(p.get("kind") == "edit" for p in latest().get("suggestions", [])), "edit offer")
        time.sleep(.7)
        shot("chat-edit")
        click(595, 522)
        time.sleep(.6)
        shot("chat-edit-review")
        assert "原稿の説明" in target.read_text()
        click(983, 116)
        wait(lambda: "重み付き積の説明" in target.read_text(), "chat applied edit")
        assert (root / "body.tex").read_text() == sample["BODY"]
        assert (root / "talk.tex").read_text() == sample["SLIDES"]
        time.sleep(.6)
        shot("chat-edit-saved")
        print("v3 chat: intermediate updates, Beamer import, review, save and diff")
        return
    if os.environ.get("V3_SHOT_TEX") == "edit":
        root = directory / "papers/study"
        sample = runpy.run_path(str(ROOT / "scripts/test-v3-project.py"))
        (root / "talk.tex").write_text(sample["SLIDES"])
        (root / "body.tex").write_text(sample["BODY"])
        click(647, 63)
        time.sleep(0.7)
        click(347, 145)
        paste("talk.tex")
        time.sleep(0.5)
        click(924, 145)
        click(966, 843)
        time.sleep(1.5)
        shot("slides-draft")
        click(1005, 195)
        time.sleep(0.75)
        shot("slides-review")
        click(256, 114)
        time.sleep(0.8)
        click(977, 839)
        target = root / "talk.yu"
        wait(target.is_file, "save slide deck")
        time.sleep(0.5)
        shot("slides-saved")
        click(996, 195)
        time.sleep(0.5)
        shot("tex-chat")
        key("Control_L", "Return")
        wait(lambda: any(turn.get("suggestions") for turn in api("sync", "snapshot", file=":dialogue")["chat"]),
             "missing project edit")
        time.sleep(0.8)
        shot("edit-proposal")
        click(595, 262)
        time.sleep(0.7)
        shot("edit-review")
        assert "原稿の説明" in target.read_text()
        click(983, 116)
        wait(lambda: "重み付き積の説明" in target.read_text(), "apply diff")
        assert (root / "body.tex").read_text() == sample["BODY"]
        print("v3 UI: Beamer, project edit review, original preserved")
        return
    if os.environ.get("V3_SHOT_TEX") == "batch":
        exercise_tex_batch(directory / "papers/study")
        assert not api("sync", "snapshot", file=":dialogue")["chat"]
        return
    time.sleep(0.6)
    click(1133, 114)
    time.sleep(0.7)
    shot("migration")
    assert not api("sync", "snapshot", file=":dialogue")["chat"]
    key("Control_L", "a")
    key("BackSpace")
    time.sleep(0.5)
    click(274, 778)
    click(943, 116)
    folder("原稿/reference")
    click(370, 226)
    paste("lemma")
    click(290, 272)
    shot("library")
    click(1012, 119)
    click(452, 828)
    if os.environ.get("V3_SHOT_TEX"):
        original = "\\section{準備}\n\n\\begin{lemma}\n$x^2 \\geq 0$\n\\end{lemma}\n\n参考文献は \\cite{demo}。"
        math = os.environ["V3_SHOT_TEX"] == "math"
        if math:
            project_test = runpy.run_path(str(ROOT / "scripts/test-v3-project.py"))
            original = project_test["TEX_MATH"]
        (directory / "papers/study/main.tex").write_text(original)
        paste("TeX の準備の節を Yumark に移して" if math else "TeX の最初の節を Yumark に移して")
        key("Control_L", "Return")
        wait(lambda: any(turn.get("suggestions") for turn in api("sync", "snapshot", file=":dialogue")["chat"]),
             "missing TeX proposal")
        time.sleep(0.8)
        shot("tex-proposal")
        click(595, 271)
        time.sleep(0.7)
        shot("tex-math-review" if math else "tex-review")
        destination = directory / "papers/study/translation"
        assert not destination.exists()
        click(983, 116)
        wait(lambda: (destination / "main.yu.map.json").exists(), "paired save")
        assert (destination / "main.yu").is_file()
        if math:
            mapping = json.loads((destination / "main.yu.map.json").read_text())
            project_test["check_math_map"](mapping, original, (destination / "main.yu").read_text())
        assert (destination.parent / "main.tex").read_text() == original
        return
    paste("補題を原稿にまとめて、読解の要約も更新して")
    key("Control_L", "Return", delay=2)
    shot("choices")
    turn = api("sync", "snapshot", file=":dialogue")["chat"][-1]
    assert turn["phase"] == "done" and len(turn["suggestions"]) == 3, turn

    def state():
        return api("sync", "snapshot", file=PAPER, app_id="reading")["app"]

    open_suggestion(1)
    time.sleep(0.9)
    shot("review")
    assert "第一補題の証明" not in state()
    click(983, 116)
    time.sleep(0.6)
    shot("applied")
    wait(lambda: "第一補題の証明" in state(), "app state not updated")
    assert api("sync", "snapshot", file=PAPER, app_id="studio")["app"] == writing
    path = directory / "papers/study/new.yu"
    click(1026, 107)  # dismiss the saved notice
    open_suggestion(0)
    time.sleep(0.5)
    shot("save-project")
    assert not path.exists()
    click(983, 116)
    wait(path.exists, "new manuscript")
    assert "First lemma" in path.read_text()
    assert (path.parent / "main.tex").read_text() == r"\section{First lemma}"
    click(1026, 107)
    open_suggestion(2)
    time.sleep(1.4)
    shot("opened-book")
    print(
        "v3 UI: selected references, project, suggestions and separate approval passed"
    )


def exercise_login(directory):
    time.sleep(3)
    click(198, 842)
    time.sleep(0.7)
    click(82, 764)
    time.sleep(0.7)
    shot("signed-out")
    click(315, 400)
    time.sleep(0.65)
    shot("login")
    time.sleep(3)
    shot("login-ready")
    assert (directory / "offline/mode").read_text() == "ok"
    assert not (directory / "local/starter-links.json").exists()
    assert all(
        json.loads(line)[0] == "GET"
        for line in (directory / "offline/calls").read_text().splitlines()
    )


def exercise_comments(api):
    time.sleep(5)
    for i, (x, y) in enumerate([(712, 446), (528, 618)]):
        click(x, y)
        for _ in range(4):
            key("Shift_L", "Right")
        shot(f"select-{i}")
        time.sleep(0.3)
        key("Control_L", "m", delay=0.55)
        paste(f"この箇所の確認 {i + 1}")
        shot(f"comment-{i}")
        click(1088, 338)
        time.sleep(0.4)
    shot("notes")
    click(1092, 215)
    shot("selected")
    click(1197, 215)
    shot("draft")
    assert not api("sync", "snapshot", file=PAPER, app_id="studio")["chat"]
    key("Control_L", "Return", delay=1.25)
    (turn,) = api("sync", "snapshot", file=PAPER, app_id="studio")["chat"]
    assert turn["message"].index("確認 1") < turn["message"].index("確認 2")
    shot("combined")


def exercise_automatic_app(api, directory):
    time.sleep(5)
    click(26, 842)
    time.sleep(1)
    click(450, 825)
    paste("読書記録アプリを作って")
    key("Control_L", "Return")
    def installed():
        turns = api("sync", "snapshot", file=":dialogue")["chat"]
        return turns and turns[-1]["phase"] == "done"
    time.sleep(2)
    shot("automatic-app")
    wait(installed, "app installed without a review dialog")
    files = list((directory / "local").rglob("enabled/*.yu"))
    assert any("読書記録" in file.read_text() for file in files), files
    time.sleep(1)
    shot("installed-app")


def exercise_scroll(api):
    time.sleep(3)
    shot("paper")

    def add(n):
        message = f"Turn {n} · メモを残す"
        api("ask", "accepted", file=":dialogue", id=f"scroll-{n}", message=message)
        helpers["until_complete"](api, f"scroll-{n}", ":dialogue")

    for n in range(1, 11):
        add(n)
    click(26, 842)
    time.sleep(1.1)
    shot("latest")
    move(1046, 672)
    mouse(True)
    move(1046, 112)
    mouse(False)
    shot("earlier")
    add(11)
    time.sleep(1.4)
    shot("read")
    click(459, 822)
    paste("Last · 下へ")
    key("Control_L", "Return", delay=1.5)
    shot("sent")
    assert (
        api("sync", "snapshot", file=":dialogue")["chat"][-1]["message"]
        == "Last · 下へ"
    )


def exercise_roots(api, peer, directory):
    time.sleep(3)
    click(193, 67)
    time.sleep(0.35)
    shot("add-menu")
    click(117, 156)
    time.sleep(0.8)
    shot("folders")
    click(444, 151)  # register on WSL only, while the open document is on Windows
    time.sleep(0.55)
    click(615, 250)
    key("Control_L", "a")
    paste("~/lab")
    key("Return", delay=0.7)
    shot("lab")
    click(889, 574)
    time.sleep(0.8)
    shot("registered")
    assert "lab" in peer("roots", "roots")["roots"]
    assert "lab" not in api("roots", "roots")["roots"]
    click(1005, 573)
    time.sleep(0.6)
    click(193, 67)
    time.sleep(0.35)
    click(98, 101)
    time.sleep(1.2)
    (draft,) = api("list", "files")["drafts"]
    key("Control_L", "l", delay=0.5)
    picture = directory / "figure.png"
    picture.write_bytes(base64.b64decode(helpers["PNG"]))
    click(453, 821)
    paste_image(picture)
    key("Control_L", "Return", delay=1.4)
    shot("untitled")
    original = api("sync", "snapshot", app_id="studio", file=draft)
    (item,) = original["inbox"]
    click(1167, 117)
    time.sleep(0.7)
    click(334, 225)
    time.sleep(0.6)
    shot("copy-dialog")
    click(496, 549)
    key("Control_L", "a")
    paste("lab/papers/project")
    key("Return", delay=1.6)
    shot("saved")
    project = directory / "lab/papers/project"
    assert (project / "main.yu").read_text() == original["source"]
    sent = api("read_inbox", "material", app_id="studio", file=draft, name=item["name"])
    assert (project / "inbox" / item["name"]).read_bytes() == base64.b64decode(
        sent["bytes"]
    )
    assert api("sync", "snapshot", app_id="studio", file=draft)["inbox"] == [item]
    click(1076, 112)
    time.sleep(0.6)
    click(1076, 112)
    time.sleep(0.6)
    shot("parents")
    click(1198, 329)
    time.sleep(0.5)
    shot("tree-preview")
    click(1332, 115)
    time.sleep(0.4)
    click(1341, 328)
    time.sleep(0.7)
    shot("tree-attach")
    path = "lab/papers/project/main.yu"
    assert not peer("sync", "snapshot", app_id="studio", file=path)["inbox"]
    key("Control_L", "Return", delay=1.5)
    assert peer("sync", "snapshot", app_id="studio", file=path)["inbox"] == [item]
    assert api("sync", "snapshot", app_id="studio", file=draft)["inbox"] == [item]


def paste_image(path):
    # Give the X server a real image selection without touching the desktop clipboard.
    owner = """
import ctypes as c, os, sys
os.environ["GDK_BACKEND"]="x11"
gtk = c.CDLL("libgtk-3.so.0")
ptr = c.c_void_p
gtk.gtk_init(None,None)
gtk.gdk_atom_intern_static_string.restype = ptr
gtk.gtk_clipboard_get.restype = ptr
gtk.gdk_pixbuf_new_from_file.restype = ptr
clip = gtk.gtk_clipboard_get(ptr(gtk.gdk_atom_intern_static_string(b"CLIPBOARD")))
pix = gtk.gdk_pixbuf_new_from_file(os.fsencode(sys.argv[1]),None)
assert pix
gtk.gtk_clipboard_set_image(ptr(clip),ptr(pix))
print("ready", flush=True)
gtk.gtk_main()
"""
    with sp.Popen([sys.executable, "-c", owner, path], stdout=sp.PIPE) as process:
        try:
            assert select.select([process.stdout], [], [], 10 * PACE)[0], "start image clipboard"
            assert process.stdout.readline().strip() == b"ready"
            assert process.poll() is None
            key("Control_L", "v", delay=0.6)
        finally:
            process.terminate()


def exercise_attachments(api, directory):
    time.sleep(3)
    key("Control_L", "l", delay=0.45)
    shot("manuscript-chat")
    key("Escape", delay=0.4)
    click(26, 842)
    time.sleep(1)
    shot("empty-thread")

    def current():
        return api("sync", "snapshot", file=":dialogue")

    click(289, 826)
    time.sleep(0.8)
    shot("choose")
    source = directory / "議事録.txt"
    source.write_text("10:00 輪読会\n13:00 実験")
    key("Control_L", "a")
    paste(str(source))
    key("Return", delay=1)
    shot("pending")
    assert not current()["inbox"]
    click(481, 828)
    paste("予定を整理\n13:00 実験\n10:00 輪読会")
    key("Control_L", "Return", delay=1)
    shot("first")
    assert current()["inbox"][0]["name"] == source.name
    click(481, 828)
    paste("メールの下書き")
    key("Control_L", "Return", delay=1)
    shot("conversation")
    assert len(current()["chat"]) == 2
    assert api("sync", "snapshot", file=PAPER)["inbox"] == []
    image = directory / "figure.png"
    image.write_bytes(base64.b64decode(helpers["PNG"]))
    click(440, 828)
    paste_image(image)
    shot("pasted")
    assert len(current()["inbox"]) == 1
    key("Control_L", "Return", delay=1.3)
    shot("image-sent")
    assert current()["inbox"][1]["mime"] == "image/png"
    click(1156, 182)
    time.sleep(0.6)
    shot("image-preview")


def open_manuscript(name, peer=False):
    click(152, 65)
    time.sleep(0.6)
    if peer:
        click(378, 229)
        time.sleep(0.65)
    shot("chooser")
    click(601, 548)
    key("Control_L", "a")
    paste("原稿/" + name)
    key("Return", delay=1.4)
    shot("opened")


def exercise_app_tabs(api, directory):
    def current(app):
        return api("sync", "snapshot", file=PAPER, app_id=app)

    time.sleep(3)
    api(
        "ask",
        "accepted",
        file=PAPER,
        id="previous",
        message="以前の原稿の相談",
        attachments=[{"name": "旧版.png", "data": helpers["PNG"]}],
    )
    helpers["until_complete"](api, "previous", PAPER)
    time.sleep(1.2)
    key("Control_L", "l", delay=0.6)
    paste("この原稿は執筆で編集中")
    shot("writing")
    click(96, 842)
    time.sleep(0.9)
    shot("reading-empty")
    open_manuscript(PAPER)
    key("Control_L", "l", delay=0.7)
    paste("この論文を読む")
    key("Control_L", "Return", delay=1.6)
    shot("reading-chat")
    assert [t["message"] for t in current("reading")["chat"]] == ["この論文を読む"]
    assert not current("studio")["chat"]
    click(60, 842)
    time.sleep(0.85)
    key("Control_L", "l", delay=0.5)
    shot("restored")
    key("Control_L", "a")
    key("Control_L", "c", delay=0.45)
    assert sp.check_output(["xsel", "-ob"]).decode() == "この原稿は執筆で編集中"
    key("Right")
    click(872, 64)
    time.sleep(0.6)
    shot("previous")
    print("v3 app tabs: independent rails, drafts and chat passed")


def exercise(api, directory):
    def current():
        return api("sync", "snapshot", file=PAPER, app_id="studio")

    before = (directory / "papers" / PAPER).read_text()
    time.sleep(5)
    # The caret reveals the expression without opening the source pane.
    click(411, 446)
    key("Right")
    key("Right")
    shot("inline-formula")
    key("Escape")
    click(427, 446)
    key("Right")
    key("8")
    wait(lambda: "$0.81$" in current()["source"], "inline formula typing")
    click(591, 447)
    time.sleep(1.2)
    shot("inline-typeset")
    key("Control_L", "z")
    wait(lambda: current()["source"] == before, "undo inline formula")
    time.sleep(1.2)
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

    # Wait for both choice rows before clicking. The server may still be
    # typesetting the previous revision when the concurrent save arrives.
    def conflict_ready():
        return all(
            sp.check_output(
                [
                    "import",
                    "-window",
                    "root",
                    "-crop",
                    f"1x1+622+{y}",
                    "-depth",
                    "8",
                    "rgb:-",
                ]
            )
            == bytes([226, 241, 235])
            for y in (252, 353)
        )

    wait(conflict_ready, "conflict choices")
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
    # The caret follows the previous whole-source paste when resizing the
    # sheet. Bring the same two physical lines into view on every run.
    move(489, 685)
    for _ in range(16):
        xt.XTestFakeButtonEvent(display, 4, 1, 0)
        xt.XTestFakeButtonEvent(display, 4, 0, 0)
    x.XFlush(display)
    time.sleep(0.6)
    shot("before-down")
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
    click(1145, 842)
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
    click(287, 780)
    time.sleep(0.85)
    shot("open-dialog")
    key("Control_L", "a")
    paste(str(material))
    key("Return", delay=0.9)
    shot("opened")
    assert not current()["chat"]
    click(1137, 703)
    sp.run(["xsel", "-ib"], input="資料の抜粋".encode(), check=True)
    click(389, 780)
    shot("clip")
    assert current()["chat"] == []
    click(1137, 703)
    click(500, 780)
    time.sleep(0.55)
    shot("policy")
    request_review(directory)
    click(399, 828)
    paste("「校正待ち」を「確認待ち」に置換")
    shot("prompt")
    click(1001, 828)
    wait(
        lambda: any(t["phase"] == "proposed" for t in current()["chat"]),
        "missing proposal",
    )
    time.sleep(1.2)
    shot("chat")
    click(641, 242)
    time.sleep(0.7)
    shot("review")
    click(926, 110)
    wait(
        lambda: len(list((directory / "local/enabled").glob("*.yu"))) == 1,
        "app installation",
    )
    time.sleep(1.4)
    click(1145, 840)
    shot("approved")

    # Separate cross-device conversation without any manuscript context.
    def dialogue():
        return api("sync", "snapshot", file=":dialogue")["chat"]

    click(26, 842)
    time.sleep(0.95)
    click(415, 828)
    paste("**折り目** と $x^2$\n\n" + chr(96) * 3 + "yu\nsay 42\n" + chr(96) * 3)
    click(1003, 828)
    wait(lambda: len(dialogue()) == 1, "chat history")
    time.sleep(1.2)
    assert len(current()["chat"]) == 1
    shot("markdown")
    move(904, 126)
    mouse(True)
    move(924, 208)
    move(810, 262)
    mouse(False)
    key("Control_L", "c")
    shot("selection")
    copied = sp.check_output(["xsel", "-ob"], timeout=5).decode()
    assert "say 42" in copied and "こんにちは" in copied, repr(copied)
    click(965, 173)
    assert sp.check_output(["xsel", "-ob"], timeout=5).decode().strip() == "say 42"
    request_review(directory)
    click(418, 828)
    paste("読書記録アプリを作って")
    key("Control_L", "Return")
    wait(lambda: any(t["phase"] == "proposed" for t in dialogue()), "global proposal")
    time.sleep(1.1)
    shot("dialogue")
    click(193, 67)
    click(103, 103)
    wait(lambda: len(api("list", "files")["threads"]) == 2, "new thread")
    time.sleep(1.0)
    thread = api("list", "files")["threads"][0]["key"]

    def turns():
        return api("sync", "snapshot", file=thread)["chat"]

    click(423, 828)
    paste("予定を整理\n15:00 面談\n9:00 読書")
    key("Control_L", "Return")
    wait(lambda: turns() and turns()[0]["phase"] == "done", "schedule thread")
    reply = turns()[0]["reply"]
    assert reply.index("9:00") < reply.index("15:00"), reply
    time.sleep(1.1)
    shot("threads")
    click(415, 828)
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
        open_manuscript(PAPER)
        shot(app)

    def reading():
        return api("sync", "snapshot", file=PAPER, app_id="reading")

    click(1117, 842)
    time.sleep(0.4)
    click(1185, 235)
    time.sleep(1.3)
    shot("materials")
    click(1140, 567)
    time.sleep(0.9)
    shot("pinned")
    click(1108, 761)
    time.sleep(0.5)
    shot("reading-instructions")
    request_review(directory, row=753)  # The filled prompt takes a second line.
    click(430, 823)
    key("Control_L", "Return")
    wait(
        lambda: any(t["document_edit"] for t in reading()["chat"]), "document proposal"
    )
    assert reading()["source"] == before and "1 件" in reading()["chat"][-1]["reply"]
    time.sleep(1.15)
    click(1080, 842)
    shot("document-proposal")
    click(635, 287)  # Open the proposed document from the chat.
    time.sleep(0.8)
    shot("diff")
    click(942, 111)
    wait(lambda: "読解ノート" in reading()["source"], "document edit")
    time.sleep(1.2)
    shot("generated")
    key("Control_L", "z")
    wait(lambda: reading()["source"] == before, "undo reviewed proposal")

    click(60, 840)
    time.sleep(0.9)
    open_manuscript(SLIDES)
    time.sleep(2)
    shot("slides")

    def slide():
        return api("sync", "snapshot", file=SLIDES)["source"]

    original = slide()
    click(779, 63)
    shot("insert")
    click(534, 111)
    wait(lambda: "draw(circle(" in slide(), "insert circle")
    time.sleep(1.3)
    shot("circle")
    key("Control_L", "z")
    wait(lambda: slide() == original, "undo circle")
    time.sleep(1.2)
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
    time.sleep(1)
    shot("apps")
    click(83, 796)
    time.sleep(1.6)
    shot("market")
    assert current()["source"] == before == (directory / "papers" / PAPER).read_text()
    print(
        "v3 desktop: merge, paper, apps, shared dialogue, selection, materials, proposal, activation, generation, drag and undo passed"
    )


def mock_update(home, profile):
    # Build the same two artifacts requested by update/development.rs. Only
    # Install.sh is a stand-in, so the real digest and post-exit checks run.
    (profile / "development-updates").touch()
    scratch = home / "tmp"
    scratch.mkdir()
    installer = home / "Install.sh"
    installer.write_text(r'''set -eu
[[ "$FUZUKUE_VERIFIED_ARCHIVE" == "$HOME"/tmp/fuzukue-update-*/payload ]]
[[ "$FUZUKUE_CURRENT" == "$HOME"/.local/lib/fuzukue-v3/*/linux/fuzukue-v3-client ]]
! kill -0 "$FUZUKUE_GUI_PID" 2>/dev/null || exit 1
echo applied >> "$HOME/installed"
''')
    payload = home / "fuzukue-v3-wsl-x64.tar.gz"
    with tarfile.open(payload, "w:gz") as archive:
        archive.add(installer, "Fuzukue-v3/Install.sh")
    digest = hashlib.sha256(payload.read_bytes()).hexdigest()
    (home / "SHA256SUMS").write_text(f"{digest}  {payload.name}\n")
    repo = {"full_name": "momota1029/fuzukue"}
    commit = "a" * 40
    (home / "BUILD").write_text(f"2 {commit}\n")
    (home / "runs").write_text(json.dumps({"workflow_runs": [dict(
        id=2, head_sha=commit, repository=repo, head_repository=repo,
        path=".github/workflows/v3-demo.yml", head_branch="main",
        event="workflow_dispatch", status="completed", conclusion="success",
    )]}))

    # No fallback to the user's gh or curl on PATH. Only the commands used
    # by the mock and the Linux wait/installation scripts are available.
    tools = home / ".local/bin"
    for name in "bash cat cp dirname gzip mktemp readlink rm rmdir sha256sum sleep tar uname".split():
        (tools / name).symlink_to(Path("/usr/bin") / name)
    gh = tools / "gh"
    gh.write_text(r'''#!/bin/bash
set -eu
[[ "$PWD" == "$HOME"/tmp/* ]]
if [[ $1 == api && $2 == --hostname && $3 == github.com ]]; then
    cat "$HOME/runs"
    exit
fi
[[ "$1 $2 $3 $4 $5 $6" == "run download 2 --repo momota1029/fuzukue --name" ]]
[[ $8 == --dir && $9 == "$PWD" ]]
case $7 in
    verified-desktop) cp "$HOME/BUILD" "$HOME/SHA256SUMS" . ;;
    preview-linux) cp "$HOME/fuzukue-v3-wsl-x64.tar.gz" . ;;
    *) exit 1 ;;
esac
''')
    gh.chmod(0o700)
    return {
        "PATH": str(tools), "TMPDIR": str(scratch), "FUZUKUE_SUPERVISOR_PID": "",
        # A misplaced click on the release channel must not reach GitHub.
        "https_proxy": "http://127.0.0.1:65536", "no_proxy": "", "NO_PROXY": "",
    }


def exercise_update(home, profile, start):
    def pixel(x, y):
        return sp.check_output([
            "import", "-window", "root", "-crop", f"1x1+{x}+{y}", "-depth", "8", "rgb:-"
        ])

    def open_settings():
        click(1238, 20)
        # The verified payload exists before the old executable has been hashed.
        wait(lambda: max(pixel(899, 360)) < 100, "close-all button", timeout=30)

    def blocked():
        wait(lambda: pixel(936, 107) == bytes.fromhex("fff4dc"), "update warning")

    wait(first_project_frame, "first update frame", timeout=90)
    wait(lambda: list((home / "tmp").glob("fuzukue-update-*/payload")),
         "development update not ready (build with FUZUKUE_BUILD_ID=1)", timeout=30)
    time.sleep(1.5 * PACE)
    draft = "更新前に残した未送信のメモ"
    click(26, 842)
    key("Control_L", "l", delay=0.6)
    paste(draft)
    open_settings()
    shot("update-ready")
    apply = (950, 368)
    click(*apply)
    blocked()
    shot("update-unsent")
    log = profile / "desktop-update.log"
    assert not log.exists() and not (home / "installed").exists()
    def ask_from_another_window(expect_exit):
        # On the same disposable display, the most recent window is on top.
        before = set((home / "tmp").glob("fuzukue-update-*/payload"))
        other = start()
        try:
            wait(lambda: set((home / "tmp").glob("fuzukue-update-*/payload")) - before,
                 "second window download", timeout=30)
            time.sleep(1.5 * PACE)
            open_settings()
            click(*apply)
            if expect_exit:
                assert client.wait(timeout=15 * PACE) == 0
            else:
                blocked()
                shot("update-peer-blocked")
                assert other.poll() is None and not log.exists()
                click(1337, 20)  # normal close affects only this window
            assert other.wait(timeout=15 * PACE) == 0
        finally:
            if other.poll() is None:
                other.terminate()
                other.wait(timeout=5)

    ask_from_another_window(False)
    assert client.poll() is None and not log.exists()
    click(1027, 107)  # close the warning, not the window
    click(26, 842)
    key("Control_L", "l", delay=0.6)
    sp.run(["xsel", "-ib"], input=b"waiting for draft", check=True)
    key("Control_L", "a")
    key("Control_L", "c", delay=0.45)
    assert sp.check_output(["xsel", "-ob"]).decode() == draft
    key("BackSpace")
    click(1238, 20)
    time.sleep(0.8 * PACE)
    ask_from_another_window(True)
    # The detached updater outlives the client, so wait for its cleanup too.
    deadline = time.monotonic() + 35
    while list((home / "tmp").glob("fuzukue-update-*")):
        assert time.monotonic() < deadline, log.read_text() if log.exists() else "no updater"
        time.sleep(0.1)
    marker = home / "installed"
    assert marker.exists() and marker.read_text() == "applied\n", log.read_text()
    print("v3 update: unsent draft preserved and offline installer ran once after exit")


def mock_github(directory):
    # Never consult the user's credentials or write to GitHub in a UI test.
    source = ROOT / "crates/fuzukue/src/v3"
    mock = directory / "offline"
    mock.mkdir()
    cli = mock / "gh"
    cli.write_bytes((source / "tests/mock-gh.py").read_bytes())
    cli.chmod(0o700)
    (mock / "mode").write_text("ok")
    files = [
        (p.name, p.read_text())
        for p in [source / "studio.yu", *(source / "apps").glob("*.yu")]
    ]
    if os.environ.get("V3_SHOT_SKILLS"):
        for name in ("manuscript", "writing", "research", "book", "reading"):
            key = f"v3-{name}"
            guide = f"---\nname: {key}\ndescription: Test\n---\n\n# 手引き\n\n根拠と観察を区別する。\n"
            files.append((f"skills/{key}/SKILL.md", guide))
    (mock / "starters").write_text(json.dumps(files))
    (mock / "python3").symlink_to(sys.executable)
    env = {"PATH": str(mock)}
    if os.environ.get("V3_SHOT_SKILLS") == "local":
        checkout = directory / "apps-src"
        for name, content in files:
            path = checkout / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)
        env["FUZUKUE_APPS_DIR"] = str(checkout)
    return env


def exercise_starters(api, directory):
    def writes():
        calls = (directory / "offline/calls").read_text().splitlines()
        return [json.loads(line)[1] for line in calls if json.loads(line)[0] == "POST"]

    def current():
        return api("sync", "snapshot", file=PAPER, app_id="studio")

    before = (directory / "papers" / PAPER).read_text()
    path = directory / "local/starter-links.json"
    skills = os.environ.get("V3_SHOT_SKILLS")
    time.sleep(5)
    if skills == "local":
        click(1147, 842)  # notes
        time.sleep(1)
        shot("before")
        app = directory / "apps-src/studio.yu"
        source = app.read_text()
        assert "# メモ" in source
        app.write_text(source.replace("# メモ", "# 推敲の記録"))
        time.sleep(2.4)
        shot("reloaded")
        assert current()["source"] == before
    click(198, 842)
    time.sleep(0.75)
    shot("apps")
    click(82, 764)
    time.sleep(1.8)
    shot("check")
    assert not path.exists() and not writes()
    if skills == "issue":
        click(363, 579)  # 本体に Issue を送る
        time.sleep(1)
        shot("core-issue")
        assert not writes() and current()["source"] == before
        print("v3 desktop: core issue form opened without publishing")
        return
    click(313, 478)  # 公開 Fork を作成して連携 (offline fixture)
    if os.environ.get("V3_SHOT_SKILLS"):
        time.sleep(1.5)
        shot("link-result")
    wait(path.exists, "starter apps linked")
    time.sleep(0.7)
    shot("linked")
    linked = json.loads(path.read_text())
    assert [e["file"] for e in linked] == [
        "studio.yu",
        "reading.yu",
        "book.yu",
        "research.yu",
    ]
    assert all(e["fork"]["slug"] == "me/fuzukue-apps" for e in linked)
    assert writes() == ["/forks"]
    click(1007, 64)
    time.sleep(0.7)
    key("Control_L", "l", delay=1)
    if skills != "local":
        request_review(directory)
    click(399, 828)
    paste("/skill 執筆 追記 例には等号成立の条件も添える。" if skills else "「校正待ち」を「確認待ち」に置換")
    key("Control_L", "Return")
    if skills == "local":
        path = directory / "apps-src/skills/v3-writing/SKILL.md"
        wait(lambda: "等号成立" in path.read_text(), "automatic skill edit")
        wait(lambda: any(t["phase"] == "done" for t in current()["chat"]), "skill receipt")
        turn = current()["chat"][-1]
        assert turn["permission"] == "accept_edits" and turn["skill_edit"] == "writing"
        assert path.read_text().count("等号成立") == 1
        assert not (directory / "local/skills/v3-writing/SKILL.md").exists()
        assert current()["source"] == before and writes() == ["/forks"]
        time.sleep(1.1)
        shot("skill-saved")
        print("v3 desktop: skill written once to checkout, manuscript preserved")
        return
    wait(lambda: any(t["phase"] == "proposed" for t in current()["chat"]), "proposal")
    assert current()["chat"][-1]["permission"] == "confirm"
    time.sleep(1.1)
    shot("chat")
    click(641, 242)
    time.sleep(0.85)
    shot("change")
    if skills:
        assert current()["chat"][-1]["skill_edit"] == "writing"
        assert current()["source"] == before
        assert not (directory / "local/skills/v3-writing/SKILL.md").exists()
        if skills == "apply":
            click(912, 122)
            path = directory / "local/skills/v3-writing/SKILL.md"
            wait(lambda: path.exists() and "等号成立" in path.read_text(), "local skill")
            assert current()["source"] == before
            shot("skill-saved")
            assert writes() == ["/forks"]
            print("v3 desktop: local skill approved, manuscript preserved")
            return
    click(818, 122)
    time.sleep(0.85)
    shot("draft-pr")
    assert not list((directory / "local/enabled").glob("*.yu"))
    assert current()["source"] == before and writes() == ["/forks"]
    print("v3 desktop: four built-ins linked with one mocked fork, no publication")


def exercise_versions(api, address, directory, previous):
    """Two native clients, distinct profiles, one server and one paper."""

    def state():
        return api("sync", "snapshot", file=PAPER, app_id="studio")

    def select_source(expected):
        click(398, 265)
        key("Control_L", "a")
        sp.run(["xsel", "-ib"], input=b"unconfirmed", check=True)
        key("Control_L", "c", delay=0.38)
        assert sp.check_output(["xsel", "-ob"]).decode() == expected

    time.sleep(5)
    original = state()["source"]
    initial = original.replace("成田てみ", "新しい端末")
    revised = initial.replace("半分", "二分の一")
    assert original != initial != revised
    click(870, 64)
    time.sleep(1)
    select_source(original)
    paste(initial)
    wait(lambda: state()["source"] == initial, "current client saved")
    click(1145, 842)
    time.sleep(0.6)
    click(1160, 158)
    note = "図の根拠\n補題の位置"
    paste(note)
    wait(lambda: state()["app"] == [note, "0"], "current app saved")
    shot("current")
    home = directory / "previous"
    home.mkdir()
    other = sp.Popen(
        [
            previous,
            "--connect",
            f"{address[0]}:{address[1]}",
            "--profile",
            home / "profile",
            "--file",
            PAPER,
        ],
        env={**os.environ, "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")},
    )
    try:
        time.sleep(5)
        assert other.poll() is None
        click(870, 64)
        time.sleep(1)
        select_source(initial)
        paste(revised)
        wait(lambda: state()["source"] == revised, "previous client saved")
        click(1145, 842)
        time.sleep(0.7)
        click(1100, 371)
        wait(lambda: state()["app"] == [note, "1"], "previous app preserved note")
        shot("previous")
        assert other.poll() is None
        click(1338, 20)
        assert other.wait(timeout=8) == 0
    finally:
        if other.poll() is None:
            other.terminate()
            other.wait(timeout=5)
    time.sleep(1.4)
    shot("resumed")
    select_source(revised)
    click(1100, 371)
    wait(lambda: state()["app"] == [note, "2"], "current app received peer update")
    assert state()["source"] == revised
    shot("synced")
    print("v3 desktop: old and new clients shared manuscript and notes concurrently")


def exercise_tabs(api, directory):
    def current():
        return api("sync", "snapshot", file=PAPER, app_id="studio")

    before = (directory / "papers" / PAPER).read_text()
    time.sleep(5)
    click(432, 414)
    time.sleep(0.6)
    shot("heading-caret")
    paste("題A")
    wait(lambda: "折り目題Aを数える" in current()["source"], "heading edit")
    shot("heading-edited")
    key("Control_L", "z")
    wait(lambda: current()["source"] == before, "heading undo")
    time.sleep(0.65)
    click(190, 64)
    time.sleep(0.5)
    click(103, 103)
    wait(lambda: bool(api("list", "files")["drafts"]), "new draft")
    (draft,) = api("list", "files")["drafts"]

    def saved():
        return api("sync", "snapshot", file=draft)["source"]

    time.sleep(1.2)
    shot("created")
    updated = saved().replace("ここから書き始めよう。", "新月の夜に空を見た。")
    assert "新月の夜" in updated
    click(870, 64)
    time.sleep(0.8)
    click(430, 265)
    key("Control_L", "a")
    paste(updated)
    wait(lambda: saved() == updated, "draft autosave")
    time.sleep(0.65)
    click(870, 64)
    time.sleep(0.7)
    click(912, 64)
    time.sleep(0.8)
    shot("draft")
    click(195, 194)
    time.sleep(3.8)
    shot("closed")
    assert saved() == updated
    click(192, 110)
    time.sleep(0.6)
    shot("history")
    click(80, 150)
    time.sleep(1.2)
    shot("reopened")
    key("Control_L", "s", delay=0.85)
    click(350, 262)
    time.sleep(0.75)

    def submit_name(name):
        click(617, 546)
        key("Control_L", "a")
        paste(name)
        key("Return", delay=0.9)

    submit_name(PAPER)
    shot("collision")
    assert current()["source"] == before and saved() == updated
    submit_name("月の本")
    wait(lambda: not api("list", "files")["drafts"], "draft promoted")
    named = directory / "papers" / "月の本.yu"
    assert named.read_text() == updated
    time.sleep(0.8)
    shot("named")
    # Close during the typing debounce. Verify the tab actually switched by
    # reading the next editor, then undo the close and check the saved text.
    click(870, 64)
    time.sleep(0.8)
    click(430, 265)
    key("Control_L", "a")
    final = updated.replace("新月", "満月")
    sp.run(["xsel", "-ib"], input=final.encode(), check=True)
    key("Control_L", "v", delay=0.03)
    key("Control_L", "w")
    wait(lambda: named.read_text() == final, "save before close")
    time.sleep(1.8)
    shot("closed-after-typing")

    def clipboard_source():
        click(450, 259)
        key("Control_L", "a")
        key("Control_L", "c", delay=0.5)
        return sp.check_output(["xsel", "-ob"]).decode()

    previous = clipboard_source()
    assert previous == before, repr(previous)
    key("Control_L", "Shift_L", "t", delay=2)
    reopened = clipboard_source()
    assert reopened == final, repr(reopened)
    key("Left")
    click(870, 64)
    time.sleep(0.65)
    click(912, 64)
    time.sleep(1.35)
    shot("restored")
    assert named.read_text() == final
    click(129, 842)
    time.sleep(1.2)
    open_manuscript(named.name)
    shot("book")
    click(1245, 841)
    time.sleep(0.7)

    def notes():
        return api("sync", "snapshot", file=named.name, app_id="book")["app"]

    click(1132, 239)
    paste("常体。記号は序章とそろえる。")
    wait(lambda: len(notes()) == 11 and notes()[9].startswith("常体"), "book style")
    click(1130, 364)
    paste("一次関数は既習。符号が変わる所は式を一段展開する。")
    wait(
        lambda: len(notes()) == 11 and notes()[10].startswith("一次関数"), "book level"
    )
    assert notes()[9].startswith("常体")
    shot("style")
    click(164, 842)
    time.sleep(1.3)
    click(190, 64)
    time.sleep(0.5)
    click(103, 103)
    time.sleep(1.7)
    shot("research-start")
    draft = api("list", "files")["drafts"][0]

    def notes_now():
        return api("sync", "snapshot", file=draft, app_id="research")["source"]

    first = notes_now()
    assert "研究ノート" in first
    paste("仮説　厚さの誤差は折るたびに二倍になる。")
    key("Control_L", "Return")
    wait(lambda: "厚さの誤差" in notes_now(), "journal append")
    time.sleep(0.95)
    second = notes_now()
    paste("観察　同じ紙を二回折ったとき、厚さは元の四倍だった。")
    key("Control_L", "Return")
    wait(lambda: "厚さは元の四倍" in notes_now(), "second entry")
    time.sleep(1.2)
    shot("research-records")
    click(1100, 795)
    time.sleep(1.2)
    shot("research-paper")
    click(1255, 795)
    wait(lambda: notes_now() == second, "undo last entry")
    time.sleep(1)
    shot("research-restored")
    click(1255, 795)
    wait(lambda: notes_now() == first, "undo first entry")
    print(
        "v3 desktop: heading, undo, closing, autosave, restoring, naming and journal entries passed"
    )


def exercise_bottom_tabs(primary, second, source, target):
    initial = source.read_bytes(), target.read_bytes()
    time.sleep(4)
    shot("windows")
    for start, end in [(222, 164), (1050, 1170)]:
        move(start, 440)
        mouse(True)
        move(end, 440)
        mouse(False)
    move(458, 355)
    shot("compact")
    click(127, 840)
    shot("overflow")
    click(55, 690)  # Book, hidden in the compact tab strip
    time.sleep(1)
    shot("book-tabs")
    with helpers["client"](second) as wsl:
        click(148, 64)
        shot("new-menu")
        # The selected row sits just below the popup. Its pixels, including
        # the filename and background, must stay put when the menu opens.
        row = "[165x40+10+174]"
        sp.run(
            [
                "compare",
                "-metric",
                "AE",
                str(OUT / "book-tabs.png") + row,
                str(OUT / "new-menu.png") + row,
                "null:",
            ],
            check=True,
            stderr=sp.PIPE,
        )
        key("Escape")
        click(148, 64)
        click(434, 95)
        assert not primary("list", "files")["drafts"]
        assert not wsl("list", "files")["drafts"]
        click(148, 64)
        click(82, 103)
        wait(lambda: len(primary("list", "files")["drafts"]) == 1, "draft on Windows")
        (book,) = primary("list", "files")["drafts"]
        assert not wsl("list", "files")["drafts"]
        time.sleep(2)
        shot("book-draft")
        click(1300, 841)
        shot("more-panels")
        click(1191, 770)  # Writing style, beyond the visible Inbox slots
        shot("selected-panel")

        # Both locations share the same native window.
        def on(server):
            tree = sp.check_output(["xwininfo", "-tree", "-root"])
            assert tree.count(b"fuzukue  /  ") == 1
            return b"fuzukue  /  " + server.encode() in tree

        assert on("Windows")
        # Save the untitled manuscript to WSL. No file is sent until Save.
        text = primary("sync", "snapshot", file=book)["source"]
        copy = target.parent.parent / "月の本.yu"
        key("Control_L", "s", delay=0.85)
        click(375, 228)
        time.sleep(0.7)
        click(370, 296)
        time.sleep(0.7)
        click(617, 546)
        key("Control_L", "a")
        paste(copy.stem)
        shot("save-on-wsl")
        assert not copy.exists()
        key("Return", delay=0.9)
        wait(lambda: copy.is_file() and on("WSL"), "open saved WSL copy")
        assert copy.read_text() == text
        assert primary("list", "files")["drafts"] == [book]
        assert not (source.parent / copy.name).exists()
        shot("wsl-copy")
        click(47, 194)
        wait(lambda: on("Windows"), "back to the Windows manuscript")
        click(26, 842)
        time.sleep(1)
        previous = primary("list", "files")["threads"]
        count = len(wsl("list", "files")["threads"])
        click(148, 64)
        shot("thread-locations")
        click(82, 166)
        wait(lambda: len(wsl("list", "files")["threads"]) == count + 1, "thread on WSL")
        assert primary("list", "files")["threads"] == previous
        assert on("WSL")
        shot("thread-created")
        click(58, 842)
        time.sleep(1)
        assert on("WSL")
        click(148, 64)
        click(82, 130)
        wait(lambda: len(primary("list", "files")["drafts"]) == 2, "slides on Windows")
        (draft,) = set(primary("list", "files")["drafts"]) - {book}
        assert "write_presentation" in primary("sync", "snapshot", file=draft)["source"]
        assert not wsl("list", "files")["drafts"]
        assert on("Windows")
        time.sleep(1)
        shot("slide-created")
    print(
        "v3 bottom tabs: popup, Windows drafts, Save As on WSL and thread location passed"
    )
    assert (source.read_bytes(), target.read_bytes()) == initial


def exercise_mixed(source, other):
    def on(server):
        tree = sp.check_output(["xwininfo", "-tree", "-root"])
        assert tree.count(b"fuzukue  /  ") == 1
        return b"fuzukue  /  " + server.encode() in tree

    def selected_text():
        sp.run(["xsel", "-ib"], input=b"waiting for editor", check=True)
        key("Control_L", "a")
        key("Control_L", "c", delay=0.45)
        return sp.check_output(["xsel", "-ob"]).decode()

    def source_is_ready():
        click(430, 265)
        return selected_text() == peer

    time.sleep(4)
    original, peer = source.read_text(), other.read_text()
    assert original != peer and source.name == other.name
    shot("startup")
    open_manuscript(PAPER, peer=True)
    wait(lambda: on("WSL"), "WSL in the same window")
    time.sleep(3.5)
    shot("same-name")
    key("Control_L", "l")
    paste("WSL の未送信メモ")
    click(76, 150)
    wait(lambda: on("Windows"), "select Windows tab")
    key("Control_L", "l")
    paste("Windows の未送信メモ")
    click(75, 194)
    wait(lambda: on("WSL"), "return to WSL")
    shot("unsent")
    key("Control_L", "l")
    assert selected_text() == "WSL の未送信メモ"
    key("Escape", delay=0.65)
    click(870, 64)
    time.sleep(1.1)
    wait(source_is_ready, "selected the peer's source")
    updated = peer.replace("WSL サーバーの原稿", "WSL の編集")
    assert updated != peer
    sp.run(["xsel", "-ib"], input=updated.encode(), check=True)
    move(80, 150)
    key("Control_L", "v", delay=0.02)
    mouse(True)
    mouse(False)
    wait(lambda: on("Windows"), "switch before debounce")
    wait(lambda: other.read_text() == updated, "autosave background document")
    assert source.read_text() == original
    key("Control_L", "l")
    assert selected_text() == "Windows の未送信メモ"
    key("Escape", delay=0.55)
    click(80, 194)
    wait(lambda: on("WSL"), "return to peer editor")
    click(430, 265)
    key("Control_L", "z")
    wait(lambda: other.read_text() == peer, "undo on original server")
    click(80, 150)
    wait(lambda: on("Windows"), "select same name")
    click(197, 194)  # Close the other desk's current tab.
    shot("peer-closed")
    assert on("Windows")
    key("Control_L", "Shift_L", "t", delay=1.5)
    wait(lambda: on("WSL"), "reopen peer from primary")
    wait(source_is_ready, "restored the peer's source")
    key("Left")
    shot("reopened")
    # A pending local comment on a hidden tab vetoes closing the whole
    # workspace. The tab that needs attention should become visible.
    click(912, 64)
    time.sleep(1.3)
    click(432, 414)
    key("Shift_L", "Right")
    key("Control_L", "m")
    paste("WSL のコメントを書きかけ")
    shot("editing-comment")
    click(80, 150)
    wait(lambda: on("Windows"), "switch away from unfinished comment")
    click(1336, 20)
    wait(lambda: on("WSL"), "focused blocked tab")
    shot("pending")
    click(1135, 338)  # Cancel this test comment.
    key("Control_L", "w")
    wait(lambda: on("Windows"), "close the last WSL tab")
    key("Control_L", "Shift_L", "t", delay=1.5)
    wait(lambda: on("WSL"), "undo close across locations")
    assert source.read_text() == original and other.read_text() == peer
    # Each server has a root dialogue with exactly the same protocol key.
    click(26, 842)
    time.sleep(1.2)
    click(415, 828)
    paste("WSL の独立した対話")
    click(70, 150)
    wait(lambda: on("Windows"), "primary dialogue")
    time.sleep(0.8)
    click(415, 828)
    paste("Windows の独立した対話")
    shot("threads")
    key("Control_L", "w")
    wait(lambda: on("WSL"), "move to the next open dialogue")
    click(415, 828)
    assert selected_text() == "WSL の独立した対話"
    key("Control_L", "Shift_L", "t", delay=1.2)
    wait(lambda: on("Windows"), "restore primary dialogue")
    click(415, 828)
    assert selected_text() == "Windows の独立した対話"
    print(
        "v3 mixed tabs: one window, same names, chat drafts, background save, undo, close guard and reopen passed"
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
    click(970, 181)  # Advanced keeps existing hand-written conditions editable.
    click(978, 300)
    time.sleep(0.6)
    condition = "論文の推敲や表現の調整をするとき"
    paste(condition)
    click(715, 430)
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


def exercise_models(addr, settings):
    time.sleep(5 * PACE)
    click(1237, 20)
    time.sleep(0.5)
    click(458, 121)
    time.sleep(1.2 * PACE)
    shot("models-default", delay=1.)
    model_y, rule_y = 344, 543
    click(855, model_y)
    click(380, model_y + 71)  # General
    click(940, model_y)
    click(930, model_y + 69)  # Medium
    click(953, 409)  # Add a rule
    click(350, rule_y)
    click(290, rule_y + 148)  # Book
    click(575, rule_y)
    shot("models-task")
    click(411, rule_y + 177)  # Revision
    click(814, rule_y)
    click(644, rule_y + 63)  # Editor
    click(925, rule_y)
    shot("models-effort")
    click(899, rule_y + 92)  # High
    click(980, 830)
    expected = {
        "default": "model-general",
        "effort": "medium",
        "rules": [
            {
                "app": "book",
                "condition": "推敲",
                "model": "model-editor",
                "effort": "high",
            }
        ],
    }
    wait(
        lambda: settings(addr, op="model_preferences")["models"] == expected,
        "model selection",
    )
    shot("models-saved")
    click(810, rule_y)
    click(655, rule_y + 36)  # Changing the model resets its effort.
    click(979, 830)
    rule = expected["rules"][0]
    rule.update(model="model-general")
    del rule["effort"]
    wait(
        lambda: settings(addr, op="model_preferences")["models"] == expected,
        "reset reasoning level",
    )
    print("v3 model menus: task, model, effort and changing model passed")


def exercise_chat(folder):
    """Exercise the installed launcher and actual CLI, with a local fake Responses API."""
    global client
    fixture = runpy.run_path(str(ROOT / "scripts/test-v3-codex-mcp.py"))
    data = folder / "data"
    linux = data / "linux"
    linux.mkdir(parents=True)
    # The private startup line is deleted as soon as the launcher reads
    # it. Observe the public address passed to the actual client instead.
    ready = folder / "address"
    launcher = linux / "fuzukue-v3-client"
    binary = str(Path(os.environ["V3CLIENT"]).resolve())
    launcher.write_text(
        "#!/usr/bin/env python3\nimport os, sys\nfrom pathlib import Path\n"
        f"if '--connect' in sys.argv: Path({str(ready)!r}).write_text(sys.argv[sys.argv.index('--connect')+1])\n"
        f"os.execv({binary!r}, [{binary!r}, *sys.argv[1:]])\n"
    )
    launcher.chmod(0o700)
    for name, variable in (
        ("fuzukue-v3-server", "V3SERVER"),
        ("yumark-app", "FUZUKUE_YUMARK_APP"),
        ("yumark_canvas", "FUZUKUE_YUMARK_CANVAS"),
    ):
        (linux / name).symlink_to(Path(os.environ[variable]).resolve())
    (data / "fonts").symlink_to(Path(os.environ["YUMARK_FONTS"]).resolve())
    for name in ["yumark_structure", "yumark_slides"]:
        example = data / "examples" / name / "main.yu"
        example.parent.mkdir(parents=True)
        example.write_text(
            "-- "
            + fixture["MARKER"]
            + "\n"
            + (
                Path(os.environ["YULANG_DIR"]) / "examples" / name / "main.yu"
            ).read_text()
        )
    start = data / "scripts/start-v3-linux.sh"
    start.parent.mkdir()
    shutil.copyfile(ROOT / "scripts" / start.name, start)
    run = folder / "desk"
    with ThreadingHTTPServer(("127.0.0.1", 0), fixture["Model"]) as api:
        api.observed = []
        api.native = api.card_start = None
        thread = Thread(target=api.serve_forever, daemon=True)
        thread.start()
        try:
            env = fixture["fixture"](folder, api)
            for key_name in (
                "DISPLAY",
                "XAUTHORITY",
                "LIBGL_ALWAYS_SOFTWARE",
                "LD_LIBRARY_PATH",
            ):
                if key_name in os.environ:
                    env[key_name] = os.environ[key_name]
            env["FUZUKUE_V3_WSL_DEMO_ROOT"] = str(run)
            for demo in (False, True):
                with sp.Popen(["bash", start], env=env) as client:
                    try:
                        time.sleep(2.5)
                        shot("startup")
                        assert not list(run.glob(".listen.*"))
                        click(760 if demo else 852, 563)
                        wait(
                            lambda: (
                                ready.exists()
                                and ready.read_text().startswith("127.0.0.1:")
                            ),
                            "launcher did not start",
                        )
                        addr = ("127.0.0.1", int(ready.read_text().split(":")[-1]))
                        ready.unlink()
                        assert not list(run.glob(".listen.*"))
                        with helpers["client"](addr) as call:
                            assert call("list", "files")["demo"] == demo
                            time.sleep(4)
                            key("Control_L", "l", delay=1)
                            if not demo:
                                click(399, 828)
                                paste(fixture["PROMPT"])
                                key("Control_L", "Return")

                            def answered(call=call):
                                turns = call(
                                    "sync",
                                    "snapshot",
                                    file="原稿/数学/月までの距離.yu",
                                    app_id="studio",
                                )["chat"]
                                return (
                                    turns
                                    and turns[-1]["reply"] == fixture["REPLY"]
                                    and turns[-1]["demo"] is False
                                )

                            wait(answered, "missing Codex reply")
                            assert api.observed == [False, True], api.observed
                            time.sleep(1)
                            shot("reopened" if demo else "codex-chat")
                    finally:
                        client.terminate()
                        client.wait(timeout=8)
        finally:
            api.shutdown()
            thread.join()
    print("v3 launcher: Codex via loopback, MCP and shared chat history in demo passed")


with tempfile.TemporaryDirectory() as tmp:
    d = Path(tmp)
    if os.environ.get("V3_SHOT_CHAT") == "1":
        exercise_chat(d)
        sys.exit(0)
    remote_roots = os.environ.get("V3_SHOT_REMOTE_ROOTS")
    connections = os.environ.get("V3_SHOT_CONNECTIONS") or remote_roots
    development = os.environ.get("V3_SHOT_DEVELOPMENT")
    desktop_chat = os.environ.get("V3_SHOT_WORKSPACES")
    keys = (
        {}
        if connections or desktop_chat or os.environ.get("V3_SHOT_ROOTS") or os.environ.get("V3_SHOT_HOME")
        else None
    )
    login = os.environ.get("V3_SHOT_LOGIN")
    model_test = os.environ.get("V3_SHOT_MODELS") == "1"
    dock = os.environ.get("V3_SHOT_DOCK") == "1"
    mixed = os.environ.get("V3_SHOT_MIXED") == "1"
    multiple = (
        keys is not None or dock or mixed or os.environ.get("V3_SHOT_SERVERS") == "1"
    )
    if dock:
        with sp.Popen(
            [os.environ["V3CLIENT"], "--choose-chat", "offer-local"],
            env={**os.environ, "HOME": str(d)},
            stdout=sp.PIPE,
        ) as client:
            try:
                time.sleep(2 * PACE)
                shot("choice")
                click(596, 426)
                shot("paired")
                click(760, 605)
                assert (
                    client.communicate(timeout=4)[0].strip() == b"FUZUKUE_CHAT=demo+wsl"
                )
            finally:
                if client.poll() is None:
                    client.terminate()
    starters = os.environ.get("V3_SHOT_STARTERS") == "1"
    if not multiple and not model_test:
        check_templates(os.environ["V3SERVER"], d)
    root = d / ("documents" if model_test else "papers")
    root.mkdir()
    yu = Path(os.environ["YULANG_DIR"])
    for name, example in [(PAPER, "yumark_structure"), (SLIDES, "yumark_slides")]:
        (root / name).write_bytes((yu / "examples" / example / "main.yu").read_bytes())
    diagram = os.environ.get("V3_SHOT_SLOPED") or os.environ.get("V3_SHOT_DIAGRAM")
    pages = os.environ.get("V3_SHOT_PAGES") == "1"
    locate = os.environ.get("V3_SHOT_PAGES") == "locate"
    tex_sync = os.environ.get("V3_SHOT_TEX_SYNC") == "1"
    if tex_sync:
        tex_pair(root)
    if locate:
        (root / PAPER).write_text(locator_manuscript())
    if pages:
        (root / PAPER).write_text(continuous_manuscript())
    if diagram:
        # A self-contained test manuscript from test-jsclasses.py.
        (root / PAPER).write_bytes(Path(diagram).read_bytes())
    peer = nullcontext()
    if multiple:
        other = d / "second"
        target = other / "数学" / "月までの距離.yu"
        target.parent.mkdir(parents=True)
        target.write_text(
            (root / PAPER).read_text().replace("成田てみ", "WSL サーバーの原稿")
        )
        if mixed:
            (other / PAPER).write_bytes(target.read_bytes())
        (d / "lab" / "papers").mkdir(parents=True)
        (d / "lab" / "research").mkdir()
        (d / "lab" / "lean").mkdir()
        peer = helpers["server"](
            os.environ["V3SERVER"], other, d / "other-home", desktop=keys
        )
    if connections:
        tls = runpy.run_path(str(ROOT / "scripts/test-v3-tls.py"))
        identities = d / "test identities"
        sp.run(["bash", ROOT / "scripts/v3-identity.sh", identities], check=True)
        service = d / "tls"
        service.mkdir()
        options = ["--manage-workspaces", "--development"] if remote_roots else []
        peer = tls["listen"](os.environ["V3SERVER"], service, identities / "server", *options)
    project = os.environ.get("V3_SHOT_PROJECT")
    updates = os.environ.get("V3_SHOT_UPDATES")
    if updates == "ready":
        keys = {}  # Exercise the owned server's DesktopIdle check as well.
    if development == "team":
        dev = runpy.run_path(str(ROOT / "scripts/test-v3-office.py"))
        keys = {}
        primary = helpers["server"](
            os.environ["V3SERVER"], root, d / "home", desktop=keys, codex=team_fixture(d, root)
        )
    elif development in ("office-plus", "office-stop"):
        dev = runpy.run_path(str(ROOT / "scripts/test-v3-office.py"))
        os.environ["FUZUKUE_SERVER_CLAUDE"] = str(dev["fixture"](d))
        os.environ["FUZUKUE_SERVER_CODEX"] = str(d / "missing")
        keys = {}
        primary = helpers["server"](
            os.environ["V3SERVER"], root, d / "home", desktop=keys, agents=True
        )
    elif development in ("office", "hub"):
        dev = runpy.run_path(str(ROOT / "scripts/test-v3-office.py"))
        os.environ["FUZUKUE_SERVER_CLAUDE"] = str(dev["fixture"](d))
        os.environ["FUZUKUE_SERVER_CODEX"] = str(d / "missing")
        os.environ["CODEX_HOME"] = str(d / "codex-demo")
        sessions = Path(os.environ["CODEX_HOME"]) / "sessions/2026/10/18"
        sessions.mkdir(parents=True)
        with (sessions / "rollout-ui.jsonl").open("w") as log:
            for kind, text in [
                ("user_message", "数式の折り返しを調べて"),
                ("agent_message", "分数の前後で改行位置が変わる例を見つけたよ。次は最小例で確認しよう。"),
            ]:
                print(json.dumps(dict(type="event_msg", payload=dict(type=kind, message=text))), file=log)
        keys = {}
        (d / "worker").mkdir()
        fake = dev["git_fixture"](d / "worker", root)
        primary = helpers["server"](os.environ["V3SERVER"], root, d / "home", desktop=keys, codex=fake)
    elif development in ("router", "providers"):
        os.environ["OPENROUTER_API_KEY"] = "fixture-only"
        keys = {}
        (d / "home").mkdir(exist_ok=True)
        models = [
            dict(id=f"example/{slug}", name=name, input=i, output=o, context=n,
                 request=0., free=i == o == 0)
            for slug, name, i, o, n in [
                ("cedar", "Cedar 32B", .1, .35, 131072),
                ("cedar:free", "Cedar 32B (Free)", 0, 0, 65536),
                ("field", "Field", .5, 1.2, 131072),
                ("harbor", "Harbor Pro", 1.2, 3.4, 262144),
                ("lake", "Lake Mini", .05, .1, 32768),
                ("maple:free", "Maple (Free)", 0, 0, 65536),
            ]
        ]
        (d / "home/openrouter-models.json").write_text(json.dumps(dict(
            updated=int(time.time()), models=models
        )))
        primary = helpers["server"](os.environ["V3SERVER"], root, d / "home", desktop=keys, agents=True)
    elif development == "restricted":
        primary = helpers["server"](os.environ["V3SERVER"], root, d / "home")
    elif development == "agents":
        dev = runpy.run_path(str(ROOT / "scripts/test-v3-agents.py"))
        os.environ["FUZUKUE_SERVER_CLAUDE"] = str(d / "claude")
        keys = {}
        primary = helpers["server"](
            os.environ["V3SERVER"], root, d / "home", desktop=keys, codex=dev["fixture"](d, root)
        )
    elif development:
        dev = runpy.run_path(str(ROOT / "scripts/test-v3-development.py"))
        keys = {}
        primary = helpers["server"](
            os.environ["V3SERVER"], root, d / "home", desktop=keys, codex=dev["fixture"](d, root, unified=True)
        )
    elif project or desktop_chat:
        if keys is None:
            keys = {}
        fake = runpy.run_path(str(ROOT / "scripts/test-v3-project.py"))["fixture"](
            d, root
        )
        primary = helpers["server"](
            os.environ["V3SERVER"], root, d / "home", desktop=keys, codex=fake
        )
    elif model_test:
        models = runpy.run_path(str(ROOT / "scripts/test-v3-models.py"))
        _, fake = models["fixture"](d)
        primary = models["server"](os.environ["V3SERVER"], d, fake)
    else:
        primary = helpers["server"](
            os.environ["V3SERVER"], root, d / "home", desktop=keys
        )
    with (
        peer as second,
        primary as addr,
        helpers["client"](addr) as api,
    ):
        if development == "team":
            desk = dev["office"](api, keys)
            workspace = "原稿/example"
            agents = runpy.run_path(str(ROOT / "scripts/test-v3-agents.py"))
            agents["bind"](api, keys)
            api("rename_thread", "thread", file=":dialogue", previous="", title="計算エンジン")
            (d / "local").mkdir(exist_ok=True)
            (d / "local/chat-agent-defaults.json").write_text(json.dumps(dict(model="gpt-5.4")))
            (d / "local/chat-permissions.json").write_text('{"default":"auto"}')
            desk("budget", budget=dict(tokens=5000, hours=24, parallel=3))
            desk("remember", workspace=workspace, text="計算例は整数で示す。", skill=False)
            desk("enqueue", jobs=[
                dev["scoped"]("check", "docs", "説明書を検査"),
                dev["scoped"]("tests", "tests", "境界値テストを確認"),
                dev["job"]("heading", "見出しの表記を統一", agents=dict(front="planner")),
                dev["job"]("body", "本文を統一", agents=dict(front="planner")),
            ])
            dev["wait"](lambda: sum(j["needs_input"] for j in desk()["jobs"]) == 2, "two decisions")
        elif development in ("office-plus", "office-stop"):
            desk = dev["office"](api, keys)
            api("rename_thread", "thread", file=":dialogue", previous="", title="数式")
            (d / "local").mkdir(exist_ok=True)
            (d / "local/chat-agent-defaults.json").write_text(json.dumps(dict(model="claude:worker")))
            (d / "local/chat-permissions.json").write_text('{"default":"plan"}')
            space = (d / "home/space").read_text()
            office_pin = d / "local" / f"tabs-{space}.office.json"
        elif development in ("office", "hub"):
            desk = dev["office"](api, keys)
            job = dev["job"]
            api("rename_thread", "thread", file=":dialogue", previous="", title="数式")
            (d / "local").mkdir(exist_ok=True)
            (d / "local/chat-agent-defaults.json").write_text(json.dumps(dict(model="claude:worker")))
            scoped = dev["scoped"]
            desk("enqueue", jobs=[
                scoped("parser", "src/parser", "構文解析の改善"),
                scoped("math", "src/parser/math.rs", "数式の優先順位を修正"),
                scoped("help", "docs", "使い方の例を追加"),
                job("first", "数式のテストケースを追加", file=":dialogue"),
                job("review", "見出しの表記を統一", agents=dict(front="claude:sonnet")),
                job("waiting", "配布前の確認", after=["review"]),
            ])
        elif development == "agents":
            dev["bind"](api, keys)
            space = (d / "home/space").read_text()
            (d / "local").mkdir(exist_ok=True)
            choices = d / "local" / f"tabs-{space}.agents.json"
            common = d / "local/chat-agent-defaults.json"
            common.write_text(json.dumps(dict(
                front="claude:sonnet", front_effort="medium", model="gpt-5.4", workers=4,
                guidance="やさしく簡潔に。関連する不具合も調べて、大きな変更の前には相談して。",
                candidates=["claude:haiku"]
            )))
            (d / "local/chat-permissions.json").write_text('{"default":"auto"}')
        elif development in ("router", "providers"):
            token = next(iter(keys.values()))
            def router_state():
                return api("router", "router", file=":dialogue", key=token, action=dict(kind="status"))["state"]
            state = router_state()
            assert state["can_manage"] and len(state["models"]) == 6
            space = (d / "home/space").read_text()
            choices = d / "local" / f"tabs-{space}.agents.json"
        elif development == "restricted":
            assert api("list", "files")["chat_permissions"] is False
        elif development:
            dev["prepare"](api, keys, submit=False)
        if desktop_chat:
            register = runpy.run_path(str(ROOT / "scripts/test-v3-project.py"))["register"]
            local = d / "local-lab"
            local.mkdir()
            (local / "README.md").write_text("LOCAL-ONLY")
            (d / "lab/paper.tex").write_text("WORKSPACE-PRIVATE")
            for path in ["spec/yumark.md", "examples/README.md", "examples/yumark_article/main.yu"]:
                target = d / "yulang" / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes((yu / path).read_bytes())
            register(addr, keys, "lab", local)
            register(second, keys, "lab", d / "lab")
            register(second, keys, "yulang", d / "yulang")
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
        if connections:
            extras = ["--remember-start", "demo"]
        if dock or mixed or keys is not None:
            extras.extend(["--name", "WSL" if development else "Windows"])
        cli = mock_github(d) if starters or login else {}
        if locate and os.environ.get("V3_SHOT_REMOTE_PREVIEW") == "1":
            cli["FUZUKUE_YUMARK_CANVAS"] = ""
        if login:
            (d / "offline/mode").write_text("signed-out")
        # Earlier click scenarios exercise a saved, narrow sidebar.
        if not development:
            (d / "local").mkdir(exist_ok=True)
            (d / "local/desk-layout.json").write_text(json.dumps({"preferred": [222, 310], "invite": True}))

        if updates:
            # Exercise a managed installation in a disposable home.
            data = home / ".local/lib/fuzukue-v3" / ("0" * 64)
            (data / "linux").mkdir(parents=True)
            (data / "scripts").mkdir()
            (home / ".local/bin").mkdir()
            (home / ".local/bin/fuzukue").symlink_to(data / "scripts/start-v3-linux.sh")
            binary = data / "linux/fuzukue-v3-client"
            shutil.copy2(os.environ["V3CLIENT"], binary)
            os.environ["V3CLIENT"] = str(binary)
            if updates == "ready":
                (data / "scripts/start-v3-linux.sh").touch()
                cli.update(mock_update(home, d / "local"))
            else:
                (d / "local/disable-updates").touch()

        def start_client(resume=False):
            return sp.Popen(
                [
                    os.environ["V3CLIENT"],
                    "--profile",
                    d / "local",
                    "--connect",
                    f"{addr[0]}:{addr[1]}",
                    *extras,
                    *([] if resume or os.environ.get("V3_SHOT_HOME") else ["--file", PAPER]),
                ],
                env={
                    **os.environ,
                    **cli,
                    "FUZUKUE_YUMARK_EXAMPLES": str(
                        Path(os.environ["YULANG_DIR"]) / "examples"
                    )
                    if os.environ.get("V3_SHOT_HOME")
                    else "",
                    "FUZUKUE_DESKTOP": ";".join(
                        f"{addr}={k}" for addr, k in (keys or {}).items()
                    ),
                    "HOME": str(home),
                    "XDG_CONFIG_HOME": str(home / ".config"),
                },
            )
        client = start_client()
        try:
            if development:
                wait(first_project_frame, "first rendered dialogue workspace", timeout=90)
            if updates == "ready":
                exercise_update(home, d / "local", start_client)
            elif updates:
                time.sleep(4)
                click(1238, 20)
                time.sleep(1)
                shot("update-settings")
            elif connections:
                time.sleep(4)
                config = d / "local/connections.json"

                def settings():
                    return json.loads(config.read_text())

                def on(name):
                    tree = sp.check_output(["xwininfo", "-tree", "-root"])
                    return b"fuzukue  /  " + name.encode() in tree

                assert settings() == {"launch": "demo", "sites": []}
                click(1195, 20)
                shot("connections")
                click(426, 267)
                paste("HNO3")
                click(652, 267)
                address = f"{second[0]}:{second[1]}"
                paste(address)
                click(486, 309)
                paste(str(identities / "client"))
                click(960, 310)
                time.sleep(1.1)
                shot("connected")
                wait(lambda: len(settings()["sites"]) == 1, "saved server")
                assert settings()["sites"] == [
                    {"name": "HNO3", "address": address, "tls": str(identities / "client")}
                ]
                assert on("Windows")
                click(912, 222)
                wait(lambda: on("HNO3"), "activate new endpoint")
                shot("remote")
                if remote_roots:
                    (service / "fuzukue").mkdir()
                    click(623, 435)
                    time.sleep(1)
                    shot("remote-manager")
                    click(503, 308)
                    time.sleep(0.6)
                    click(892, 554)
                    def remote_list(**request):
                        return tls["rpc"](second, identities / "client-2", True, **request)
                    wait(lambda: remote_list().get("workspaces") == ["fuzukue"],
                         "register remote folder")
                    assert not api("list", "files").get("workspaces")
                    shot("remote-registered")
                    click(1006, 550)
                    click(195, 842)
                    click(34, 727)
                    time.sleep(1)
                    shot("remote-dev")
                    click(1122, 199)
                    shot("remote-choose")
                    click(350, 330)
                    time.sleep(0.5)
                    click(1028, 592)
                    wait(lambda: any(t.get("development") == ["fuzukue"]
                                     for t in remote_list()["threads"]), "use new remote folder")
                    shot("remote-selected")
                    print("remote workspace: register, second client, select in development passed")
                    sys.exit(0)
                click(535, 477)  # New document on the added server.
                wait(lambda: tls["rpc"](second, identities / "client", True)["drafts"],
                     "new draft belongs to the selected remote server")
                assert not api("list", "files")["drafts"]
                time.sleep(1)
                key("Control_L", "l")
                paste("途中のメモ")
                click(1195, 20)
                click(968, 222)
                click(947, 222)
                shot("unsent")
                assert on("HNO3") and len(settings()["sites"]) == 1
                key("Escape")
                key("Control_L", "l")
                key("Control_L", "a")
                key("Control_L", "c")
                assert sp.check_output(["xsel", "-ob"]).decode() == "途中のメモ"
                key("BackSpace")
                client.terminate()
                client.wait(timeout=5)
                saved = sp.check_output(
                    [os.environ["V3CLIENT"], "--profile", d / "local", "--choose-chat", "offer-local"],
                    timeout=6,
                )
                assert saved.strip() == b"FUZUKUE_CHAT=demo"
                # A temporarily unavailable identity leaves the local session
                # and saved site intact. Repair it and retry without restarting.
                saved_key = identities / "client/key.pem"
                saved_key.rename(identities / "held")
                client = start_client()
                time.sleep(4)
                assert on("Windows")
                click(1195, 20)
                shot("unavailable")
                assert len(settings()["sites"]) == 1
                (identities / "held").rename(saved_key)
                click(896, 222)
                time.sleep(1.5)
                shot("restored")
                click(912, 222)
                wait(lambda: on("HNO3"), "reopen restored endpoint")
                click(1195, 20)
                shot("remote-active")
                click(968, 222)
                shot("confirm")
                click(947, 222)
                wait(lambda: on("Windows") and not settings()["sites"], "remove active site")
                shot("removed")
                click(923, 387)
                wait(lambda: settings()["launch"] is None, "reset choice")
                print("v3 connections: add over mutual TLS, reopen, switch, remove, choose again passed")
            elif development == "team":
                time.sleep(2)
                click(26, 842)
                shot("team-chat", delay=1.5)
                click(730, 64)
                shot("team-start", delay=1.4)
                click(1110, 134)
                time.sleep(1.2 * PACE)
                goal = "[answer.py] 計算を 42 に修正して。\n変更点を報告して。"
                paste(goal)
                shot("team-intake", delay=1.4)
                click(441, 329)
                time.sleep(1.2 * PACE)
                click(277, 555)
                shot("team-goal", delay=1.4)
                assert not any(j["branch"] for j in desk()["jobs"]), "a preview never starts work"
                click(1110, 720)
                def ready_to_apply():
                    topics = [j for j in desk()["jobs"] if j["branch"]]
                    if not topics:
                        return False
                    assert len(topics) == 1 and topics[0]["status"] != "attention", topics
                    return topics[0]["can_integrate"]
                wait(ready_to_apply, "one topic for the entire multi-line goal", timeout=30)
                code = root / "example/answer.py"
                assert code.read_text() == "answer = 41\n"
                shot("team-goals", delay=3)
                click(992, 382)
                shot("team-activity", delay=1.4)
                click(1110, 382)
                shot("team-confirm", delay=1.4)
                assert code.read_text() == "answer = 41\n"
                click(1110, 382)
                wait(lambda: any(j["integrated"] for j in desk()["jobs"]), "explicit topic integration")
                assert code.read_text() == "answer = 42\n"
                assert json.loads((d / "local/chat-agent-defaults.json").read_text()) == {"model": "gpt-5.4"}
                shot("team-applied", delay=1.4)
                click(350, 174)
                time.sleep(1.2 * PACE)
                click(360, 391)
                paste("見出しは全角の数字で。")
                click(360, 577)
                paste("常体でそろえて。")
                shot("team-decisions", delay=1.8)
                click(1090, 242)
                wait(lambda: all(j["status"] == "done" for j in desk()["jobs"]), "resume both jobs")
                time.sleep(1.2 * PACE)
                click(476, 174)
                shot("team-memory", delay=2.8)
                click(1101, 514)
                shot("team-skill", delay=1.4)
                assert not any(n["skill"] for n in desk()["team"]["notes"]), "skill needs approval"
                click(1084, 412)
                wait(lambda: any(n["skill"] for n in desk()["team"]["notes"]), "approve a suggested skill")
                time.sleep(1.2 * PACE)
                click(602, 174)
                shot("team-budget", delay=1.4)
                checks = d / "limit-checks"
                assert not checks.exists(), "CLI usage checks must be opt-in"
                click(1072, 397)
                wait(lambda: desk()["team"]["codex"]["remaining"] == 21, "lowest Codex allowance")
                shot("team-limits", delay=2.7)
                click(999, 397)
                wait(lambda: len(checks.read_text().splitlines()) >= 2, "manual allowance update")
                time.sleep(1.2 * PACE)
                click(1108, 397)
                wait(lambda: not desk()["team"]["codex"]["enabled"], "disable CLI usage checks")
                time.sleep(1.2 * PACE)
                click(302, 571)
                key("Control_L", "a")
                paste("6000")
                time.sleep(1.2 * PACE)
                click(230, 611)
                wait(lambda: desk()["team"]["budget"]["tokens"] == 6000, "save local budget")
                time.sleep(1.2 * PACE)
                click(705, 174)
                shot("team-report", delay=1.8)
                print("team: single goal, topic review and apply, decisions, skill approval, budget, opt-in Codex limits and report passed")
            elif development == "office-stop":
                time.sleep(2 * PACE)
                click(26, 842)
                time.sleep(1.5 * PACE)
                (d / "hold").touch()
                desk("enqueue", jobs=[
                    dev["job"]("first", "数式の見出しをそろえて", file=":dialogue", held=True),
                    dev["job"]("second", "図の説明を追加して"),
                ])
                desk("change", id="first", change="cancel")
                desk("change", id="first", change="retry")

                def states():
                    return {job["id"]: job["status"] for job in desk()["jobs"]}

                wait(lambda: states() == {"first": "running", "second": "running"}, "two live jobs")
                # The board refreshes every six seconds while the dialogue is open.
                time.sleep(7)
                click(450, 826)
                draft = "見出しは章ごとに分けて"
                paste(draft)
                shot("office-stop", delay=1)
                click(945, 826)
                wait(lambda: states() == {"first": "cancelled", "second": "running"}, "stop displayed retry")
                (d / "go").touch()
                wait(lambda: states()["second"] == "done", "other job continues")
                shot("office-stopped", delay=1)
                click(450, 826)
                sp.run(["xsel", "-ib"], input=b"empty", check=True)
                key("Control_L", "a")
                key("Control_L", "c")
                assert sp.check_output(["xsel", "-ob"]).decode() == draft
                print("office: stop the displayed retry, keep its draft and finish the other job passed")
            elif development == "office-plus":
                def pinned():
                    return office_pin.exists() and json.loads(office_pin.read_text()) is True

                def choose_office():
                    click(224, 63)
                    time.sleep(.8 * PACE)
                    click(130, 135)
                    wait(pinned, "pin the front desk without creating a thread")
                    time.sleep(1.2 * PACE)

                time.sleep(2 * PACE)
                click(26, 842)
                time.sleep(1.5 * PACE)
                threads = api("list", "files")["threads"]
                assert not pinned()
                click(883, 776)
                shot("office-plus-text-permissions", delay=1.2)
                click(813, 740)
                key("Escape")
                assert json.loads((d / "local/chat-permissions.json").read_text()) == {"default": "plan"}
                click(421, 827)
                paste("対話の書きかけ")
                click(224, 63)
                shot("office-plus-menu", delay=1.2)
                click(130, 135)
                wait(pinned, "add the front desk from the dialogue menu")
                time.sleep(1.2 * PACE)
                request = "次の作業の進め方を整理して"
                paste("@数式 " + request)
                shot("office-plus-intake", delay=1.4)
                click(396, 326)
                shot("office-plus-plan", delay=1.5)
                # This reservation uses Claude alone until a Git worker is
                # assigned. Opening either menu must preserve the draft.
                click(503, 436)
                shot("office-plus-permissions", delay=1.2)
                key("Escape", delay=.5)
                click(660, 436)
                time.sleep(.7 * PACE)
                click(503, 436)
                shot("office-plus-git-permissions", delay=1.2)
                key("Escape", delay=.5)
                click(660, 436)
                assert json.loads((d / "local/chat-permissions.json").read_text()) == {"default": "plan"}
                click(87, 193)
                shot("office-plus-chat", delay=1.4)
                click(93, 150)
                shot("office-plus-resumed", delay=1.4)
                click(229, 150)
                wait(lambda: not pinned(), "unpin without archiving the chat")
                time.sleep(1.2 * PACE)
                choose_office()
                shot("office-plus-restored", delay=1.4)
                assert api("list", "files")["threads"] == threads and not desk()["jobs"]
                # The reviewed draft survives both navigation and unpinning.
                click(1239, 563)
                # Wait for the fixture's final write before deleting its temporary home.
                wait(lambda: any(j["file"] == ":dialogue" and request in j["message"]
                                 and j["status"] == "done" for j in desk()["jobs"]),
                     "complete the preserved request")
                assert len(api("list", "files")["threads"]) == len(threads)
                print("office-plus: pin, switch, resume, unpin, restore and submit without a folder passed")
            elif development == "hub":
                runpy.run_path(str(ROOT / "scripts/shot-v3-hub.py"))["exercise"](
                    desk, d, click, key, shot, wait, PACE)
            elif development == "office":
                time.sleep(2)
                key("Control_L", "Shift_L", "o", delay=1.2)
                paste("数式の状況は？\nYulang のビルド時間を計測して")
                shot("office-intake", delay=1.2)
                click(270, 334)
                shot("office-plan", delay=1.2)
                click(1110, 685)
                wait(lambda: any("Yulang" in j["message"] for j in desk()["jobs"]), "queued in the desktop")
                click(210, 62)
                shot("office-queue", delay=1.2)
                click(540, 62)
                shot("office-progress", delay=1.2)
                click(430, 62)
                shot("office-import", delay=1.2)
                click(1108, 252)
                shot("office-preview", delay=1.2)
                click(350, 241)
                wait(lambda: any(t["title"].startswith("Codex ·") for t in api("list", "files")["threads"]),
                     "explicit import")
                time.sleep(1.5 * PACE)
                key("Control_L", "Shift_L", "o", delay=1)
                click(320, 62)
                shot("office-branch", delay=1.2)
                click(1320, 63)
                click(1337, 20)
                time.sleep(.8 * PACE)
                assert client.poll() is None, "launcher must not kill an active reservation"
                (d / "worker/release").touch()
                assert client.wait(timeout=25 * PACE) == 0
                assert (d / "worker/board-数式の優先順位を修正").exists(), "overlapping job starts after release"
                assert all(j["status"] == "done" for j in desk()["jobs"] if j["id"] in ("parser", "math", "help"))
                print("office: intake, queue, claims, import and window-close drain passed")
            elif development == "agents":
                time.sleep(2)
                click(1238, 18)
                shot("agents-settings", delay=1.2)
                click(537, 244)
                time.sleep(1.8 * PACE)
                click(730, 472)
                shot("agents-defaults", delay=1.2)
                move(901, 655)
                for _ in range(6):
                    for pressed in (1, 0):
                        xt.XTestFakeButtonEvent(display, 5, pressed, 0)
                    x.XFlush(display)
                    time.sleep(.08 * PACE)
                shot("agents-review", delay=1.2)
                for _ in range(10):
                    for pressed in (1, 0):
                        xt.XTestFakeButtonEvent(display, 5, pressed, 0)
                    x.XFlush(display)
                    time.sleep(.05 * PACE)
                shot("agents-tools", delay=1.2)
                click(929, 796)
                wait(lambda: json.loads(common.read_text())["workers"] == 3, "save default roles")
                assert not choices.exists()
                click(1010, 65)
                click(26, 842)
                time.sleep(1.5)
                other_room = api("create_thread", "thread")["thread"]["key"]
                api("ask", "accepted", id="wait", message="別の実装を検証中",
                    agents=dict(model="worker", workers=1), **dev["bind"](api, keys, other_room))
                wait(lambda: (d / "started-別の実装を検証中").exists(), "background thread")
                click(745, 776)
                time.sleep(1.8 * PACE)
                click(696, 472)
                shot("agents-roles", delay=1.5)
                click(929, 796)
                shot("agents-saved", delay=1.2)
                wait(lambda: choices.is_file() and json.loads(choices.read_text())[":dialogue"]["workers"] == 2,
                     "save agent settings")
                assert json.loads(common.read_text())["workers"] == 3
                click(451, 826)
                paste("answer を 42 に直してテストし、README の説明もそろえて。")
                key("Control_L", "Return")
                def merged():
                    chat = api("sync", "snapshot", file=":dialogue")["chat"]
                    assert not chat or chat[-1]["phase"] != "failed", chat
                    return chat and chat[-1]["phase"] == "done"
                wait(merged, "front desk and Git integration", timeout=30)
                assert (root / "example/README.md").read_text() == "The answer is 42."
                shot("agents-merged", delay=1.6)
                api("cancel_turn", "accepted", file=other_room, id="wait", app_id="")
                helpers["until_complete"](api, "wait", other_room)
                click(745, 776)
                shot("agents-override", delay=1.6)
                click(437, 796)
                wait(lambda: not json.loads(choices.read_text()), "inherit agent defaults")
                assert json.loads(common.read_text())["workers"] == 3
                shot("agents-restored", delay=1.2)
                print("v3 agents: defaults, override, parallel merge and reset passed")
            elif development == "providers":
                common = d / "local/chat-agent-defaults.json"
                time.sleep(2 * PACE)
                click(1238, 18)
                time.sleep(.9 * PACE)
                click(487, 123)
                shot("providers-default", delay=1.5)
                click(740, 233)
                shot("providers-claude", delay=1.1)
                click(771, 294)
                shot("providers-draft", delay=1.6)
                assert not common.exists()
                click(939, 475)
                wait(lambda: common.is_file() and json.loads(common.read_text())["model"] == "claude:sonnet",
                     "Claude as default chat model")
                shot("providers-saved", delay=1.6)
                click(877, 228)
                shot("providers-router", delay=1.5)
                click(590, 206)
                shot("providers-choice", delay=1.6)
                assert json.loads(common.read_text())["model"] == "claude:sonnet"
                click(934, 464)
                wait(lambda: json.loads(common.read_text())["model"] == "openrouter:fuzukue/auto-cost",
                     "OpenRouter as default chat model")
                assert not choices.exists()
                settings = runpy.run_path(str(ROOT / "scripts/test-v3-models.py"))["settings"]
                assert not settings(addr)["models"]["default"]
                shot("providers-automatic", delay=1.5)
                print("providers: Claude and OpenRouter chat defaults, Codex policy preserved")
            elif development == "router":
                time.sleep(2 * PACE)
                click(1238, 18)
                shot("router-settings", delay=1.2)
                click(540, 284)
                shot("router-connection", delay=1.4)
                click(396, 353)
                paste("12.5")
                click(957, 404)
                wait(lambda: router_state()["monthly"] == 12.5, "monthly OpenRouter budget")
                key("Escape", delay=.6)
                click(1010, 65)
                click(26, 842)
                time.sleep(1.5 * PACE)
                click(745, 776)
                shot("router-roles", delay=1.2)
                click(668, 149)
                shot("router-models", delay=1.4)
                click(468, 277)
                paste("cedar")
                click(868, 277)
                shot("router-search", delay=1.0)
                click(392, 165)
                click(730, 370)
                paste("0.75")
                click(914, 295)
                click(969, 417)
                wait(lambda: router_state()["chat"] == .75 and router_state()["free_only"],
                     "per-chat OpenRouter budget and free policy")
                shot("router-chat", delay=1.0)
                click(480, 164)
                time.sleep(1.1 * PACE)
                click(988, 355)
                shot("router-selected", delay=1.6)
                click(630, 365)
                time.sleep(1.6 * PACE)
                click(676, 207)
                shot("router-automatic", delay=1.6)
                click(939, 607)
                wait(lambda: choices.is_file() and ":dialogue" in json.loads(choices.read_text()),
                     "save OpenRouter roles")
                choice = json.loads(choices.read_text())[":dialogue"]
                assert choice["front"] == "openrouter:example/cedar:free"
                assert choice["model"] == "openrouter:fuzukue/auto-speed"
                print("router: monthly and chat budgets, free filter, front and automatic worker passed")
            elif development == "restricted":
                record = d / "local/chat-permissions.json"
                time.sleep(2 * PACE)
                click(1238, 18)
                time.sleep(.9 * PACE)
                click(500, 183)
                shot("restricted-defaults", delay=1.2)
                click(552, 354)
                key("Escape")
                assert not record.exists(), "blocked server default must not be saved"
                click(1010, 65)
                click(26, 842)
                time.sleep(1.5 * PACE)
                click(883, 776)
                shot("restricted-chat", delay=1.2)
                click(813, 712)
                key("Escape")
                assert not record.exists(), "blocked chat override must not be saved"
                request_review(d)
                shot("restricted-confirm", delay=1.2)
                print("restricted: unavailable command modes leave settings unchanged")
            elif development == "defaults":
                exercise_permission_defaults(d, api)
            elif development == "local":
                time.sleep(2)
                click(27, 842)
                time.sleep(1)
                shot("dialogue-history")
                click(659, 62)
                shot("dialogue-folders")
                click(1163, 349)
                time.sleep(1)
                shot("dialogue-copy")
                click(1147, 425)
                time.sleep(.7)
                shot("dialogue-power")
                click(1195, 377)
                time.sleep(.75)
                shot("dialogue-pr")
                assert len(api("sync", "snapshot", file=":dialogue")["chat"]) == 1
                assert (d / "local/fuzukue-apps/studio.yu").is_file()
                assert (d / "local/local-apps.json").is_file()
                key("Control_L", "a")
                paste("執筆アプリのメモの見出しを「手元のメモ」に直して。公開はしないで。")
                key("Control_L", "Return")
                def edited_turn():
                    turns = api("sync", "snapshot", file=":dialogue")["chat"]
                    return len(turns)==2 and turns[-1]["phase"]=="done"
                wait(edited_turn, "edit a local app from the same dialogue")
                copy = d / "local/fuzukue-apps/studio.yu"
                assert "# 手元のメモ" in copy.read_text()
                time.sleep(1)
                shot("dialogue-local-edit")
                click(61, 841)
                time.sleep(2.5)
                click(1144, 839)
                time.sleep(.7)
                shot("dialogue-local-writer")
                click(1160, 175)
                paste("入力内容も残ることを確認")
                def memo():
                    return api("sync", "snapshot", file=PAPER, app_id="studio")["app"]
                wait(lambda: "入力内容も残ることを確認" in memo(), "save before app reload")
                saved = memo()
                copy.write_text(copy.read_text().replace("# 手元のメモ", "# 編集後のメモ"))
                time.sleep(2.8)
                shot("dialogue-reloaded")
                assert memo() == saved
                print("dialogue: local-only edits, PR draft and live reload with memo preserved passed")
            elif development:
                time.sleep(4)
                click(26, 842)  # Existing development history is in Dialogue.
                time.sleep(1.4)
                click(659, 62)  # Work folders
                time.sleep(1)
                click(883, 776)
                shot("development-permissions")
                choose_permission(d, 712, "auto")
                click(450, 826)
                hold = root / "example/hold"
                hold.touch()
                paste("answer が 42 を返すように直して検査して")
                key("Control_L", "Return", delay=1)
                wait(lambda: "answer.py が 41 を返すのを再現したよ。" in str(
                    api("sync", "snapshot", file=":dialogue")["chat"][-1].get("progress")
                ), "development preview")
                time.sleep(1)
                def dev_messages():
                    return api("sync", "snapshot", file=":dialogue")["chat"]

                def supplements():
                    history = dev_messages()
                    assert len(history) == 2
                    return [note["message"] for note in history[-1].get("supplements", [])]

                paste("受信拒否を再現")
                key("Control_L", "Return", delay=0.7)
                shot("development-rejected")
                assert not supplements()
                key("Control_L", "a")
                paste("結果をもう一度確認して")
                shot("development-send")
                click(1000, 826)  # Send stays to the right of Stop while composing.
                wait(lambda: supplements()==["結果をもう一度確認して"], "button steers active work")
                time.sleep(.6)
                click(450, 826)
                paste("検査結果をまとめて")
                key("Control_L", "Return", delay=0.5)
                wait(lambda: supplements()==["結果をもう一度確認して", "検査結果をまとめて"],
                     "keyboard steers same work")
                assert not (root / "notes/result.txt").exists()
                time.sleep(1)
                if development == "attachments":
                    image = d / "late.png"
                    image.write_bytes(base64.b64decode(helpers["PNG"]))
                    click(440, 828)
                    paste_image(image)
                    shot("development-paste")
                    assert not api("sync", "snapshot", file=":dialogue")["inbox"]
                    key("Control_L", "Return", delay=.8)
                    wait(lambda: len(supplements())==3, "file-only supplement")
                    snapshot = api("sync", "snapshot", file=":dialogue")
                    [item] = snapshot["inbox"]
                    assert item["mime"] == "image/png"
                    assert dev_messages()[-1]["supplements"][-1]["attachments"] == [item["name"]]
                    time.sleep(.7)
                    shot("development-attachment")
                shot("development-stream")
                # Hold the supplement button across completion. Releasing it on
                # the new Send button must never start another conversation turn.
                click(450, 826)
                paste("作業中だけの補足")
                move(1000, 826)
                mouse(True)
                hold.unlink()
                wait(lambda: (root / "notes/result.txt").exists(), "development turn")
                wait(lambda: dev_messages()[-1]["phase"]=="done", "same turn completed")
                time.sleep(1.2 * PACE)
                mouse(False)
                time.sleep(.8 * PACE)
                assert len(dev_messages()) == 2, "late supplement started a new turn"
                click(450, 826)
                key("Control_L", "a")
                key("BackSpace")
                assert all(text in dev_messages()[-1]["reply"] for text in supplements())
                time.sleep(1)
                shot("development")
                if development == "attachments":
                    print("dialogue: pasted image in same running task passed")
                    sys.exit(0)
                click(1096, 477)
                time.sleep(1)
                shot("development-diff")
                click(1021, 114)  # Back from the diff to this conversation.
                time.sleep(2)
                shot("development-chat")
                def folders_now():
                    threads = api("list", "files")["threads"]
                    assert len(threads) == 1
                    return threads[0].get("development")
                assert folders_now() == dev["folders"]
                click(1175, 570)
                wait(lambda: folders_now() == ["原稿/example"], "remove notes")
                time.sleep(.5)
                click(1176, 477)
                wait(lambda: folders_now() == [], "remove example")
                time.sleep(.6)
                shot("development-empty")
                click(1120, 219)
                time.sleep(1)
                shot("development-picker")
                click(601, 548)
                paste("原稿/example")
                key("Return", delay=0.8)
                wait(lambda: any(t.get("development") == ["原稿/example"]
                                 for t in api("list", "files")["threads"]), "select folder")
                time.sleep(.6)
                click(1176, 477)
                wait(lambda: folders_now() == [], "remove folder")
                assert len(dev_messages()) == 2
                print("dialogue: old history, edit, stream, live steering, diff and folder changes passed")
            elif desktop_chat:
                time.sleep(6)
                click(26, 842)
                time.sleep(1.7)
                shot("workspaces")
                request_review(d)
                click(455, 825)
                paste("desktop")
                key("Control_L", "Return", delay=2)
                time.sleep(1)
                shot("workspace-answer")
                turn = api("sync", "snapshot", file=":dialogue")["chat"][-1]
                assert turn["phase"] == "done" and len(turn["suggestions"]) == 2, turn
                assert all(s["project"] == "WSL:yulang" for s in turn["suggestions"])
                click(455, 825)
                paste("long task")
                key("Control_L", "Return", delay=1)
                shot("working")
                click(1004, 825)
                time.sleep(1.5)
                shot("stopped")
                turn = api("sync", "snapshot", file=":dialogue")["chat"][-1]
                assert turn["stopped"], turn
                target = d / "yulang/output.yu"
                open_suggestion(1)
                time.sleep(0.6)
                shot("review-peer")
                assert not target.exists()
                click(983, 116)
                wait(target.exists, "reviewed peer manuscript")
                assert "First lemma" in target.read_text() and not (local / "output.yu").exists()
                print("v3 desktop: registered workspaces, cross-server MCP and stopping passed")
            elif os.environ.get("V3_SHOT_HOME"):
                time.sleep(3)
                shot("home")
                click(639, 520)
                shot("templates")
                click(785, 296)
                time.sleep(0.6)
                click(601, 548)
                key("Control_L", "a")
                paste("原稿/" + PAPER)
                key("Return", delay=3.3)
                shot("template-file")
                click(61, 842)
                time.sleep(0.5)
                click(639, 520)
                time.sleep(0.8)
                click(890, 229)
                time.sleep(1.7)
                shot("sample")
                move(1046, 333)
                mouse(True)
                move(1046, 781)
                mouse(False)
                time.sleep(1.2)
                shot("sample-end")
                (draft,) = api("list", "files")["drafts"]
                assert (
                    "write_presentation"
                    in api("sync", "snapshot", file=draft, app_id="studio")["source"]
                )
                click(163, 842)
                time.sleep(1.6)
                shot("study")
                research = next(
                    t for t in api("list", "files")["threads"] if t.get("research")
                )
                paste("観察 A")
                key("Control_L", "Return", delay=1.25)
                (turn,) = api("sync", "snapshot", file=research["key"])["chat"]
                assert "journal" not in turn
                click(1121, 171)
                time.sleep(0.5)
                click(601, 548)
                key("Control_L", "a")
                paste("原稿/" + PAPER)
                key("Return", delay=1.1)
                shot("bound")
                click(515, 821)
                paste("仮説 B")
                key("Control_L", "Return", delay=1.7)
                shot("recorded")
                assert api("sync", "snapshot", file=research["key"])["chat"][-1][
                    "journal"
                ]
                click(1105, 268)
                time.sleep(1)
                assert (
                    "journal"
                    not in api("sync", "snapshot", file=research["key"])["chat"][-1]
                )
                click(26, 842)
                time.sleep(1)
                click(194, 150)
                time.sleep(1.1)
                assert next(
                    t
                    for t in api("list", "files")["threads"]
                    if t["key"] == ":dialogue"
                )["archived"]
                click(26, 842)
                time.sleep(1.1)
                shot("after-archive")
                assert next(
                    t
                    for t in api("list", "files")["threads"]
                    if t["key"] == ":dialogue"
                )["archived"]
            elif tex_sync:
                exercise_tex_sync(root)
            elif locate:
                exercise_locator(root / PAPER)
            elif pages:
                exercise_continuous(root / PAPER)
            elif diagram:
                time.sleep(4)
                page = api("sync", "snapshot", file=PAPER, app_id="studio")
                assert page["source"] == Path(diagram).read_text(encoding="utf8")
                shot("diagram")
                if os.environ.get("V3_SHOT_SLOPED"):
                    click(590, 307)
                    for _ in range(6):
                        key("Left", delay=0.09)
                    shot("diagram-formula")
                    key("2", delay=1.2)
                    key("Escape", delay=0.65)
                    shot("diagram-edited")
                    changed = api("sync", "snapshot", file=PAPER, app_id="studio")["source"]
                    expected = page["source"].replace("$ a+lambda $", "$2 a+lambda $", 1)
                    assert changed == expected != page["source"]
                    wait(lambda: (root / PAPER).read_text(encoding="utf8") == expected,
                         "the sloped formula was not saved")
                    assert Path(diagram).read_text(encoding="utf8") == page["source"]
                    print("diagram: edited one sloped formula and saved the working copy")
            elif os.environ.get("V3_SHOT_COMMENTS"):
                exercise_comments(api)
            elif os.environ.get("V3_SHOT_AUTO_APP"):
                exercise_automatic_app(api, d)
            elif os.environ.get("V3_SHOT_SCROLL"):
                exercise_scroll(api)
            elif project:
                exercise_project(api, d)
            elif keys is not None:
                folders = runpy.run_path(str(ROOT / "scripts/test-v3-folders.py"))
                with (
                    folders["client"](addr) as local,
                    folders["client"](second) as other_api,
                ):
                    exercise_roots(local, other_api, d)
            elif os.environ.get("V3_SHOT_APP_TABS"):
                exercise_app_tabs(api, d)
            elif login:
                exercise_login(d)
            elif os.environ.get("V3_SHOT_FILES"):
                exercise_attachments(api, d)
            elif model_test:
                exercise_models(addr, models["settings"])
            elif mixed:
                exercise_mixed(root / PAPER, other / PAPER)
            elif dock:
                exercise_bottom_tabs(api, second, root / PAPER, target)
            elif second:
                exercise_servers(addr, second, root / PAPER, target)
            elif previous := os.environ.get("V3_SHOT_PREVIOUS"):
                exercise_versions(api, addr, d, previous)
            elif starters:
                exercise_starters(api, d)
            elif os.environ.get("V3_SHOT_RESTORE_TABS"):
                time.sleep(4)
                click(190, 64)
                time.sleep(0.5)
                click(103, 103)
                wait(lambda: bool(api("list", "files")["drafts"]), "new draft")
                time.sleep(1.5)
                shot("tabs-before")
                client.terminate()
                client.wait(timeout=5)
                client = start_client(resume=True)
                time.sleep(4)
                shot("tabs-restored")
                # Compare the manuscript tabs including the selection.
                def strip(name):
                    return sp.check_output([
                        "convert", OUT / (name + ".png"), "-crop", "200x140+0+88", "rgb:-"
                    ])
                assert strip("tabs-before") == strip("tabs-restored"), "restored tabs"
            elif os.environ.get("V3_SHOT_TABS") == "1":
                exercise_tabs(api, d)
            else:
                exercise(api, d)
        finally:
            client.terminate()
            client.wait(timeout=5)
