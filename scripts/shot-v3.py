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
import textwrap
import time
import zipfile
from contextlib import nullcontext
from http.server import ThreadingHTTPServer
from pathlib import Path
from threading import Thread

ROOT = Path(__file__).resolve().parent.parent
helpers = runpy.run_path(str(ROOT / "scripts/test-v3.py"))
PAPER = "post.yu" if os.environ.get("V3_SHOT_BLOG") else "観察ノート.yu"
SLIDES = "曲線.yu"
OUT = Path(sys.argv[1]).resolve()
OUT.mkdir(parents=True, exist_ok=True)
x = C.CDLL("libX11.so.6")
xt = C.CDLL("libXtst.so.6")
x.XOpenDisplay.restype = C.c_void_p
display = C.c_void_p(x.XOpenDisplay(None))
assert display.value
x.XInternAtom.restype = C.c_ulong
x.XGetSelectionOwner.restype = C.c_ulong
CLIPBOARD = C.c_ulong(x.XInternAtom(display, b"CLIPBOARD", 0))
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
    own_clipboard(text.encode())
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


def claude_history_fixture():
    session = "12345678-90ab-4cde-8fab-123456789abc"
    thread = "thread-0123456789abcdef0123456789abcdef"
    project = Path(os.environ["CLAUDE_CONFIG_DIR"]) / "projects/-demo"
    project.mkdir(parents=True)
    state = Path(os.environ["XDG_STATE_HOME"]) / "fuzukue/demo"
    state.mkdir(parents=True)
    (state / "thread-sessions.json").write_text(
        json.dumps({thread: {"claude_session_id": session}})
    )

    question = "読書会の資料を整理して"
    answer = "最初に論文の要点をまとめ、次に議論したい問いを並べよう。"
    messages = [
        dict(role="user", content=[
            dict(type="text", text="[secretaire の使用量メモ] private-context"),
            dict(type="text", text=(
                "(secretaire) このターンの添付先\nprivate-deck\n\nターンの入力:\n"
                "同じスレッドのこれまでの会話（履歴の抜粋）。private-summary\n\n新しい発言:\n"
                f"{question}\n\n(secretaire) 添付: private-files\n\n"
                "(secretaire) For this chat reply only, use ordinary Markdown by default."
            )),
            dict(type="text", text="App-attached private memory reference data. private-memory"),
        ]),
        dict(role="assistant", stop_reason="tool_use", content=[
            dict(type="thinking", thinking="private-thought"),
            dict(type="tool_use", id="private-tool", name="Read", input={"file_path": "private-path"}),
        ]),
        dict(role="user", content=[
            dict(type="tool_result", tool_use_id="private-tool", content="private-result"),
        ]),
        dict(role="assistant", stop_reason="end_turn", content=[dict(type="text", text=answer)]),
    ]
    uuid_prefix = "fedcba98-7654-4321-8abc-"
    parent = None
    with (project / f"{session}.jsonl").open("w") as log:
        for i, message in enumerate(messages, 1):
            uuid = f"{uuid_prefix}{i:012x}"
            record = dict(type=message["role"], sessionId=session, uuid=uuid,
                          parentUuid=parent, message=message)
            print(json.dumps(record), file=log)
            parent = uuid
    return question, answer, (thread, session, uuid_prefix, "private-")


def exercise_claude_import(api, profile, question, answer, private):
    def threads():
        return api("list", "files")["threads"]

    before = threads()
    original = api("sync", "snapshot", file=":dialogue")["chat"]
    time.sleep(2 * PACE)
    key("Control_L", "Shift_L", "o", delay=1.2)
    click(430, 62)
    time.sleep(1.2 * PACE)
    click(405, 198)  # Claude Code
    shot("office-claude-import", delay=1.2)
    click(1108, 252)
    shot("office-claude-preview", delay=1.2)
    assert threads() == before
    assert api("sync", "snapshot", file=":dialogue")["chat"] == original
    assert not list(profile.glob("tabs-*.claude-imports.json"))

    click(350, 241)
    wait(lambda: len(threads()) == len(before) + 1, "explicit Claude Code import")
    imported, *existing = threads()
    assert existing == before and imported["title"] == f"Claude · {question}"
    snapshot = api("sync", "snapshot", file=imported["key"])
    (turn,) = snapshot["chat"]
    assert turn["phase"] == "done" and (turn["message"], turn["reply"]) == (question, answer)
    assert turn["id"] == "copy-0" and not turn["tasks"] and not turn.get("progress")
    copied = json.dumps([imported, snapshot])
    assert not any(value in copied for value in private)
    wait(lambda: list(profile.glob("tabs-*.claude-imports.json")), "local Claude ID index")
    (index,) = profile.glob("tabs-*.claude-imports.json")
    assert json.loads(index.read_text()) == {
        imported["key"]: {"session_id": private[1], "legacy_threads": [private[0]]}
    }
    shot("office-claude-imported", delay=1.5)
    print("office-claude: local preview and explicit import of visible text passed")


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
    commands = os.environ.get("V3_SHOT_TEX") == "commands"
    if commands:
        sample = sample.replace(
            "A lemma.", r"A lemma. \SourceMark{A} と \SourceMark{B}。\ReviewPoint{再検査}。")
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
        if commands:
            assert mapping["literal_commands"]["total"] == 3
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


def blog_fixture():
    header = '''// This article uses definitions from its parent module.
my places = ["庭", "散歩"]

article manuscript::get() {
    title: "朝の庭を歩く",
    date: "2026-12-27",
    authors: ["葵"],
    categories: places,
    description: "光の移り変わりを記録する。",
    draft: true
}

...

'''
    body = r"""雨のあがった朝、\strong[葉の先]にまだ雫が残っていた。
同じ道を、今日は少しゆっくり歩いてみる。

\more()

##:light 光の向き

背を低くして、[昨日の記録](/notes/)と見比べる。
- 木陰では \strong[青く] 見える。
- 日なたでは小さく光る。

## 原稿に残したメモ

「朝」は `朝` と書いた。次は日没のころに来よう。
"""
    return header, body


def exercise_blog(path, api):
    header, body = blog_fixture()

    def saved(expected):
        wait(lambda: path.read_bytes() == expected.encode(), "blog source on disk")

    time.sleep(3)
    shot("blog-body")
    click(425, 220)
    shot("blog-inline")
    click(310, 376)
    shot("blog-heading")
    click(310, 315)
    shot("blog-more")
    key("Control_L", "Home")
    for _ in "雨の":
        key("Shift_L", "Right")
    assert copy_selection() == "雨の"
    click(850, 63)
    shot("blog-insert")
    click(798, 152)
    saved(header + "[雨の](/)" + body[2:])
    assert copy_selection() == "/"
    paste("/rain/")
    saved(header + "[雨の](/rain/)" + body[2:])
    shot("blog-link")
    key("Control_L", "z")
    key("Control_L", "z")
    saved(header + body)
    assert copy_selection() == "雨の"
    click(850, 63)
    click(799, 124)
    saved(header + r"\strong[雨の]" + body[2:])
    key("Control_L", "z")
    saved(header + body)
    key("Control_L", "a")
    assert copy_selection() == body
    broken = "朝の記録。\\strong[書きかけ\n\n## つづき\n一行目。"
    paste(broken)
    saved(header + broken)
    shot("blog-editing")
    key("Return")
    paste("二行目。")
    saved(header + broken + "\n二行目。")
    for _ in range(3):
        key("Control_L", "z")
    saved(header + body)
    key("Control_L", "Home")
    click(347, 158)
    shot("blog-title")
    assert copy_selection() == "朝の庭を歩く"
    paste("朝の道を歩く")
    header = header.replace("朝の庭", "朝の道")
    saved(header + body)
    shot("blog-source")
    click(960, 62)
    key("Control_L", "a")
    assert copy_selection() == body
    key("Control_L", "End")
    paste("追記。")
    saved(header + body + "追記。")
    key("Control_L", "z")
    saved(header + body)
    updated = header.replace("朝の道", "夕方の庭")
    path.write_text(updated + body + "雨。")
    time.sleep(2)
    key("Control_L", "a")
    assert copy_selection() == body + "雨。"
    key("Control_L", "End")
    paste("次回へ。")
    saved(updated + body + "雨。次回へ。")
    shot("blog-updated")
    click(189, 63)
    shot("blog-menu")
    click(134, 155)
    wait(lambda: api("list", "files")["drafts"], "new post draft")
    (draft,) = api("list", "files")["drafts"]

    def draft_source():
        return api("sync", "snapshot", file=draft, app_id="studio")["source"]

    time.sleep(1)
    shot("blog-new")
    initial = draft_source()
    assert 'title: "新しい記事"' in initial
    assert 'draft: true' in initial and 'YYYY-MM-DD' not in initial
    own_clipboard("最初の段落。".encode())
    key("Control_L", "v", delay=0)
    key("Control_L", "s")
    wait(lambda: draft_source() == initial + "最初の段落。", "writing in the empty body")
    shot("blog-save")
    click(601, 548)
    key("Control_L", "a")
    paste("原稿/庭の記録/post.yu")
    key("Return", delay=1.2)
    shot("blog-named")
    named = path.parent / "庭の記録" / "post.yu"
    wait(named.exists, "name a blog post in a subfolder")
    assert named.read_text() == initial + "最初の段落。"
    key("Control_L", "z")
    wait(lambda: named.read_text() == initial, "undo after naming the draft")
    # A blank line written in the body must stay in its selection and undo
    # history across an edit confined to the title.
    opening = "\n朝の散歩。"
    paste(opening)
    wait(lambda: named.read_text() == initial + opening, "leading blank line")
    click(334, 157)
    assert copy_selection() == "新しい記事"
    paste("庭の記録")
    renamed = initial.replace("新しい記事", "庭の記録")
    wait(lambda: named.read_text() == renamed + opening, "rename just the title")
    click(960, 62)
    key("Control_L", "a")
    assert copy_selection() == opening
    key("Control_L", "z")
    wait(lambda: named.read_text() == renamed, "undo body only after editing the title")
    saved(updated + body + "雨。次回へ。")
    print("blog: body, metadata, full source, undo, unfinished command, external changes")


def exercise_body(path):
    # A standalone paper called post.yu must still open on paper.
    source = format_sample()
    _, body = source.split("...\n\n", 1)

    def saved(expected):
        wait(lambda: path.read_bytes() == expected.encode(), "standalone source on disk")

    def selected():
        key("Control_L", "a")
        return copy_selection()

    wait(format_ready, "standalone paper loaded", timeout=50)
    shot("body-paper")
    manuscript_tool("body")
    shot("body-writing")
    assert selected() == body
    key("Control_L", "End")
    paste("朝を迎えた。")
    updated = source + "朝を迎えた。"
    saved(updated)
    click(974, 63)
    shot("body-source")
    assert selected() == updated
    broken = updated.replace("...\n", "..\n", 1)
    paste(broken)
    saved(broken)
    click(920, 63)
    shot("body-marker")
    assert selected() == broken
    key("Control_L", "z")
    saved(updated)
    click(920, 63)
    assert selected() == body + "朝を迎えた。"
    click(1019, 63)
    wait(format_ready, "paper restored", timeout=50)
    shot("body-restored")
    saved(updated)
    print("body: paper, body only, full source, damaged marker, recovery, paper again")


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
    body = "\\newpage()\n\n".join(pages)
    if os.environ.get("V3_SHOT_PAGES") == "indent":
        body = "\\proof:\n" + textwrap.indent(body, "    ")
    return prefix + body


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


def open_editor_settings():
    click(1238, 20)
    # The account controls above the editor options can wrap. Locate the two
    # selected buttons (preview and TeX) together, even in a packaged build.
    selected = bytes.fromhex("e2f1eb") * 10
    preview = None

    def find_rows():
        nonlocal preview
        pixels = paper_pixels("264x240+340+196")
        stride = 264 * 3
        rows = {y for y in range(240) if selected in pixels[y * stride:(y + 1) * stride]}
        paired = rows & {y - 61 for y in rows}
        if len(paired) >= 16:
            preview = 196 + min(paired) + 15
            return True

    wait(find_rows, "preview and TeX options visible")
    return preview


def select_editor_option(profile, x, y, key, expected):
    options = profile / "editor.json"
    click(x, y)
    wait(lambda: options.exists() and json.loads(options.read_text()).get(key) == expected,
         f"save {key} = {expected}")


def exercise_locator(path, profile):
    def read_region(box):
        return sp.check_output([
            "import", "-window", "root", "-crop", box, "-depth", "8", "rgb:-",
        ])

    def position():
        return read_region("42x18+669+55")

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
    manuscript_tool("source")
    time.sleep(.5 * PACE)
    shot("locate-source")
    first = position()
    key("Control_L", "End")
    shot("locate-end")
    key("Control_L", "s", delay=0)
    last = marked("locate-saved", first)
    control_click(368, 272)
    second = marked("locate-math", last)
    click(375, 512)
    shot("locate-plain")
    assert position() == second, "ordinary click scrolled the preview"
    key("End")
    paste("ここに追記。")
    wait(lambda: "ここに追記。" in path.read_text(), "save from source")
    fourth = marked("locate-auto", second)
    assert len({first, second, fourth, last}) == 4, "source jumps selected the same page"
    key("Control_L", "z")
    wait(lambda: "ここに追記。" not in path.read_text(), "undo on the same editor")
    control_click(382, 752)
    assert marked("locate-final", fourth) == last, "final math formula should be on the last page"
    manuscript_tool("preview")
    time.sleep(.4)
    shot("locate-hidden")
    control_click(362, 272)
    assert marked("locate-shown", last) == second, "clicking in code-only view must open the paper"
    preview = open_editor_settings()
    shot("locate-settings")
    select_editor_option(profile, 482, preview, "preview_on_save", False)
    click(1006, 64)
    wait(lambda: position() == second, "return from preview options")
    click(375, 512)
    key("End")
    paste("手動。")
    wait(lambda: "手動。" in path.read_text(), "save with automatic preview disabled")
    time.sleep(.9)
    shot("locate-disabled")
    assert position() == second, "autosave should respect manual mode"
    key("Control_L", "z")
    wait(lambda: "手動。" not in path.read_text(), "undo with follow disabled")
    control_click(375, 512)
    assert marked("locate-manual", second) == fourth, "manual jump should still work"
    assert path.read_text() == locator_manuscript()


def tex_pair(root):
    draft = root / PAPER
    draft.unlink()
    entry = draft.with_suffix(".tex")

    def convert():
        sp.run([os.environ["V3SERVER"], "--tex-sync", "--root", str(root), str(entry)],
               check=True, timeout=90, stdout=sp.DEVNULL)
        assert draft.is_file()

    if os.environ.get("V3_SHOT_TEX_SYNC") == "plot":
        entry.write_bytes((ROOT / "examples/tex-sync-plot/main.tex").read_bytes())
        convert()
        assert r"\framed_plot(" in draft.read_text()
        return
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
    convert()


def exercise_plot_sync(root):
    draft = root / PAPER
    entry = draft.with_suffix(".tex")

    def curve():
        return paper_pixels("395x210+462+470").count(bytes.fromhex("0000ff"))

    wait(lambda: curve() > 50, "first blue curve", timeout=45)
    shot("plot-open")
    # Simulate a coauthor changing a label in the original PGFPlots source.
    incoming = entry.read_bytes().replace(b"ylabel={Height}", b"ylabel={Amplitude}")
    entry.write_bytes(incoming)
    wait(lambda: 'label = "Amplitude"' in draft.read_text(), "updated vertical axis", timeout=20)
    time.sleep(1.5 * PACE)
    shot("plot-follow")
    before = curve()
    manuscript_tool("source")
    time.sleep(.6 * PACE)
    key("Control_L", "a")
    code = draft.read_text().replace("-2.0 * square(x)", "-3.0 * square(x)").replace('"Narrow"', '"Narrower"')
    paste(code)
    wait(lambda: draft.read_text() == code, "save function and legend", timeout=20)
    assert entry.read_bytes() == incoming
    time.sleep(1.5 * PACE)
    shot("plot-source")
    manuscript_tool("sync")
    expected = incoming.replace(b"exp(-2*x", b"exp(-3*x").replace(b"{Narrow}", b"{Narrower}")
    wait(lambda: entry.read_bytes() == expected, "original two PGFPlots arguments", timeout=20)
    time.sleep(.8 * PACE)
    manuscript_tool("source")
    wait(lambda: (after := curve()) > 50 and after != before,
         "updated curve in the preview", timeout=20)
    shot("plot-sync")
    assert not (root / "curves.bib").exists()
    assert draft.read_text() == code


def advanced_sample():
    return r'''use std::mark::sketch::{*, sketch, segment}
use std::mark::format::*
use std::mark::typeset::*
use std::mark::ams::article::*
amsart(size=11, in_text_sep=6.25, manuscript::get())

...

The triangle has a horizontal leg of length four and a vertical leg of length three.

\figure_block(place="htbp"):
    \sketch:
        \segment((0, 0), (4, 0))

        \segment((0, 0), (0, 3))

        \segment((0, 3), (4, 0))

    \figcaption(ref="fig_triangle"):
        The longest edge of a triangle with a single right angle. The two legs have lengths three and four, and the diagonal has length five.

The square of the hypotenuse is the sum of the squares of the two legs.
'''


def exercise_advanced(path):
    original = path.read_text()
    assert original == advanced_sample()

    def paper_ready():
        pixels = paper_pixels("360x40+410+248")[::3]
        return pixels.count(255) > len(pixels) * .85 and sum(p < 128 for p in pixels) > 65

    wait(paper_ready, "first AMS paragraph", timeout=45)
    click(535, 63)
    wait(lambda: min(paper_pixels("180x28+249+94")) < 90, "document settings toolbar")
    shot("advanced-panel")
    # The old column begins at x=410. With 28 mm margins the new one
    # begins at x=350. Require ink in the widened column, with the
    # dialog and its shadow gone. A transient repaint is not a reflow.
    def wide_paper():
        pixels = paper_pixels("62x360+341+255")[::3]
        return pixels.count(255) > len(pixels) * .93 and sum(p < 145 for p in pixels) > 32

    assert not wide_paper()
    click(836, 141)
    wait(lambda: min(paper_pixels("180x34+387+99")) < 80, "advanced settings dialog")
    shot("advanced-basic")
    click(934, 211)
    click(882, 293)
    click(776, 334)
    click(954, 375)
    click(934, 498)
    shot("advanced-custom")
    click(934, 145)
    click(947, 211)
    click(957, 257)
    click(950, 303)
    click(949, 349)
    click(949, 395)
    shot("advanced-type")
    apply_y = 614

    def field(text, y=214):
        click(868, y)
        key("Control_L", "a")
        paste(text)

    click(470, 145)
    field("175")
    shot("advanced-pages")
    click(713, 145)
    field("35")
    shot("advanced-native")
    click(817, 145)
    field("121")
    shot("advanced-invalid")
    click(934, apply_y)
    assert path.read_text() == original
    field("１８．５")
    field("6", 260)
    field("0", 352)
    shot("advanced-figures")
    click(870, 145)
    field("12")
    field("12.5", 260)
    shot("advanced-leading-invalid")
    click(932, apply_y)
    assert path.read_text() == original
    field("１６．２５", 260)
    field("8", 305)
    field("28", 352)
    field("1.5", 396)
    shot("advanced-paper")
    assert path.read_text() == original
    click(929, apply_y)
    wait(lambda: "caption_indent=18.5" in path.read_text(), "apply all tabs", timeout=12)
    changed = path.read_text()
    for text in ('layout="yumark"', 'page_breaks="tex"', "broken_penalty=175",
                 'equations="section"', 'tags="right"', "mathtools=true", "microtype=true", "xurl=true",
                 'display_breaks="tex"', 'hyphen_patterns="ams"', 'japanese="uplatex"',
                 "balance=line_balance(line=35)", "above_caption_skip=6", "in_text_sep=0",
                 "size=12", "leading=16.25", "indent=8", "margin=28", "emergency_stretch=1.5"):
        assert text in changed, changed
    assert changed.split("...", 1)[1] == original.split("...", 1)[1]
    wait(wide_paper, "reflow text into the widened column", timeout=45)
    shot("advanced-changed", delay=1)
    assert wide_paper()
    key("Control_L", "z")
    wait(lambda: path.read_text() == original, "undo all advanced settings")
    wait(lambda: not wide_paper(), "restore the narrow column", timeout=45)
    key("Control_L", "y")
    wait(lambda: path.read_text() == changed, "redo all advanced settings")
    wait(wide_paper, "restore the wide column", timeout=45)
    click(836, 141)
    click(817, 145)
    click(455, apply_y)
    shot("advanced-reset")
    click(825, apply_y)
    assert path.read_text() == changed
    click(836, 141)
    click(817, 145)
    click(455, apply_y)
    click(929, apply_y)
    wait(lambda: "caption_indent=" not in path.read_text(), "reset the figure tab")
    cleared = path.read_text()
    for key_name in ("caption_indent=", "above_caption_skip=", "in_text_sep="):
        assert key_name not in cleared, cleared
    for keep in ('layout="yumark"', 'page_breaks="tex"', "broken_penalty=175",
                 'equations="section"', 'tags="right"', "mathtools=true", "microtype=true", "xurl=true",
                 'display_breaks="tex"', 'hyphen_patterns="ams"', 'japanese="uplatex"',
                 "balance=line_balance(line=35)", "leading=16.25", "size=12", "indent=8"):
        assert keep in cleared, cleared
    assert cleared.split("...", 1)[1] == original.split("...", 1)[1]
    key("Control_L", "z")
    wait(lambda: path.read_text() == changed, "undo figure tab reset")
    print("v3 UI: layout, pages, displays, hyphenation patterns, line costs, figure gaps, type and margins, single undo passed")


def exercise_article(path):
    original = path.read_text()

    def text_visible():
        pixels = paper_pixels("396x228+410+209")[::3]
        return pixels.count(255) > len(pixels) * .77 and sum(p < 128 for p in pixels) > 80

    wait(text_visible, "first article paragraph", timeout=50)
    shot("article-start", delay=1)
    click(535, 63)
    shot("article-panel")
    click(504, 107)
    expected = original.replace("manuscript::get()", "lmodern=true, manuscript::get()")
    wait(lambda: path.read_text() == expected, "switch article to Latin Modern")
    shot("article-lmodern", delay=1)
    click(504, 107)
    wait(lambda: path.read_text() == expected.replace("lmodern=true", "lmodern=false"),
         "restore Computer Modern without editing the manuscript")


def exercise_composition(path):
    before = path.read_text()
    body = before.split("...", 1)[1]

    def setting(x, y, text):
        click(x, y)
        wait(lambda: text in path.read_text(), f"save layout {text}")
        source = path.read_text()
        assert source.split("...", 1)[1] == body
        assert 'running="日英の組版"' in source
        return source

    def first_page():
        pixels = paper_pixels("124x32+578+239")
        return min(pixels) < 70 and max(pixels) == 255

    wait(first_page, "title on paper", timeout=45)
    shot("settings-start")
    click(535, 63)
    shot("settings-panel")
    band = "510x106+365+409"
    original_lines = paper_pixels(band)
    setting(414, 107, 'line_breaks="tex"')
    setting(753, 107, 'page_breaks="yumark"')
    setting(836, 107, 'english=true')
    setting(936, 107, 'lmodern=true')
    saved = setting(423, 145, 'broken_penalty=250')
    changed = setting(702, 145, 'hyphen_limit=1')
    wait(lambda: sum(x != y for x, y in zip(original_lines, paper_pixels(band))) > 15000,
         "reflow English text in the paper preview", timeout=30)
    shot("settings-changed")
    key("Control_L", "z")
    wait(lambda: path.read_text() == saved, "undo one setting")
    key("Control_L", "y")
    wait(lambda: path.read_text() == changed, "redo one setting")
    click(920, 145)
    shot("settings-source")
    key("Control_L", "End")
    more = "\n\n" + "段落を追加してスクロール位置を変えます。\n\n" * 24 + "末尾の選択"
    paste(more)
    wait(lambda: path.read_text() == changed + more, "append paragraphs in source")
    key("Shift_L", "Home")
    assert copy_selection() == "末尾の選択"
    shot("settings-tail")
    scroll_band = "330x480+245+212"
    tail = paper_pixels(scroll_band)
    click(355, 141)
    expected = changed.replace("broken_penalty=250", "broken_penalty=10000") + more
    wait(lambda: path.read_text() == expected, "change with selection")
    assert copy_selection() == "末尾の選択"
    assert paper_pixels(scroll_band) == tail, "layout change scrolled the source"
    shot("settings-preserved")
    print("v3 UI: document settings, preview, saved source, undo, redo and selection passed")


def exercise_tex_sync(root, profile):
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
    manuscript_tool("source")
    time.sleep(.6)
    key("Control_L", "a")
    paste(draft.read_text().replace("short", "long"))
    wait(lambda: "long" in draft.read_text(), "save local draft")
    assert entry.read_bytes() == original
    entry.write_text(entry.read_text().replace("short", "tiny"))
    time.sleep(5 * PACE)
    assert "tiny" in entry.read_text() and "long" in draft.read_text()
    shot("tex-sync-badge")
    manuscript_tool("sync")
    # The server may still be computing the merge on a busy machine.
    wait(lambda: bytes.fromhex("e2f1eb") * 20 in paper_pixels("132x29+269+325"),
         "show the Yumark side of the conflict", timeout=30)
    shot("tex-sync-choose")
    click(342, 340)
    wait(lambda: "long" in entry.read_text(), "choose the Yumark edit")
    assert entry.read_bytes() == original.replace(b"short", b"long")
    assert "The conclusion" in draft.read_text() and "The conclusion" in part.read_text()
    time.sleep(.7 * PACE)
    shot("tex-sync-done")
    preview = open_editor_settings()
    shot("tex-sync-settings")
    select_editor_option(profile, 491, preview + 61, "tex", "notify")
    click(1006, 64)
    saved = draft.read_bytes()
    part.write_text(part.read_text().replace("The conclusion", "The assertion"))
    time.sleep(5 * PACE)
    assert draft.read_bytes() == saved, "notification mode must not import changes"
    shot("tex-sync-notify")
    manuscript_tool("sync")
    wait(lambda: "The assertion" in draft.read_text(), "acknowledge a TeX update", timeout=20)
    preview = open_editor_settings()
    select_editor_option(profile, 554, preview + 61, "tex", "off")
    shot("tex-sync-off")
    click(1006, 64)
    saved = draft.read_bytes()
    part.write_text(part.read_text().replace("The assertion", "The estimate"))
    time.sleep(5 * PACE)
    assert draft.read_bytes() == saved, "off must not update the paired draft"
    shot("tex-sync-paused")
    preview = open_editor_settings()
    select_editor_option(profile, 401, preview + 61, "tex", "update")
    click(1006, 64)
    wait(lambda: "The estimate" in draft.read_text(), "resume following", timeout=20)
    assert entry.read_bytes() == original.replace(b"short", b"long")
    time.sleep(.8 * PACE)
    shot("tex-sync-resumed")


def exercise_slide_scroll(path):
    before = path.read_text()
    wait(lambda: bytes.fromhex("ffffff") * 90 in paper_pixels("260x10+326+148") and
         min(paper_pixels("220x80+272+125")) < 90, "slide stack", timeout=45)
    click(348, 224)
    shot("slides-first")
    numbers = {}
    for n, (action, page) in enumerate([("Page_Down", 2), ("Page_Down", 3),
                                        ("Page_Up", 2), ("Page_Up", 1),
                                        ("jump", 3), ("prev", 2), ("next", 3)]):
        if action == "jump":
            key("Control_L", "g")
            key(str(page))
            key("Return")
        elif action in ("prev", "next"):
            manuscript_tool(action)
        else:
            key(action)
        time.sleep(.45 * PACE)
        shot(f"slides-step-{n}")
        number = paper_pixels("34x16+607+55")
        assert number == numbers.setdefault(page, number), ("page number", action, page)
        paste("挿入位置")
        wait(lambda: "挿入位置" in path.read_text(), "keyboard input after changing slides")
        edited = path.read_text()
        assert edited.replace("挿入位置", "", 1) == before
        assert edited.split("挿入位置")[0].count(r"\slide[") == page, (n, page, edited)
        key("Control_L", "z")
        wait(lambda: path.read_text() == before, "revert test input")
        time.sleep(.55 * PACE)
    print("paper: one slide per page key in both directions, including the last partial scroll")


def exercise_continuous(path):
    if os.environ.get("V3_SHOT_PAGES") == "slides":
        exercise_slide_scroll(path)
        return

    def wheel(steps):
        move(732, 670)
        for _ in range(abs(steps)):
            for k in (1, 0):
                xt.XTestFakeButtonEvent(display, 5 if steps > 0 else 4, k, 0)
            x.XFlush(display)
            time.sleep(.033 * PACE)
        time.sleep(.7 * PACE)

    source = continuous_manuscript()
    wait(lambda: min(paper_pixels("420x260+372+200")) < 70 and
         max(paper_pixels("420x260+372+200")) == 255, "first paper page", timeout=45)
    shot("first-page")
    if os.environ.get("V3_SHOT_PAGES") == "jump":
        exercise_page_jump(path, source)
        return
    wheel(10)
    shot("first-boundary")
    if os.environ.get("V3_SHOT_PAGES") in ("select", "indent"):
        exercise_page_selection(path, source)
        return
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


def exercise_page_jump(path, source):
    def position():
        return paper_pixels("42x18+669+55")

    def editable():
        if bytes.fromhex("1463d0") in paper_pixels("26x24+322+243"):
            return True
        # Capture the placeholder when the map takes more than one frame.
        if (not (OUT / "pages-loading.png").exists() and
                bytes.fromhex("f1f6f4") * 20 in paper_pixels("180x50+843+110")):
            shot("pages-loading", delay=0)
        return False

    first = position()
    click(447, 362)
    key("Control_L", "g")
    shot("pages-choose")
    key("9")
    key("Return")
    shot("pages-too-far")
    assert path.read_text() == source, "invalid page edited text"
    key("Control_L", "a")
    own_clipboard("７".encode())
    key("Control_L", "v")
    key("Return", delay=.08)
    # A new page number can precede its raster and source map. Wait for
    # the paper caret at the start of the new body before sending text.
    wait(lambda: position() != first and editable(), "editable seventh page", timeout=30)
    shot("pages-seventh")
    # No click: a numeric jump should put typing on the new page.
    own_clipboard("七枚目".encode())
    key("Control_L", "v")
    try:
        wait(lambda: "七枚目" in path.read_text(), "input on destination")
    except AssertionError:
        shot("pages-input-failed")
        raise
    edited = path.read_text()
    assert edited.replace("七枚目", "", 1) == source
    assert edited.index("# 関数の合成") < edited.index("七枚目") < edited.index("# 補足と展望")
    key("Control_L", "z")
    wait(lambda: path.read_text() == source, "undo on destination")
    manuscript_tool("page")
    time.sleep(.6 * PACE)
    key("1")
    key("Return")
    move(656, 288)
    wait(lambda: position() == first and editable(),
         "jump back by clicking the page number", timeout=30)
    shot("pages-home")
    assert path.read_text() == source
    print("paper: Ctrl+G, invalid page, full-width number, edit on target and click to jump back")


def own_clipboard(raw):
    # xsel forks before taking ownership. Asking the previous owner for
    # its text while it exits can block. Ask X for the owner directly.
    previous = x.XGetSelectionOwner(display, CLIPBOARD)
    sp.run(["xsel", "-ib"], input=raw, check=True)
    wait(lambda: x.XGetSelectionOwner(display, CLIPBOARD) not in (0, previous),
         "X11 clipboard ownership")


def copy_selection():
    sentinel = b"waiting for selection"
    own_clipboard(sentinel)
    key("Control_L", "c")
    text = None

    def ready():
        nonlocal text
        raw = sp.check_output(["xsel", "-ob"], timeout=5)
        if raw and raw != sentinel:
            text = raw.decode()
            return True

    wait(ready, "fresh clipboard selection", timeout=5)
    return text


def exercise_page_selection(path, source):
    def line(start, end):
        # Pick a normal body glyph on the first long line in this band.
        pixels = paper_pixels(f"60x{end - start}+560+{start}")
        for y in range(end - start):
            row = pixels[y * 180:(y + 1) * 180:3]
            if sum(value < 130 for value in row) > 3:
                return 560 + row.index(min(row)), start + y + 3

    def copy():
        text = copy_selection()
        assert text in source, text[:120]
        return text

    def drag(start, end):
        move(*start)
        mouse(True)
        time.sleep(.35 * PACE)
        move(*end)
        mouse(False)

    wait(lambda: line(670, 780), "second page rendered", timeout=30)
    first, second = line(156, 260), line(670, 780)
    assert first and second
    drag(first, second)
    shot("pages-selected")
    selection = copy()
    assert r"\newpage()" in selection and "# 三角不等式" in selection
    if os.environ.get("V3_SHOT_PAGES") == "indent":
        assert "\n    \\newpage()\n\n    # 三角不等式" in selection
        assert "\\proof:" not in selection
    drag(second, first)
    assert copy() == selection, "backwards selection changed the anchor"
    shot("pages-reversed")
    click(*first)
    key("Shift_L", "Page_Down")
    shot("pages-keyboard")
    assert r"\newpage()" in copy()
    for _ in range(7):
        key("Shift_L", "Page_Down", delay=.31)
    shot("pages-long")
    assert copy().count(r"\newpage()") >= 4, "selection lost its first page"
    assert bytes.fromhex("e2f1eb") * 10 in paper_pixels("190x36+550+46"), "missing annotate action"
    for _ in range(9):
        key("Page_Up", delay=.25)
    wait(lambda: line(300, 500) and not bytes.fromhex("e2f1eb") * 10 in
         paper_pixels("190x36+550+46"), "returned from a long selection", timeout=20)
    shot("pages-return")
    start = line(300, 500)
    assert start
    first_number = paper_pixels("20x22+672+53")
    move(*start)
    mouse(True)
    move(620, 814)
    # Hold at the lower edge. No further motion or wheel events.
    wait(lambda: paper_pixels("20x22+672+53") != first_number,
         "edge scrolling reached the next sheet", timeout=15)
    mouse(False)
    shot("pages-autoscroll")
    across = copy()
    assert r"\newpage()" in across
    assert path.read_text() == source
    replacement = "境界をまたいで一つにまとめた。"
    own_clipboard(replacement.encode())
    key("Control_L", "v")
    wait(lambda: path.read_text() == source.replace(across, replacement, 1),
         "replace exactly the cross-page selection")
    try:
        wait(lambda: bytes.fromhex("1463d0") in paper_pixels("710x704+280+102"),
             "visible insertion point after a cross-page edit", timeout=10)
    finally:
        shot("pages-replaced")
    key("Control_L", "z")
    wait(lambda: path.read_text() == source, "undo the entire cross-page edit")
    wait(lambda: bytes.fromhex("e2f1eb") * 10 in paper_pixels("190x36+550+46"),
         "restored selection spans the original pages")
    shot("pages-undone")
    print("paper: both drag directions, Page Up/Down, edge scrolling, replace and undo")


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

    if scenario == "literature":
        literature = runpy.run_path(str(ROOT / "scripts/test-v3-literature.py"))
        literature["fixture"](directory / "papers/study")
        click(452, 828)
        paste("/literature")
        key("Control_L", "Return")

        def reviewed():
            turns = api("sync", "snapshot", file=":dialogue")["chat"]
            return turns and "利用条件" in turns[-1]["reply"] and "books/concentration-notes" in turns[-1]["reply"]

        wait(reviewed, "missing literature review")
        time.sleep(0.8 * PACE)
        shot("literature")
        return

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
            manuscript_tool("next")
            time.sleep(1.1)
            manuscript_tool("slide-insert")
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
            manuscript_tool("slide-insert")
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
    if os.environ.get("V3_SHOT_TEX") in ("batch", "commands"):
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


def paper_pixels(box):
    return sp.check_output([
        "import", "-window", "root", "-crop", box, "-depth", "8", "rgb:-",
    ])


def heading_ready(inverted=False):
    region = paper_pixels("180x26+382+400")
    if inverted:
        return min(region) == 0 and bytes.fromhex("adcde9") in region
    return min(region) < 80 and max(region) == 255


def exercise_comments(api):
    wait(heading_ready, "first heading", timeout=45)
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


def exercise_guide(api, profile):
    def chat():
        return api("sync", "snapshot", file=":dialogue")["chat"]

    def send(text):
        key("Control_L", "l", delay=.35)
        paste(text)
        key("Control_L", "Return", delay=1)

    time.sleep(1 * PACE)
    click(26, 842)
    shot("guide-start", delay=1.3)
    click(224, 63)
    shot("guide-menu", delay=.9)
    click(103, 184)
    shot("guide-develop-menu", delay=1)
    click(596, 496)
    shot("guide-controls", delay=1)
    click(681, 496)
    shot("guide-yulang", delay=1)
    send("/open yulang")
    shot("guide-yulang-development", delay=1.3)
    key("Control_L", "l", delay=.35)
    paste("負の数も調べて。")
    click(1117, 399)
    shot("guide-draft", delay=.8)
    key("Control_L", "a")
    key("Control_L", "c", delay=.5)
    draft = sp.check_output(["xsel", "-ob"], timeout=5).decode()
    assert draft.startswith("負の数も調べて。\n\n") and "Yulang CLI" in draft, draft
    key("BackSpace")
    assert not chat(), "local navigation must not start a turn"
    send("設定を開いて")
    shot("guide-settings", delay=1.2)
    click(1321, 133)
    shot("guide-yumark", delay=1)
    assert not chat()
    click(1090, 133)
    click(1006, 64)
    time.sleep(.7 * PACE)
    click(1158, 255)
    shot("guide-models", delay=1.2)
    click(1006, 64)
    time.sleep(.7 * PACE)
    send("/open work")
    shot("guide-work", delay=1)
    assert not chat()
    send("/open yulang")
    send("/help yulang")
    wait(lambda: len(chat()) == 1 and "pub twice" in chat()[0]["reply"], "offline help")
    shot("guide-language", delay=2.4)
    click(985, 216)
    time.sleep(.5 * PACE)
    copied = sp.check_output(["xsel", "-ob"], timeout=5).decode()
    assert copied.startswith("pub twice") and "assert_eq" in copied, copied
    send("/open dev")
    shot("guide-development", delay=1.1)
    assert len(chat()) == 1
    assert not (profile / "chat-permissions.json").exists()
    print("guide: help, local screens and unchanged permissions passed")


def exercise_threads(api, profile, older, newer, history):
    def threads():
        return helpers["thread_index"](api)

    opened = threads()
    wait(first_project_frame, "first rendered frame", timeout=90)
    time.sleep(1.0 * PACE)
    click(26, 842)
    time.sleep(1.0 * PACE)
    # The original :dialogue stays open as the two newer rows disappear.
    for file in (newer, older):
        click(194, 150)
        wait(lambda: threads()[file].get("archived"), f"archive {file}")
        time.sleep(0.6 * PACE)
    closed = threads()
    assert closed[":dialogue"] == opened[":dialogue"]
    assert closed[older]["closed_at"] > closed[newer]["closed_at"]
    click(192, 110)
    move(520, 360)
    shot("threads-closed", delay=1.2)

    # The most recently closed chat comes first, even though it was created earlier.
    click(80, 150)
    wait(lambda: threads() == {**closed, older: opened[older]}, "restore the older chat")
    assert api("sync", "snapshot", file=older)["chat"] == history
    shot("threads-restored", delay=1.2)

    def select_policy(x, policy):
        preview = open_editor_settings()
        if policy == "five_minutes":
            shot("threads-settings", delay=1.2)
        select_editor_option(profile, x, preview + 162, "auto_archive", policy)
        click(1008, 65)
        time.sleep(.8 * PACE)

    select_policy(478, "five_minutes")
    click(194, 150)
    wait(lambda: threads()[older].get("archive_at"), "schedule the archive")
    scheduled = threads()[older]
    assert scheduled["archive_at"] == scheduled["closed_at"] + 300_000
    move(520, 360)
    shot("threads-pending", delay=1)
    click(80, 194)
    wait(lambda: threads()[older] == opened[older], "reopening cancels the timer")
    select_policy(592, "off")
    click(194, 150)
    wait(lambda: threads()[older].get("closed_at"), "manual archive")
    manual = threads()[older]
    assert not manual.get("archived") and not manual.get("archive_at")
    move(520, 360)
    shot("threads-manual", delay=1)
    click(194, 194)
    wait(lambda: threads()[older].get("archived"), "archive from sidebar")
    assert threads()[older]["closed_at"] == manual["closed_at"]
    assert api("sync", "snapshot", file=older)["chat"] == history
    print("threads: close order, history, restore, delayed and manual archive passed")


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
    click(117, 184)  # Add workspace follows Document, Slides and Blog post.
    time.sleep(0.8)
    shot("folders")
    assert not api("list", "files")["drafts"], "opening the folder picker created a draft"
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


def open_manuscript(name, peer=False, *, folder_x=152):
    click(folder_x, 65)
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


def exercise_book(api, directory):
    def book_state():
        return api("sync", "snapshot", file=PAPER, app_id="book")

    def open_insert():
        manuscript_tool("book-insert")
        wait(lambda: bytes.fromhex("e2f1eb") * 10 in paper_pixels("220x36+475+93"),
             "book insertion menu")

    path = directory / "papers" / PAPER
    before = path.read_text()
    notes = ["中学生が紙の厚さから月までの距離を見積もれるようにする。",
             "折り目を数える\n月までの距離", "1", "", "", ""]
    api("state", "saved", file=PAPER, app_id="book", base=book_state()["known"]["app"], state=notes)
    wait(heading_ready, "initial paper", timeout=45)
    click(129, 842)  # Book
    time.sleep(.9 * PACE)
    open_manuscript(PAPER)
    wait(heading_ready, "book manuscript", timeout=45)
    click(515, 446)  # First paragraph
    band = "500x200+377+466"
    original = paper_pixels(band)
    open_insert()
    shot("book-insert")
    click(373, 111)  # Circle
    wait(lambda: r"\drawing(" in path.read_text(), "save a figure in the book")
    saved = path.read_text()
    assert saved.count("use std::mark::drawing::*") == 1
    assert r"\place(" not in saved and r"\overlay(" not in saved
    assert saved.index("厚さを") < saved.index("draw(circle(") < saved.index("##:trial")
    # The centre was blank. The new circle has dark strokes at the top and bottom.
    wait(lambda: min(paper_pixels("16x8+630+461")) < 170 and min(paper_pixels("16x8+630+514")) < 170,
         "typeset the inserted circle", timeout=45)
    shot("book-circle")
    key("Control_L", "z")
    wait(lambda: path.read_text() == before and paper_pixels(band) == original,
         "undo both the drawing and its import", timeout=45)
    open_insert()
    click(470, 111)  # Open the drawing board from the same menu.
    wait(lambda: bytes.fromhex("d48220") * 6 in paper_pixels("65x54+400+200"), "drawing board")
    shot("book-drawing")
    key("Escape")
    wait(heading_ready, "return to the book")
    key("Control_L", "l", delay=.6)
    request_review(directory)
    click(1180, 795)  # Worker limit next to Generate book
    shot("book-workers")
    click(1180, 760)  # Up to 12 readers
    click(1097, 795)
    wait(lambda: book_state()["chat"], "book generation request")
    turn_id = book_state()["chat"][-1]["id"]
    state = helpers["until_complete"](api, turn_id, PAPER, "book")
    turn = state["chat"][-1]
    assert turn["phase"] == "done" and turn["read_workers"] == 12, turn
    assert len(turn["tasks"]) == 12 and all(task.get("report") for task in turn["tasks"]), turn
    assert state["source"] == before and state["app"] == notes
    click(1078, 842)  # TODO shows the individual reports next to the combined answer.
    shot("book-reports", delay=1.2)
    print("book: insert, typeset and undo a circle, open the drawing board and dispatch 12 readers")


def exercise_work_drafts(api, directory):
    """Revisit a proof step and resume without modifying the paper."""
    def snapshot():
        return api("sync", "snapshot", file=PAPER, app_id="research")

    # Prepare real app state via desk-v3, then use the GUI for navigation.
    desk = runpy.run_path(str(ROOT / "scripts/test-v3-apps.py"))
    source = (desk["APPS"] / "research.yu").read_text(encoding="utf-8")
    before = (directory / "papers" / PAPER).read_bytes()
    with desk["open_app"](os.environ["FUZUKUE_YUMARK_APP"], source, []) as app:
        for step, title in [("A", "仮定"), ("B", "帰納法"), ("C", "結論")]:
            app.edit("math-input", step)
            app.click("math-new")
            app.edit("math-location", title)
        initial = app.state
        app.click("proof-return-1")
        origin = app.state
        app.click("math-forward")
        middle = app.state
    api("state", "saved", file=PAPER, app_id="research",
        base=snapshot()["known"]["app"], state=initial)
    def selected(box):
        return bytes.fromhex("e2f1eb") in paper_pixels(box)

    # Visit the third contents row by its blank area. The paper's return
    # route and the proof steps stored by Research are independent.
    move(920, 35)
    wait(lambda: selected("12x12+63+56") and min(paper_pixels("130x17+466+428")) < 110,
         "rendered contents", timeout=45)
    move(740, 437)
    shot("reader-preview", delay=1)
    click(740, 437)
    move(920, 35)
    wait(lambda: bytes.fromhex("e4f6f2") in paper_pixels("36x32+331+341"),
         "linked section", timeout=30)
    shot("reader-section")
    click(373, 788)
    wait(lambda: min(paper_pixels("130x17+466+428")) < 110
         and bytes.fromhex("e4f6f2") not in paper_pixels("36x32+331+341"),
         "return to contents")
    shot("reader-return")
    key("Control_L", "4")
    wait(lambda: selected("5x5+13+200"), "research activity", timeout=30)
    time.sleep(0.8 * PACE)
    open_manuscript(PAPER, folder_x=195)
    # The method-development app widens the two sidebars after loading.
    wait(lambda: selected("15x15+497+153"), "research columns", timeout=60)
    click(867, 99)  # Return to the paper from the conversation.
    time.sleep(0.6 * PACE)
    click(835, 166)  # Layout
    wait(lambda: selected("15x15+736+261"), "layout controls")
    click(774, 274)  # Materials and tools
    wait(lambda: bytes.fromhex("126759") in paper_pixels("26x4+975+818"), "research tools")
    click(1023, 842)
    shot("research-home", delay=1)
    click(1057, 842)
    wait(lambda: selected("9x9+951+364"), "return to the origin button")
    shot("proof-path", delay=1)
    click(1025, 374)  # Return directly from C to A.
    wait(lambda: snapshot()["app"] == origin, "proof origin")
    shot("proof-origin", delay=0.8)
    click(1021, 297)  # Forward to B, keeping C ahead.
    wait(lambda: snapshot()["app"] == middle, "resume proof step B")
    shot("proof-resumed", delay=0.8)
    click(1091, 842)
    shot("research-outline", delay=1)
    assert (directory / "papers" / PAPER).read_bytes() == before
    print("research: returned to A and resumed at B without editing the manuscript")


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


def manuscript_tool(name):
    # Centres on a 1360 px desktop. The export group stays fixed on
    # the right as the buttons on its left change with the active pane.
    x = {
        "body": 664, "slide-insert": 707, "book-insert": 652, "draw": 709,
        "prev": 593, "next": 655, "page": 692, "sync": 694,
        "yu": 756, "preview": 797, "source": 838,
        "pdf": 893, "tex": 942, "zip": 1003,
    }
    click(x[name], 63)


def exercise_tex_zip(api, directory):
    time.sleep(5)
    shot("tex-zip")
    export = directory / "共著者へ.zip"
    manuscript_tool("zip")
    time.sleep(0.8)
    shot("tex-zip-dialog")
    key("Control_L", "a")
    paste(str(export.with_suffix("")))
    key("Return")
    wait(export.exists, "export standalone TeX package")
    known = api("sync", "snapshot", file=PAPER, app_id="studio")["known"]
    tex = helpers["export"](api, PAPER, known, "tex")
    with zipfile.ZipFile(export) as archive:
        assert archive.namelist() == ["main.tex"]
        assert archive.read("main.tex") == tex.encode()
    shot("tex-zip-saved")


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
    manuscript_tool("preview")
    time.sleep(1.2)
    shot("code-only")
    click(398, 265)
    key("Control_L", "a")
    updated = before.replace("成田てみ", "筆者")
    paste(updated)
    wait(lambda: current()["source"] == updated, "source-only save")
    manuscript_tool("preview")
    time.sleep(1.3)
    shot("both")
    key("Control_L", "z")
    wait(lambda: current()["source"] == before, "shared undo across panes")
    time.sleep(0.7)
    manuscript_tool("source")
    time.sleep(0.85)
    # Two clients edit one paper, before the local typing debounce fires.
    manuscript_tool("source")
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
    manuscript_tool("source")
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
    click(1248, 842)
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
    manuscript_tool("pdf")
    time.sleep(0.8)
    shot("save-dialog")
    key("Control_L", "a")
    paste(str(export.with_suffix("")))
    key("Return")
    wait(export.exists, "save via the GPUI chooser")
    assert export.read_bytes().startswith(b"%PDF-")
    time.sleep(0.8)
    export.write_bytes(b"keep")
    manuscript_tool("pdf")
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
    click(1248, 840)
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
    manuscript_tool("slide-insert")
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
    manuscript_tool("source")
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
    # A packaged client has a real Actions run number, unlike a local build.
    update_id = 10**12
    (home / "BUILD").write_text(f"{update_id} {commit}\n")
    (home / "runs").write_text(json.dumps({"workflow_runs": [dict(
        id=update_id, head_sha=commit, repository=repo, head_repository=repo,
        path=".github/workflows/v3-demo.yml", head_branch="main",
        event="workflow_dispatch", status="completed", conclusion="success",
    )]}))

    # No fallback to the user's gh or curl on PATH. Only the commands used
    # by the mock and the Linux wait/installation scripts are available.
    tools = home / ".local/bin"
    for name in "bash cat cp dirname gzip mktemp readlink rm rmdir sha256sum sleep tar uname".split():
        (tools / name).symlink_to(Path("/usr/bin") / name)
    gh = tools / "gh"
    gh.write_text(rf'''#!/bin/bash
set -eu
[[ "$PWD" == "$HOME"/tmp/* ]]
if [[ $1 == api && $2 == --hostname && $3 == github.com ]]; then
    cat "$HOME/runs"
    exit
fi
[[ "$1 $2 $3 $4 $5 $6" == "run download {update_id} --repo momota1029/fuzukue --name" ]]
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
        preview = open_editor_settings()
        # A longer build ID can wrap the update text. Detect the solid left
        # edge of the apply button after the old executable has been hashed.
        top = preview + 90
        button = None

        def ready():
            nonlocal button
            strip = paper_pixels(f"1x110+894+{top}")
            for i in range(110 - 20):
                if max(strip[3 * i:3 * (i + 20)]) < 100:
                    button = (950, top + i + 15)
                    return True

        wait(ready, "close-all button", timeout=30)
        return button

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
    apply = open_settings()
    shot("update-ready")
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
            click(*open_settings())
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
        click(1248, 842)  # notes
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
    manuscript_tool("preview")
    time.sleep(1)
    select_source(original)
    paste(initial)
    wait(lambda: state()["source"] == initial, "current client saved")
    click(1248, 842)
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
        manuscript_tool("preview")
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


PROGRAM_DRAWING = r"""\drawing(20000, 10000, {
    my center = pt(10000, 5000)
    paint(pen(width=180, fill=just ink(217, 237, 248), ink(36, 106, 192)), circle(center, 4000))
    text_at(center, "半径")
})"""


def exercise_drawing(path, inverted=False):
    slide = os.environ["V3_SHOT_DRAWING"] in ("slides", "indent")

    def drag(a, b):
        move(*a)
        mouse(True)
        move(*b)
        mouse(False)

    def drawing_on_paper(ink="246ac0", dark_ink="3f85db"):
        # The board and its code preview use the same ink as the final
        # page. The white corner of the paper is dimmed by either modal.
        frame = paper_pixels("675x660+253+116")
        if inverted:
            # On black paper a dimming overlay leaves the corner black.
            # Check the undimmed title and the new ink in the same frame.
            return (frame.startswith(b"\0" * 12) and bytes.fromhex(dark_ink) in frame
                    and bytes.fromhex("adcde9") in frame and bytes.fromhex("d48220") * 6 not in frame)
        return frame.startswith(b"\xff" * 12) and bytes.fromhex(ink) in frame

    def circle_area():
        # Count the blue fill on the typeset side of the split editor.
        frame = paper_pixels("70x70+789+229")
        return sum(1 for r, g, b in zip(frame[::3], frame[1::3], frame[2::3])
                   if b > 170 and b - r > 14 and b > g + 5)

    def board_open():
        return bytes.fromhex("d48220") * 6 in paper_pixels("65x54+400+200")

    def double_click(y, x_pos=638):
        move(x_pos, y)
        # Send both clicks in the same X batch. A busy software renderer
        # can spend longer than the double-click interval on one frame.
        for _ in range(2):
            for down in (1, 0):
                xt.XTestFakeButtonEvent(display, 1, down, 0)
        x.XFlush(display)

    def reopen():
        double_click(329 if slide else 552)
        try:
            wait(board_open, "reopen the direct drawing")
        except AssertionError:
            shot("drawing-reopen-failed")
            raise

    before = path.read_text()
    if os.environ["V3_SHOT_DRAWING"] == "program":
        wait(drawing_on_paper, "a drawing with local variables", timeout=45)
        shot("drawing-program-paper")
        double_click(408)
        shot("drawing-program-code", delay=.85)
        wait(lambda: circle_area() > 1800, "original circle in split view")
        assert copy_selection() == PROGRAM_DRAWING
        revised = PROGRAM_DRAWING.replace("center, 4000", "center, 3000")
        paste(revised)
        wait(lambda: path.read_text() == before.replace(PROGRAM_DRAWING, revised),
             "edit the original program without reformatting it")
        wait(lambda: 800 < circle_area() < 1550, "reduced radius on paper", timeout=30)
        shot("drawing-program-edit")
        key("Control_L", "z")
        wait(lambda: path.read_text() == before, "undo program edit")
        # Undo restores the whole source selection. Its persistent highlight
        # covers the drawing. Verify the selection and collapse it before
        # measuring the fill of the restored circle.
        assert copy_selection() == PROGRAM_DRAWING
        key("Right")
        wait(lambda: circle_area() > 1800, "original radius on paper", timeout=30)
        # A temporary location marker can outlive the selection.
        circle = None

        def unmarked_circle():
            nonlocal circle
            circle = paper_pixels("70x70+789+229")
            return circle.count(bytes.fromhex("d9edf8")) > 1800

        wait(unmarked_circle, "drawing without the temporary source marker")
        shot("drawing-program-undo")

        def diagnostic():
            return bytes.fromhex("fff5e9") * 20 in paper_pixels("750x200+240+640")

        key("Control_L", "a")
        broken = before.replace("circle(center, 4000)", "circle(center, 4000")
        assert broken != before
        paste(broken)
        wait(lambda: path.read_text() == broken and diagnostic(),
             "broken drawing program reported", timeout=30)
        shot("drawing-program-invalid")
        # A second diagnostic above the editor used to shift the entire
        # page down even though the last good drawing was still visible.
        wait(lambda: paper_pixels("70x70+789+229") == circle,
             "drawing at the same position during a syntax error")
        key("Control_L", "z")
        wait(lambda: path.read_text() == before and not diagnostic() and circle_area() > 1800,
             "restored drawing program", timeout=30)
        shot("drawing-program-restored")
        print("paper: preserve, edit, undo and repair a handwritten drawing program")
        return
    if slide:
        wait(lambda: min(paper_pixels("580x240+300+127")) < 90 and
             max(paper_pixels("580x240+300+127")) == 255, "first slide", timeout=45)
    else:
        wait(lambda: heading_ready(inverted), "first heading", timeout=45)
    shot("drawing-start")
    # Keep the blinking caret on the previous line out of the comparison.
    band = "500x200+377+466"
    original_band = paper_pixels(band)

    def undo_on_paper():
        key("Control_L", "z")
        wait(lambda: path.read_text() == before, "undo the entire drawing in the manuscript")
        # The source is saved before the renderer finishes the restored page.
        wait(lambda: paper_pixels(band) == original_band, "restore the page after undo", timeout=45)

    manuscript_tool("draw")
    if slide:
        shot("drawing-menu")
        click(660, 108)
    wait(board_open, "Yulang drawing canvas", timeout=10)
    shot("drawing-open")
    if os.environ["V3_SHOT_DRAWING"] in ("plot", "pull"):
        def in_equations():
            frame = paper_pixels("150x16+274+503")
            return all(bytes.fromhex(ink) in frame for ink in ("246ac0", "c34245", "126759"))

        def graph_on_paper():
            # At fit scale, fine strokes often cover only part of a pixel.
            if board_open():
                return False
            corner = paper_pixels("4x4+253+116")
            if not corner.startswith((b"\0" if inverted else b"\xff") * 12):
                return False
            frame = paper_pixels("250x129+511+466")
            colors = list(zip(frame[::3], frame[1::3], frame[2::3]))
            if os.environ["V3_SHOT_DRAWING"] == "pull":
                # y=x+1 crosses the y axis one unit (17 px) above the
                # center. At this scale the diagonal has no solid pixels.
                return sum(b-r > 45 and b-g > 12 and abs(i % 250 + i // 250 - 173) <= 4
                           for i, (r, g, b) in enumerate(colors)) > 30
            return (sum(b-r > 48 and b-g > 16 for r, g, b in colors) > 30 and
                    sum(r-g > 48 and r-b > 32 for r, g, b in colors) > 30 and
                    sum(g-r > 30 and g-b > 3 for r, g, b in colors) > 30)

        key("g")
        wait(in_equations, "first equation")
        if os.environ["V3_SHOT_DRAWING"] == "pull":
            def blue_near(point):
                # A queued mouse event can precede its painted frame by
                # several seconds under software rendering. Wait for the
                # actual line both before cancelling and after restoring.
                u, v = point
                area = paper_pixels(f"17x13+{u-8}+{v-6}")
                return sum(b-r > 55 and b-g > 16
                           for r, g, b in zip(area[::3], area[1::3], area[2::3])) >= 5

            def field(y):
                click(495, y)
                key("Control_L", "a")
                try:
                    return copy_selection()
                except AssertionError:
                    shot("drawing-pull-field-failed")
                    raise

            def pull(start, end, picture, cancel=False):
                move(*start)
                mouse(True)
                shift = x.XKeysymToKeycode(display, x.XStringToKeysym(b"Shift_L"))
                xt.XTestFakeKeyEvent(display, shift, 1, 0)
                move(*end)
                try:
                    wait(lambda: blue_near(end), f"paint the pulled {picture}", timeout=20)
                    shot("drawing-pull-" + picture)
                    if cancel:
                        key("Escape")
                        wait(lambda: blue_near(start), "restore the point after cancelling", timeout=20)
                except AssertionError:
                    shot("drawing-pull-" + picture + "-failed")
                    raise
                finally:
                    mouse(False)
                    xt.XTestFakeKeyEvent(display, shift, 0, 0)
                    x.XFlush(display)
                time.sleep(.2 * PACE)

            shot("drawing-pull-open")
            click(288, 549)
            crest = (885, 390)
            move(*crest)
            shot("drawing-pull-guide")
            pull(crest, (885, 356), "wave")
            a = field(549)
            assert a == "2.5", a
            key("Control_L", "z")
            wait(lambda: blue_near(crest), "restore wave height")
            assert field(549) == "1.5"
            pull(crest, (885, 365), "before-cancel", True)
            assert field(549) == "1.5"
            # Esc must keep both the sheet and the redo stack intact.
            key("Control_L", "y")
            wait(lambda: blue_near((885,356)), "redo after cancelling")
            assert field(549) == "2.5"
            key("Control_L", "z")
            wait(lambda: blue_near(crest), "restore height before comparing")
            click(680, 667)  # add a reference with only a held fixed
            key("Control_L", "a")
            assert copy_selection() == "y = a sin(b x) + c\ny = 1.5 sin(b x) + c"
            key("Control_L", "Home")
            pull(crest, (885, 356), "compare")
            assert field(549) == "2.5"
            key("Control_L", "z")
            assert field(549) == "1.5"
            key("Control_L", "z")
            wait(lambda: blue_near(crest), "restore the single wave")
            click(288, 584)
            pull(crest, (939, 390), "period")
            b = field(584)
            assert b == "0.5", b
            key("Control_L", "z")
            wait(lambda: blue_near(crest), "restore the period")
            key("Escape")
            wait(in_equations, "Esc turns off the coefficient")
            click(286, 267)
            paste("y = x + ２")
            key("End")
            click(521, 478)
            shot("drawing-pull-bound")
            key("Control_L", "a")
            converted = copy_selection()
            assert converted == "y = x + a", converted
            assert field(549) == "2"
            key("Control_L", "z")
            click(286, 267)
            assert copy_selection() == "y = x + ２"
            assert field(549) == "1.5"
            key("Control_L", "y")
            pull((831, 373), (831, 407), "intercept")
            assert field(549) == "1"
            click(762, 667)  # fix a in this row only
            shot("drawing-pull-fixed")
            assert copy_selection() == "y = x + 1"
            key("Control_L", "z")
            key("Control_L", "Return")
            wait(board_open, "return to board with changed intercept")
            key("Control_L", "e")
            wait(lambda: not board_open(), "open the result in Yulang")
            code = copy_selection()
            shot("drawing-pull-code")
            assert "my a = 1.0" in code and r"\x -> x + a" in code, code
            assert "pt(-6.0, -3.0), pt(6.0, 3.0)" in code, code
            assert path.read_text() == before
            key("Escape")
            wait(board_open, "return to the drawing")
            click(1045, 711)
            wait(lambda: code in path.read_text(), "save the pulled coefficient")
            try:
                wait(graph_on_paper, "typeset the line", timeout=45)
            finally:
                shot("drawing-pull-paper")
            undo_on_paper()
            print("paper: pull a wave, change period, cancel, bind a number, insert and undo")
            return
        shot("drawing-plot-open")
        assert copy_selection() == "y = a sin(b x) + c"
        paste("y = 100")
        key("Control_L", "Return")
        assert not board_open()
        click(994, 267)  # fit a constant line outside the initial range
        click(1071, 267)  # equal units
        key("Control_L", "e")
        assert "100.0" in copy_selection()
        key("Escape")
        click(910, 617)
        key("Control_L", "a")
        assert copy_selection() == "97"
        for _ in range(3):
            key("Control_L", "z")
        click(286, 267)
        assert copy_selection() == "y = a sin(b x) + c"
        paste("y = a sin(b x) + c\nx = y² - 2\n(2 cos(t), 2 sin(t))")
        move(800, 431)
        shot("drawing-plot-multi")
        click(926, 267)  # approximate screen intersections
        move(831, 442)
        shot("drawing-plot-crossings")
        click(926, 267)
        paste(" + ")
        key("Control_L", "Return")
        shot("drawing-plot-invalid")
        assert not board_open()
        assert path.read_text() == before
        # Only the broken row is held. Other curves and sliders still work.
        wave = paper_pixels("410x210+624+338")
        drag((397, 549), (429, 549))
        wait(lambda: paper_pixels("410x210+624+338") != wave, "update the wave during a broken equation")
        shot("drawing-plot-recovering")
        key("Control_L", "z")
        key("Control_L", "z")
        # Hit testing uses the visible stroke, not proximity to a sample
        # in world coordinates. A click must not start a pan.
        click(831, 442)
        assert copy_selection() == "y = a sin(b x) + c"
        click(303, 478)  # square the selected right-hand side
        key("Control_L", "a")
        assert copy_selection().startswith("y = (a sin(b x) + c)²\n")
        key("Control_L", "z")
        click(315, 268)  # second curve
        click(533, 510)  # thicker
        key("Control_L", "e")
        assert "width=160" in copy_selection()
        key("Escape")
        key("Control_L", "z")
        click(473, 267)  # delete second equation, keep the circle's ink
        shot("drawing-plot-removed")
        key("Control_L", "a")
        assert copy_selection() == "y = a sin(b x) + c\n(2 cos(t), 2 sin(t))"
        key("Control_L", "z")
        click(496, 549)
        key("Control_L", "a")
        paste("π / 2")
        shot("drawing-plot-number")
        drag((392, 584), (400, 584))
        drag((840, 438), (875, 455))
        shot("drawing-plot-panned")
        key("Control_L", "z")
        key("Control_L", "z")
        click(496, 584)
        key("Control_L", "a")
        assert copy_selection() == "1"
        key("Control_L", "y")
        key("Control_L", "y")
        click(1042, 226)  # reset view while keeping equations and parameters
        key("Control_L", "Return")
        wait(board_open, "return from the graph sheet")
        shot("drawing-plot-applied")
        key("Control_L", "e")
        wait(lambda: not board_open(), "open graph code")
        shot("drawing-plot-code")
        source = copy_selection()
        assert source.startswith("scope(") and "plot_pow(y, 2.0)" in source, source
        assert "plot_xy(" in source and "plot_sin(b * x)" in source, source
        assert "my a = 1.570796" in source and "my b = 1.0" not in source, source
        assert source.count("width=80") == 3, source
        assert "pt(-6.0, -3.0), pt(6.0, 3.0)" in source, source
        click(682, 287)
        first = copy_selection()
        assert first.startswith("plot_y(") and "\n" not in first and "plot_sin" in first, first
        key("Escape")
        wait(board_open, "close the graph code")
        click(1045, 711)
        wait(lambda: source in path.read_text(), "save editable graph")
        wait(graph_on_paper, "typeset graph", timeout=45)
        shot("drawing-plot-paper")
        reopen()
        double_click(449, 720)
        wait(in_equations, "reopen the equations")
        shot("drawing-plot-reopened")
        key("Control_L", "a")
        reopened = copy_selection()
        assert "y = a*sin(b*x) + c" in reopened and "x = y^2 - 2" in reopened, reopened
        key("Left")
        key("Down")
        key("Control_L", "e")
        wait(lambda: not in_equations(), "open single equation source")
        shot("drawing-plot-row")
        row = copy_selection()
        assert row.startswith("plot_x(") and "plot_y(" not in row, row
        paste(row + "\n" + row)
        key("Control_L", "Return")
        shot("drawing-plot-row-invalid")
        key("Control_L", "a")
        paste(row.replace(" - 2.0", "  - 1.25"))
        key("Control_L", "Return")
        wait(in_equations, "return from single equation source")
        shot("drawing-plot-row-updated")
        key("Control_L", "a")
        assert copy_selection() == reopened.replace("y^2 - 2", "y^2 - 1.25")
        key("Control_L", "z")
        key("Control_L", "a")
        assert copy_selection() == reopened
        key("Control_L", "y")
        key("Control_L", "Return")
        wait(board_open, "keep graph with updated row")
        key("Control_L", "e")
        assert copy_selection() == source.replace(" - 2.0", "  - 1.25")
        key("Escape")
        wait(board_open, "return to graph")
        key("Control_L", "z")
        key("Control_L", "e")
        assert copy_selection() == source
        key("Escape")
        wait(board_open, "discard graph edit")
        click(962, 711)
        time.sleep(.5 * PACE)
        undo_on_paper()
        print("paper: graph equations, recovery, source, paper, reopen and undo")
        return
    if os.environ["V3_SHOT_DRAWING"] == "part":
        circle = "draw(circle(pt(14000,5000),1800))"
        knot = "pt( 3750 , 4500 )"
        spline = ("paint(pen(width=100, ink(36, 106, 192)), through(closed=true, tension=0.5, "
                  f"[{knot}, pt(6200,3200), pt(8100,5100), pt(3750,4500)]))")
        original = "\\drawing(20000, 10000, {\n    " + spline + "\n    " + circle + "\n})"
        paste(original)
        click(434, 429)
        key("Control_L", "e")
        shot("drawing-part-point")
        assert copy_selection() == knot
        paste("pt(3000, 4200), pt(3150, 4000)")
        key("Control_L", "Return")
        shot("drawing-part-invalid")
        assert not board_open() and path.read_text() == before
        key("Control_L", "a")
        paste("pt(3050, 4275)")
        key("Control_L", "Return")
        wait(board_open, "accept point without touching neighbouring calls")
        changed = original.replace(knot, "pt(3050, 4275)").replace("3750,4500", "3050,4275")
        key("Control_L", "Shift_L", "e")
        key("Control_L", "a")
        selected = copy_selection()
        assert selected == changed.splitlines()[1].strip(), selected
        shot("drawing-part-shape")
        paste(selected + "\n" + circle)
        key("Control_L", "Return")
        assert not board_open()
        key("Escape")
        wait(board_open, "discard shape-only edit")
        click(1012, 590)
        assert copy_selection() == changed
        key("Control_L", "z")
        click(1012, 590)
        assert copy_selection() == original
        key("Control_L", "y")
        click(1012, 590)
        assert copy_selection() == changed
        click(841, 449)
        key("Control_L", "e")
        assert copy_selection() == circle
        new = "draw(rect(pt(13500,3000), pt(16000,6700)))"
        paste(new)
        key("Control_L", "Return")
        wait(board_open, "replace only the circle")
        assert path.read_text() == before
        click(1045, 711)
        wait(lambda: changed.replace(circle, new) in path.read_text(), "commit both scoped edits")
        wait(drawing_on_paper, "typeset both objects", timeout=45)
        shot("drawing-part-paper")
        undo_on_paper()
        print("paper: edit isolated points and shapes, aliases, rejection, cancel and undo")
        return
    if os.environ["V3_SHOT_DRAWING"] == "transfer":
        # A manually emptied, one-line command must remain editable.
        click(1059, 225)
        key("Control_L", "a")
        empty = r"\drawing(20000, 10000, {})"
        paste(empty)
        click(1050, 185)
        wait(board_open, "return from an empty drawing")
        click(1059, 225)
        key("Control_L", "a")
        assert copy_selection() == empty
        click(1050, 185)
        wait(board_open, "reopen the one-line drawing")
        # A complete drawing copied from the offline editor. Its dimensions
        # differ from the default 20 × 10 em canvas.
        leaf = r"""\drawing(20000, 11000, {
    paint(pen(width=80, fill=just ink(221, 234, 231), ink(9, 105, 85)), through(closed=true, corners=[0, 3], [pt(2200, 8400), pt(4450, 4620), pt(9400, 2470), pt(17600, 1600), pt(14500, 6260), pt(9150, 8200), pt(5200, 8810)]))
})"""
        paste(leaf)
        assert copy_selection() == leaf
        paste(leaf + "\nunsupported()")
        shot("drawing-transfer-invalid")
        assert copy_selection() == leaf
        key("Control_L", "z")
        shot("drawing-transfer-empty")
        key("Control_L", "y")
        assert copy_selection() == leaf
        paste(r"\drawing(10000, 7000, { draw(through([pt(1000, 2000), pt(6000, 3000)])) })")
        item = copy_selection()
        assert item == "\\drawing(20000, 11000, {\n    draw(through([pt(1000, 2000), pt(6000, 3000)]))\n})", item
        click(1015, 604)
        combined = copy_selection()
        assert combined.count("through(") == 2 and "corners=[0, 3]" in combined, combined
        key("Page_Down")
        assert copy_selection() == item
        key("Page_Up")
        assert copy_selection() == leaf
        key("Shift_L", "Page_Up")
        assert copy_selection() == leaf
        shot("drawing-transfer-order")
        click(1015, 604)
        reordered = copy_selection()
        assert reordered.index("pt(1000,") < reordered.index("corners=")
        key("Control_L", "z")
        click(1015, 604)
        assert copy_selection() == combined
        key("Control_L", "z")
        assert copy_selection() == leaf
        shot("drawing-transfer")
        assert path.read_text() == before
        click(1045, 730)
        wait(lambda: leaf in path.read_text(), "apply the complete pasted spline")
        # Observe ink and the undimmed page together. Two separate captures
        # can see the old board's green leaf and then an empty page.
        wait(lambda: drawing_on_paper("096955", "96f6e2"), "green ink on paper", timeout=45)
        shot("drawing-transfer-paper")
        reopen()
        assert copy_selection() == leaf
        click(962, 730)
        time.sleep(.5 * PACE)
        undo_on_paper()
        print("paper: empty draft, clipboard import, reject a program, restack, undo, apply and reopen")
        return
    if os.environ["V3_SHOT_DRAWING"] in ("knots", "corners", "precision", "transform"):
        # Start at fit zoom. The grid is 500 drawing units (19.85 pixels).
        def source(point=None):
            click(1059, 225)
            if point:
                shot("drawing-" + os.environ["V3_SHOT_DRAWING"] + "-code")
                selected = copy_selection()
                assert selected == point, (selected, point)
            key("Control_L", "a")
            text = copy_selection()
            key("Right")
            click(1050, 185)
            wait(board_open, "return from point source")
            return text

        def held(name, action):
            code = x.XKeysymToKeycode(display, x.XStringToKeysym(name.encode()))
            xt.XTestFakeKeyEvent(display, code, 1, 0)
            try:
                action()
            finally:
                xt.XTestFakeKeyEvent(display, code, 0, 0)
                x.XFlush(display)

        def button(which, down):
            xt.XTestFakeButtonEvent(display, which, int(down), 0)
            x.XFlush(display)
            time.sleep(.15 * PACE)

        click(763, 185)
        click(345, 225)  # blue ink, also the paper readiness probe
        if os.environ["V3_SHOT_DRAWING"] == "transform":
            for pt in [(563, 449), (642, 349), (801, 389), (762, 508), (603, 548), (563, 449)]:
                click(*pt)
            click(625, 225)
            click(801, 389)
            key("c")
            key("Escape")
            original = source()
            assert "corners=[2]" in original and "fill=just " in original, original
            key("t")
            shot("drawing-transform-box")
            drag((563, 349), (524, 329))
            stretched = source()
            assert "pt(6000, 4750)" in stretched and "pt(13000, 3100)" in stretched, stretched
            key("Control_L", "z")
            assert source() == original
            key("t")
            move(682, 321)
            mouse(True)
            held("Shift_L", lambda: (move(810, 448), shot("drawing-transform-turn"), mouse(False)))
            key("Escape")
            turned = source()
            assert "pt(10000, 2000), pt(12500, 4000), pt(11500, 8000)" in turned, turned
            assert "corners=[2]" in turned and "fill=just " in turned, turned
            key("Control_L", "z")
            click(563, 449)
            held("Control_L", lambda: click(801, 389))
            key("t")
            drag((682, 419), (702, 439))
            shot("drawing-transform-group")
            key("Escape")
            moved = source()
            assert moved == original.replace("7000, 5000", "7500, 5500").replace("13000, 3500", "13500, 4000"), moved
            key("Control_L", "z")
            assert source() == original
            click(962, 711)
            assert path.read_text() == before
            print("paper: scale and turn, keep corners and ink, move a selection, undo")
            return
        if os.environ["V3_SHOT_DRAWING"] == "precision":
            for px in [404, 563, 801, 960]:
                click(px, 449)
            key("Return")
            original = source()
            assert "pt(7000, 5000), pt(13000, 5000)" in original, original
            move(682, 449)
            for down in [1, 0, 1]:  # hold the second press to pull the stroke
                xt.XTestFakeButtonEvent(display, 1, down, 0)
            x.XFlush(display)
            move(682, 329)
            shot("drawing-precision-pull")
            mouse(False)
            raised = source("pt(10000, 2000)")
            assert raised == original.replace("pt(13000,", "pt(10000, 2000), pt(13000,"), raised
            key("Control_L", "z")
            assert source() == original
            key("Control_L", "y")
            click(1059, 225)
            click(634, 287)  # second knot in the preview
            assert copy_selection() == "pt(7000, 5000)"
            formatted = raised.replace(", pt(", ",\n        pt(")
            key("Control_L", "a")
            paste(formatted)
            click(729, 287)
            assert copy_selection() == "pt(13000, 5000)"
            shot("drawing-precision-code")
            click(1050, 185)
            wait(board_open, "back from the hand-formatted source")
            assert source("pt(13000, 5000)") == formatted
            key("Control_L", "z")
            assert source() == raised
            key("Control_L", "y")
            key("Alt_L", "Right")
            result = formatted.replace("pt(13000,", "pt(13001,")
            assert source("pt(13001, 5000)") == result
            assert path.read_text() == before
            click(1045, 711)
            wait(lambda: result in path.read_text(), "preserve custom layout")
            wait(drawing_on_paper, "typeset a hand-formatted spline", timeout=45)
            reopen()
            assert source() == result
            click(962, 711)
            time.sleep(.5 * PACE)
            undo_on_paper()
            print("paper: pull a span, preview-to-source selection, format, nudge and reopen")
            return
        if os.environ["V3_SHOT_DRAWING"] == "corners":
            for pt in [(384, 548), (464, 429), (662, 349), (940, 349),
                       (821, 488), (642, 548), (503, 568)]:
                click(*pt)
            key("Return")
            click(940, 349)
            key("c")
            original = source("pt(16500, 2500)")
            assert "corners=[3]" in original, original
            click(592, 670)  # split at the corner
            assert source().count("through(") == 2
            key("Return")
            move(940, 349)
            shot("drawing-corners-join")
            held("Control_L", lambda: click(940, 349))
            assert source("pt(16500, 2500)") == original
            key("Control_L", "z")
            assert source().count("through(") == 2
            key("Control_L", "y")
            click(684, 225)  # close, keep both the shape and its pen
            click(625, 225)
            click(384, 548)
            key("c")
            move(910, 583)
            shot("drawing-corners-leaf", delay=.8)
            if inverted:
                def board_colors(ink, white):
                    frame = paper_pixels("782x386+290+255")
                    return bytes.fromhex(ink) in frame and (b"\xff" if white else b"\0") * 24 in frame

                assert board_colors("3f85db", False)
                click(929, 225)
                wait(lambda: board_colors("246ac0", True), "inspect original ink")
                shot("drawing-corners-original")
                click(929, 225)
                wait(lambda: board_colors("3f85db", False), "return to paper colors")
            leaf = source("pt(2500, 7500)")
            assert "closed=true, corners=[0, 3]" in leaf and "fill=just " in leaf and "ink(36, 106, 192)" in leaf, leaf
            click(940, 349)
            click(595, 670)  # cut immediately before the chosen point
            opened = source("pt(16500, 2500)")
            assert "closed=true" not in opened and "fill=just " not in opened, opened
            assert "corners=[0, 4], [pt(16500, 2500), pt(13500, 6000)" in opened, opened
            key("Control_L", "z")
            click(435, 670)
            paste("999999")
            key("Return")
            shot("drawing-corners-invalid")
            key("Escape")
            assert source() == leaf
            assert path.read_text() == before
            click(1045, 711)
            wait(lambda: leaf in path.read_text(), "save corners")
            wait(drawing_on_paper, "typeset closed spline with corners", timeout=45)
            shot("drawing-corners-paper")
            reopen()
            click(940, 349)
            assert source("pt(16500, 2500)") == leaf
            key("c")
            assert source() == leaf.replace("corners=[0, 3]", "corners=[0]")
            click(962, 711)
            time.sleep(.5 * PACE)
            assert leaf in path.read_text()
            print("paper: corner selection, split and rejoin, open at a point, undo and typeset")
            return
        for pt in [(345, 528), (444, 389), (563, 508), (702, 349), (841, 528), (1000, 449)]:
            click(*pt)
        key("Return")
        click(444, 389)
        key("Right")
        key("Shift_L", "Up")
        key("Alt_L", "Right")
        shot("drawing-knots-nudge")
        original = source("pt(4051, 3000)")
        assert "pt(1500, 7000), pt(4051, 3000), pt(7000, 6500)" in original, original

        click(436, 670)  # X
        paste("４７５１")
        key("Tab")
        paste("3240")
        shot("drawing-knots-number")
        key("Return")
        click(810, 225)  # tension, single percentage points
        paste("17")
        key("Return")
        click(697, 671)  # show the curvature comb
        move(928, 632)
        shot("drawing-knots-selected")
        revised = source("pt(4751, 3240)")
        assert revised == original.replace("4051, 3000", "4751, 3240").replace(
            "through([", "through(tension=0.17, ["), revised
        drag((809, 225), (859, 225))
        assert "tension=0.42" in source()
        key("Control_L", "z")  # the whole scrub is one edit
        assert source() == revised

        held("Control_L", lambda: click(563, 508))
        key("Shift_L", "Down")
        shot("drawing-knots-group", delay=.8)
        grouped = revised.replace("4751, 3240", "4751, 3740").replace("7000, 6500", "7000, 7000")
        assert source() == grouped
        click(682, 671)  # align Y to the last selected point
        assert source() == grouped.replace("4751, 3740", "4751, 7000")
        key("Control_L", "z")
        key("Delete")
        cut = source()
        assert cut.count("pt(") == 4 and "pt(4751" not in cut and "pt(7000," not in cut, cut
        key("Control_L", "z")
        key("Control_L", "a")
        key("Delete")  # minimum number of knots, no object deletion
        shot("drawing-knots-min")
        assert source() == grouped
        key("Escape")
        drag((406, 315), (609, 562))  # marquee
        key("Left")
        assert source() == grouped.replace("4751, 3740", "4701, 3740").replace("7000, 7000", "6950, 7000")
        key("Control_L", "z")
        click(697, 350)
        click(592, 670)  # split at knot 4, keep one shared position
        shot("drawing-knots-split")
        split = source()
        assert split.count("through(") == 2 and split.count("pt(10500, 2500)") == 2, split
        key("Control_L", "z")
        assert source("pt(10500, 2500)") == grouped

        click(345, 528)
        key("Return")
        click(305, 449)
        key("Escape")
        assert source() == grouped
        click(592, 670)  # extend from the start
        click(305, 449)
        key("BackSpace")
        key("Control_L", "y")
        move(390, 304)
        shot("drawing-knots-extend")
        key("Return")
        extended = grouped.replace("pt(1500, 7000)", "pt(500, 5000), pt(1500, 7000)")
        assert source("pt(500, 5000)") == extended

        move(563, 528)
        for _ in range(2):
            button(4, True)
            button(4, False)
        button(2, True)
        move(630, 478)
        button(2, False)
        shot("drawing-knots-zoom")
        key("Control_L", "0")
        assert source() == extended
        assert path.read_text() == before
        click(1045, 711)
        wait(lambda: extended in path.read_text(), "commit point edits")
        wait(drawing_on_paper, "typeset edited spline", timeout=45)
        reopen()
        click(563, 528)
        key("Down")
        shot("drawing-knots-reopened")
        assert source("pt(7000, 7050)") == extended.replace("7000, 7000", "7000, 7050")
        click(962, 711)
        time.sleep(.5 * PACE)
        undo_on_paper()
        print("paper: knot selection, numeric edits, grouping, split, extend, zoom, reopen and undo")
        return
    if os.environ["V3_SHOT_DRAWING"] == "through":
        def code():
            click(1059, 225)
            key("Control_L", "a")
            text = copy_selection()
            key("Right")
            shot("drawing-through-code")
            click(1050, 185)
            wait(board_open, "return from the spline source")
            return text

        click(763, 185)
        for pt in [(345, 528), (444, 389), (563, 508), (702, 349), (841, 528), (941, 587)]:
            click(*pt)
        key("BackSpace")
        move(1000, 449)
        shot("drawing-through-preview")
        click(1000, 449)
        key("Return")
        shot("drawing-through-open")
        double_click(424, 634)
        shot("drawing-through-added")
        assert code().count("pt(") == 7
        shift = x.XKeysymToKeycode(display, x.XStringToKeysym(b"Shift_L"))
        xt.XTestFakeKeyEvent(display, shift, 1, 0)
        click(634, 424)
        xt.XTestFakeKeyEvent(display, shift, 0, 0)
        x.XFlush(display)
        drag((563, 508), (563, 548))
        shot("drawing-through-moved")
        click(865, 225)  # tension +
        click(865, 225)
        shot("drawing-through-tight")
        click(763, 185)
        click(345, 225)  # blue
        for pt in [(920, 310), (980, 369), (920, 429), (861, 369), (920, 310)]:
            click(*pt)
        click(626, 225)  # fill the closed curve
        shot("drawing-through-closed")
        click(683, 225)  # open it and check that the fill is gone
        shot("drawing-through-unclosed")
        opened = code()
        assert opened.count("through(") == 2 and opened.count("pt(") == 10, opened
        assert "closed=true" not in opened and "fill=just " not in opened, opened
        click(683, 225)  # close it again with its previous fill
        text = code()
        assert text.count("through(") == 2 and text.count("pt(") == 10, text
        assert "pt(7000, 7500)" in text and "tension=0.20" in text, text
        assert "fill=just " in text and "through(closed=true, " in text, text
        click(1045, 711)
        wait(lambda: text in path.read_text(), "commit two editable splines")
        wait(drawing_on_paper, "typeset the two splines", timeout=45)
        shot("drawing-through-paper")
        reopen()
        shot("drawing-through-reopened")
        assert code() == text
        click(962, 711)
        time.sleep(.5 * PACE)
        key("Control_L", "z")
        wait(lambda: path.read_text() == before, "undo both splines")
        wait(lambda: not drawing_on_paper(), "remove both splines from paper", timeout=30)
        print("paper: open and closed splines, point edits, tension, source round trip, undo")
        return
    if os.environ["V3_SHOT_DRAWING"] == "paths":
        click(1059, 225)
        shot("drawing-blank")
        click(780, 185)
        shot("drawing-example")
        key("Control_L", "a")
        assert "draw(circle(" in copy_selection()
        click(973, 185)  # discard the code-only example
        wait(board_open, "back to empty board")
        click(396, 186)  # ellipse constrained to a circle
        shift = x.XKeysymToKeycode(display, x.XStringToKeysym(b"Shift_L"))
        xt.XTestFakeKeyEvent(display, shift, 1, 0)
        drag((345, 389), (464, 481))
        xt.XTestFakeKeyEvent(display, shift, 0, 0)
        x.XFlush(display)
        key("Control_L", "d")
        key("Shift_L", "Right")
        key("Right")
        shot("drawing-duplicate")
        click(1059, 225)
        key("Control_L", "a")
        circles = copy_selection()
        assert "circle(pt(3000, 5000), 1500)" in circles, circles
        assert "circle(pt(4050, 5500), 1500)" in circles, circles
        click(1050, 185)
        wait(board_open, "two editable circles")
        key("Delete")
        click(404, 449)
        key("Delete")
        click(647, 185)  # curve
        drag((345, 468), (625, 468))
        drag((483, 376), (485, 309))
        shot("drawing-curve")
        click(702, 185)  # polygon
        click(374, 225)
        click(626, 225)
        for vertex in [(820, 328), (980, 429), (920, 550), (722, 520)]:
            click(*vertex)
        key("BackSpace")
        click(744, 488)
        key("Return")
        wait(lambda: bytes.fromhex("126759") * 8 in paper_pixels("84x26+1006+697"),
             "finish the polygon with Enter")
        shot("drawing-polygon")
        click(541, 185)  # freehand
        click(345, 225)
        move(389, 549)
        mouse(True)
        for xy in [(468, 514), (503, 560), (560, 501), (644, 562)]:
            move(*xy)
        mouse(False)
        shot("drawing-paths")
        click(466, 672)  # convert the hand-drawn polyline into a spline
        shot("drawing-smoothed")
        click(1059, 225)
        key("Control_L", "a")
        assert "through(" in copy_selection()
        click(1050, 185)
        wait(board_open, "smooth freehand drawing")
        key("Control_L", "z")
        click(1059, 225)
        key("Control_L", "a")
        code = copy_selection()
        assert "circle(" not in code
        for shape in ["quadratic(", "polygon(", "polyline(", "fill=just "]:
            assert shape in code, (shape, code)
        cubic = "draw(bezier(pt(9200, 2200), pt(11700, 800), pt(10900, 5600), pt(13300, 4000)))"
        assert code.endswith("})"), repr(code[-15:])
        paste(code[:-2] + "    " + cubic + "\n})")
        key("Control_L", "a")
        assert cubic in copy_selection()
        key("Right")
        shot("drawing-path-code")
        click(1050, 185)  # return from Yulang
        wait(board_open, "cubic path in graphical view")
        key("Control_L", "z")
        key("Control_L", "y")
        shot("drawing-bezier")
        click(1045, 711)
        wait(lambda: "bezier(" in path.read_text(), "committed paths")
        wait(drawing_on_paper, "typeset curves", timeout=30)
        shot("drawing-path-paper")
        reopen()
        click(1059, 225)
        key("Control_L", "a")
        assert "bezier(" in copy_selection()
        click(962, 711)
        time.sleep(.5 * PACE)
        key("Control_L", "z")
        wait(lambda: path.read_text() == before, "one undo for all paths")
        wait(lambda: not drawing_on_paper(), "drawing removed from paper", timeout=30)
        shot("drawing-undone")
        print("paper: sample circle, quadratic, polygon vertices, freehand, cubic code and board undo")
        return

    click(626, 225)  # filled shapes
    drag((345, 389), (544, 509))
    click(396, 186)
    click(344, 225)
    drag((820, 368), (1018, 528))
    click(491, 186)
    click(286, 225)
    drag((562, 449), (800, 449))
    for label, center in [("観測", (444, 449)), ("結果", (919, 449)), ("計算", (681, 389))]:
        click(595, 186)
        key("Control_L", "a")
        paste(label)
        click(*center)
    shot("drawing-board")
    assert path.read_text() == before, "a gesture edited the manuscript"
    click(1059, 225)
    shot("drawing-code")
    key("Control_L", "a")
    code = copy_selection()
    assert code.startswith(r"\drawing(") and "計算" in code, code
    paste(code[:-1])
    shot("drawing-invalid")
    click(1050, 711)
    assert path.read_text() == before, "incomplete draft changed the document"
    click(590, 473)
    key("Control_L", "a")
    paste(code.replace("計算", "変換"))
    shot("drawing-fixed")
    click(1050, 711)
    wait(lambda: r"\drawing(" in path.read_text(), "inserted drawing")
    saved = path.read_text()
    assert saved.count("use std::mark::drawing::*") == 1
    if os.environ["V3_SHOT_DRAWING"] == "indent":
        start = saved.index(r"\place(")
        end = saved.index("})}", start)
        assert saved[:start].endswith("\n    ")
        assert saved[end - 5:end] == "\n    "
        assert all(not line or line.startswith("    ") for line in saved[start:end].splitlines()[1:])
    for expected in ["rect(", "ellipse(", "polyline(", "fill=just ", "観測", "結果", "変換"]:
        assert expected in saved, (expected, saved)
    wait(drawing_on_paper, "typeset drawing", timeout=30)
    shot("drawing-paper")
    # A floating drawing does not move when the title or text above it
    # changes. Wait for both so the double click uses the restored map.
    if slide:
        text_row = paper_pixels("255x82+305+131")
    paste("追記")
    wait(lambda: "追記" in path.read_text(), "continue writing after inserting a drawing")
    continued = path.read_text()
    assert continued.replace("追記", "", 1) == saved
    assert continued.index("...") < continued.index("追記") < continued.index(r"\drawing(")
    if slide:
        wait(lambda: paper_pixels("255x82+305+131") != text_row,
             "typeset the new slide text", timeout=30)
    key("Control_L", "z")
    wait(lambda: path.read_text() == saved, "undo typing after drawing")
    wait(drawing_on_paper, "drawing after undo", timeout=30)
    if slide:
        wait(lambda: paper_pixels("255x82+305+131") == text_row,
             "restore slide text and source map", timeout=30)
    reopen()
    shot("drawing-reopen")
    drag((384, 406), (404, 426))
    key("Control_L", "z")
    key("Control_L", "y")
    shot("drawing-moved")
    click(1045, 711)
    wait(lambda: path.read_text() != saved, "edited drawing")
    edited = path.read_text()
    assert edited.count(r"\drawing(") == 1 and "変換" in edited
    key("Control_L", "z")
    wait(lambda: path.read_text() == saved, "undo drawing change")
    key("Control_L", "z")
    wait(lambda: path.read_text() == before, "undo drawing and import together")
    wait(lambda: not drawing_on_paper(), "drawing removed from paper", timeout=30)
    shot("drawing-undone")
    print("paper: draw, label, edit and repair Yulang, insert, reopen, move and undo")


def dark_pdf_sample(root):
    # Native Yulang vectors on one slide, a single-page PDF on the next.
    header, first, _ = (root / SLIDES).read_text().split(r"\slide[", 2)
    original = header + r"\slide[" + first
    plot = runpy.run_path(str(ROOT / "scripts/test-v3-diagnostics.py"))["plot_pdf"]
    (root / "観測値.pdf").write_bytes(plot())
    (root / PAPER).write_text(original + r"""\slide[二つの曲線を比べる]{
\place(x=360, y=82, width=330, height=132){\image("観測値.pdf")}

観測値を $f(t)$ と $g(t)$ で表す。

二つの値が等しくなる時刻を考えよう。

$$ f(t) = g(t) $$
}
""")


def exercise_dark_pdf(directory, start):
    global client
    pref = directory / "local/appearance.json"
    files = [directory / "papers" / f for f in (PAPER, "観測値.pdf")]
    before = [f.read_bytes() for f in files]

    def appearance(dark):
        active = bytes.fromhex("20453f" if dark else "e2f1eb") * 12
        click(1238, 20)
        wait(lambda: active in paper_pixels("60x28+355+110"), "open settings")
        click(658, 123)
        wait(lambda: active in paper_pixels("60x28+631+110"), "open appearance")

    def saved(dark, invert):
        def matches():
            style = json.loads(pref.read_text()) if pref.is_file() else {}
            return style.get("dark") == dark and style.get("invert_pdf_lightness") == invert

        wait(matches, "save PDF preferences")
        move(619, 312)

    def close():
        click(1006, 64)
        move(1038, 188)

    def page(inverted):
        curve = bytes.fromhex("8df7ff" if inverted else "006a72")
        point = bytes.fromhex("d55a40" if inverted else "bf442a")
        paper = (b"\0" if inverted else b"\xff") * 150

        def visible():
            image = paper_pixels("235x130+714+230")
            return curve in image and point in image and paper in image

        wait(visible, "red point and turquoise line on the first page", timeout=60)

        image = None

        def figure():
            nonlocal image
            image = paper_pixels("290x106+673+664")
            return min(image) < 95 and max(image) > 160

        wait(figure, "embedded PDF on the adjacent page", timeout=60)
        return image

    original = page(False)
    shot("pdf-light")
    appearance(False)
    click(358, 276)
    saved(True, False)
    close()
    assert page(False) == original, "dark UI alone changed the PDF"
    shot("pdf-original")
    appearance(True)
    click(260, 318)
    saved(True, True)
    shot("pdf-settings")
    close()
    inverted = page(True)
    shot("pdf-inverted")

    # Allow rounding at filtered edges on the lower resolution neighbour.
    def colors(frame):
        return zip(frame[::3], frame[1::3], frame[2::3])

    error = 0
    for a, b in zip(colors(original), colors(inverted)):
        shift = 255 - min(a) - max(a)
        error += sum(abs(x + shift - y) for x, y in zip(a, b))
    assert error < len(original), "the embedded PDF did not preserve hue"

    # Disable the option without leaving dark mode. The cached pages must
    # return to the exact source colors even after multiple changes.
    appearance(True)
    click(260, 318)
    saved(True, False)
    close()
    assert page(False) == original, "turning off inversion changed the PDF"
    appearance(True)
    click(260, 318)
    saved(True, True)
    close()
    assert page(True) == inverted, "repeated inversion drifted"

    appearance(True)
    click(278, 276)
    saved(False, True)
    close()
    assert page(False) == original, "returning to light changed the PDF"
    appearance(False)
    click(358, 276)
    saved(True, True)
    client.terminate()
    client.wait(timeout=8)
    client = start()
    assert page(True) == inverted, "the saved setting did not apply on startup"

    click(348, 224)
    for _ in range(4):
        key("Shift_L", "Right")
    assert copy_selection() == "角を丸く", "select text on the dark slide"
    shot("pdf-selection")
    key("Right")

    # Bring the lower-resolution neighbour into focus and let it repaint.
    # Even at the end of the stack the whole chart fits above y=620.
    key("Page_Down")

    def focused_chart():
        image = paper_pixels("308x290+660+330")
        return inverted[:3] * 60 in image and max(image) > 160 and b"\xff" * 90 not in image

    wait(focused_chart, "inverted PDF after a page turn", timeout=45)
    shot("pdf-next")
    key("Page_Up")
    page(True)

    output = directory / "確認用.pdf"
    manuscript_tool("pdf")
    wait(lambda: bytes.fromhex("20453f") * 20 in paper_pixels("150x27+310+177"), "save dialog")
    key("Control_L", "a")
    paste(str(output))
    key("Return")
    wait(output.is_file, "export from the dark preview", timeout=60)
    assert output.read_bytes().startswith(b"%PDF-")
    if shutil.which("pdftoppm"):
        rendered = sp.check_output(["pdftoppm", "-singlefile", "-r", "72", output])
        assert b"\xff" * 300 in rendered and bytes.fromhex("006a72") in rendered
    assert [f.read_bytes() for f in files] == before
    print("paper: PDF lightness, vector hues, two pages, export, light mode and restart passed")


def format_sample():
    header = (ROOT / "crates/fuzukue/src/v3/document.yu").read_text().split("...", 1)[0]
    return header.replace("新しい原稿", "星空の観察ノート") + """...

\\title: 星空の観察ノート

#:paper 星を見つける
天体観測の記録を読み返す。

望遠鏡を向ける

倍率は x^2 とする。

見えた星をスケッチしておこう。
"""


def format_ready():
    region = paper_pixels("445x240+360+230")
    return min(region) < 65 and max(region) > 200


def exercise_format(source, before, inverted):
    def choose(x_pos, y_pos, n=2):
        move(x_pos, y_pos)
        for _ in range(n):
            for down in (1, 0):
                xt.XTestFakeButtonEvent(display, 1, down, 0)
        x.XFlush(display)

    wait(format_ready, "format sample", timeout=50)
    shot("format-sample")
    active = bytes.fromhex("254b43" if inverted else "daf1e9")

    def selected(why):
        wait(lambda: active * 12 in paper_pixels("665x220+260+223"),
             why, timeout=30)

    def copied(expected):
        value = copy_selection()
        assert value == expected, (value, expected)

    choose(403, 347, 3)
    selected("paragraph selection")
    shot("format-paragraph")
    copied("望遠鏡を向ける")
    click(906, 348)
    copied("望遠鏡を向ける")
    key("Escape")
    wait(lambda: active * 12 not in paper_pixels("590x220+260+223"),
         "dismiss selection controls")
    move(455, 325)
    for down in (1, 0, 1):
        xt.XTestFakeButtonEvent(display, 1, down, 0)
    x.XFlush(display)
    move(408, 325)
    mouse(False)
    selected("drag across words")
    copied("天体観測の記録")
    choose(401, 325)
    selected("paper formatting controls")
    shot("format-word")
    copied("天体観測")
    plain_ink = paper_pixels("46x11+380+319")
    click(570, 325)
    marked = "use std::mark::print::*\n" + before
    bold = marked.replace("天体観測", "\\strong[天体観測]")
    wait(lambda: source() == bold, "one click adds the import and emphasis")
    selected("selected text retained after emphasis")
    wait(lambda: paper_pixels("46x11+380+319") != plain_ink, "bold ink", timeout=30)
    shot("format-bold")
    # Both shortcuts arrive before the first new frame from the compositor.
    key("Control_L", "u", delay=0)
    key("Control_L", "Shift_L", "x")
    both = bold.replace("天体観測", "\\underline[天体観測]")
    struck = both.replace("天体観測", "\\strike[天体観測]")
    wait(lambda: source() == struck, "successive shortcuts without waiting for layout")
    key("Control_L", "Shift_L", "x")
    wait(lambda: source() == both, "nested underline")
    selected("underline applied")
    def underline_drawn():
        sample = paper_pixels("51x5+378+331")
        return any(bytes([g]) * 100 in sample for g in (127, 128))

    wait(underline_drawn, "underline drawn", timeout=35)
    shot("format-combined")
    # The first click opens the original spelling, moving the rendered
    # word. The second must select the word we actually clicked on.
    choose(401, 325)
    copied("天体観測")
    key("Control_L", "backslash")
    wait(lambda: source() == marked, "clear nested styles without removing the import")
    key("Control_L", "z")
    wait(lambda: source() == both, "undo clear")
    copied("天体観測")
    paste("夜空")
    wait(lambda: source() == both.replace("天体観測", "夜空"), "type over styled text")
    key("Control_L", "z")
    wait(lambda: source() == both, "undo typing")
    for restored in (struck, both, bold, before):
        key("Control_L", "z")
        wait(lambda: source() == restored, "one undo per style, including the import")
    wait(lambda: active * 10 in paper_pixels("46x32+658+309"),
         "ordinary paragraph selected after undo", timeout=30)
    shot("format-undone")
    choose(403, 347)
    selected("heading selection")
    shot("format-heading-word")
    copied("望遠鏡")
    key("Control_L", "2")
    heading = before.replace("望遠鏡を", "## 望遠鏡を")
    wait(lambda: source() == heading, "promote line to heading")
    selected("heading applied")
    shot("format-heading")
    key("Control_L", "0")
    wait(lambda: source() == before, "restore body paragraph")
    selected("ordinary text again")
    click(421, 369)
    for _ in range(3):
        key("Shift_L", "Right")
    copied("x^2")
    key("Control_L", "Shift_L", "m")
    wait(lambda: source() == before.replace("x^2", "$x^2$"), "inline math")
    selected("inline formula selected")
    shot("format-math")
    key("Control_L", "Shift_L", "m")
    wait(lambda: source() == before, "math back to text")
    selected("text restored")
    choose(410, 294, 3)
    copied("星を見つける")
    key("Control_L", "2")
    renamed = before.replace("#:paper", "##:paper")
    wait(lambda: source() == renamed, "keep the heading label")
    selected("labeled heading")
    shot("format-label")
    key("Control_L", "0")
    assert source() == renamed, "never discard the anchor"
    key("Control_L", "1")
    wait(lambda: source() == before, "restore labeled heading")
    selected("heading restored")
    key("Escape")
    shot("format-restored")
    print("paper: word, reverse drag, paragraph, nested styles, undo, headings, labels and math passed")


def exercise_paper_edit(api, directory, inverted=False):
    underline = bytes.fromhex("79d7bc" if inverted else "469c88")
    warning = bytes.fromhex("49342d" if inverted else "fff5e9")

    def source():
        return api("sync", "snapshot", file=PAPER, app_id="studio")["source"]

    def open_command():
        return underline * 4 in paper_pixels("510x130+330+382")

    def diagnostic():
        return warning * 20 in paper_pixels("750x200+240+640")

    before = (directory / "papers" / PAPER).read_text()
    if os.environ.get("V3_SHOT_PAPER_EDIT") == "format":
        return exercise_format(source, before, inverted)
    if os.environ.get("V3_SHOT_PAPER_EDIT") == "indent":
        def typeset():
            region = paper_pixels("280x132+370+280")
            return (min(region) < 85 and max(region) == 255) or diagnostic()

        def exposed():
            return underline * 4 in paper_pixels("480x96+340+300")

        wait(typeset, "indented theorem", timeout=45)
        shot("indent-paper")
        assert not diagnostic()
        # Saving the shared editor and installing the new map are separate
        # events. Wait for the line we are about to click after an undo.
        math = paper_pixels("120x16+438+339")
        last_line = paper_pixels("362x18+555+360")
        click(387, 348)
        wait(exposed, "open only the proof header")
        shot("indent-header")
        key("Escape")
        wait(lambda: not exposed(), "close the proof header")
        key("Right")  # cross the newline and the four structural spaces
        paste("任意の")
        changed = before.replace("奇数を", "任意の奇数を")
        wait(lambda: source() == changed, "insert at the first visible column")
        shot("indent-edit")
        key("Control_L", "z")
        wait(lambda: source() == before and paper_pixels("120x16+438+339") == math,
             "undo proof edit")
        click(475, 348)
        wait(exposed, "math inside the proof")
        shot("indent-math")
        key("Escape")
        wait(lambda: not exposed(), "close the formula")
        click(537, 348)
        key("End")
        key("Return")
        continued = before.replace("と書く。", "と書く。\n    ")
        wait(lambda: source() == continued, "keep the existing four-space indent")
        # Pause long enough for the compositor to replace the provisional
        # line. A blank indented line has no ink of its own in the PDF.
        shot("indent-blank", delay=2.5)
        caret = bytes.fromhex("8acaff" if inverted else "1463d0")
        assert caret in paper_pixels("680x112+316+316"), "caret on an empty line"
        paste("式を展開する。")
        added = continued.replace("と書く。\n    ", "と書く。\n    式を展開する。")
        wait(lambda: source() == added, "type a new line inside the proof")
        shot("indent-continued")
        key("Control_L", "z")
        key("Control_L", "z")
        wait(lambda: source() == before and paper_pixels("362x18+555+360") == last_line,
             "undo the text and the line break", timeout=30)

        # Create a sibling block while only the paper is visible. It is
        # incomplete until the first nonblank body line has been entered.
        click(617, 369)
        key("End")
        paste("\n\n\\proof:")
        key("Return")
        marker = "\n\n\\my conclusion:"
        opening = before.replace(marker, "\n\n\\proof:\n  " + marker)
        wait(lambda: source() == opening and diagnostic(), "new body on paper", timeout=30)
        shot("indent-new")
        paste("別の証明。")
        sibling = opening.replace(marker, "別の証明。" + marker)
        wait(lambda: source() == sibling and not diagnostic(), "continue composing on paper", timeout=30)
        shot("indent-sibling")
        for _ in range(3):
            key("Control_L", "z")
        wait(lambda: source() == before and not diagnostic(), "undo the extra block", timeout=30)

        manuscript_tool("source")
        key("Control_L", "End")
        paste("\n\\proof:")
        key("Return")
        broken = before + "\n\\proof:\n  "
        wait(lambda: source() == broken and diagnostic(), "empty indented body", timeout=30)
        shot("indent-missing")
        key("Control_L", "Home")
        click(264, 805)  # go to the insertion point in the diagnostic
        paste("もう一つの証明。")
        fixed = broken + "もう一つの証明。"
        wait(lambda: source() == fixed and not diagnostic(), "repair at the reported line", timeout=30)
        shot("indent-recovered")
        key("Return")
        key("Shift_L", "Tab")
        key("Return")
        paste("次の段落。")
        wait(lambda: source() == fixed + "\n\n次の段落。" and not diagnostic(),
             "outdent into the outer document", timeout=30)
        shot("indent-outside")
        print("paper: indented header, visible columns, math, continuation and missing-body repair")
        return
    if os.environ.get("V3_SHOT_PAPER_EDIT") == "repair":
        wait(diagnostic, "invalid first page", timeout=45)
        shot("paper-repair")
        click(420, 236)
        key("Control_L", "a")
        fixed = before.replace("$0.1 ", "$0.1$ ", 1)
        assert fixed != before
        paste(fixed)
        wait(
            lambda: source() == fixed and not diagnostic() and heading_ready(inverted),
            "first valid page", timeout=45,
        )
        shot("paper-first-valid")
        print("paper: repaired an invalid manuscript in the shared editor")
        return

    wait(lambda: heading_ready(inverted), "first heading", timeout=45)
    shot("paper-start")
    key("Up")  # the paper accepts keys without a first click
    wait(open_command, "enter a heading with the up arrow")
    key("Escape")
    wait(lambda: not open_command(), "leave the heading")
    click(432, 414)
    wait(open_command, "heading source spelling")
    shot("paper-heading")
    click(930, 421)  # blank space must not move the caret or blur the editor
    paste("題A")
    heading = before.replace("折り目を数える", "折り目題Aを数える", 1)
    wait(lambda: source() == heading, "typing after a margin click")
    key("Control_L", "z")
    wait(lambda: source() == before, "heading undo")
    key("Escape")
    wait(lambda: not open_command(), "heading closed")
    click(427, 446)
    wait(open_command, "inline formula")
    key("Right")
    key("Right")
    shot("paper-formula")
    key("Delete")
    broken = before.replace("$0.1$", "$0.1", 1)
    wait(lambda: source() == broken and diagnostic(), "missing delimiter")
    click(930, 447)
    key("8")
    draft = broken.replace("$0.1", "$0.18", 1)
    wait(lambda: source() == draft, "draft typing")
    shot("paper-broken")
    if inverted:
        # No white erase rectangles while the rejected page is still editable.
        ink = paper_pixels("270x56+370+419")
        assert max(ink) > 180 and b"\xff" * 36 not in ink, "provisional ink on dark paper"
    # Leave the malformed expression. Both the projected map and the next
    # change must survive even though the typesetter still rejects this file.
    time.sleep(1)
    click(412, 510)
    paste("追記")

    second = draft.replace("紙を一度折り", "紙を追記一度折り", 1)
    assert second != draft
    wait(lambda: source() == second, "edit another paragraph while invalid")
    shot("paper-second")
    key("Control_L", "z")
    wait(lambda: source() == draft, "undo second change")
    click(453, 446)
    shot("paper-return")
    paste("$")
    fixed = before.replace("$0.1$", "$0.18$", 1)
    wait(lambda: source() == fixed and not diagnostic(), "automatic recovery")
    click(591, 447)
    wait(lambda: not open_command(), "formula closed")
    shot("paper-recovered")
    print("paper: heading, blank space, formula, invalid source and recovery passed")


def exercise_tabs(api, directory):
    def current():
        return api("sync", "snapshot", file=PAPER, app_id="studio")

    before = (directory / "papers" / PAPER).read_text()
    wait(heading_ready, "heading before editing", timeout=45)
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
    manuscript_tool("preview")
    time.sleep(0.8)
    click(430, 265)
    key("Control_L", "a")
    paste(updated)
    wait(lambda: saved() == updated, "draft autosave")
    time.sleep(0.65)
    manuscript_tool("preview")
    time.sleep(0.7)
    manuscript_tool("source")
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
    manuscript_tool("preview")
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
    manuscript_tool("preview")
    time.sleep(0.65)
    manuscript_tool("source")
    time.sleep(1.35)
    shot("restored")
    assert named.read_text() == final
    click(129, 842)
    time.sleep(1.2)
    open_manuscript(named.name)
    wait(lambda: min(paper_pixels("20x16+1306+834")) < 180, "book tabs", timeout=45)
    shot("book")
    # The book's writing preferences are now in the overflow menu.
    click(1316, 842)
    time.sleep(1 * PACE)
    move(1280, 758)
    for _ in range(8):
        for pressed in (1, 0):
            xt.XTestFakeButtonEvent(display, 5, pressed, 0)
        x.XFlush(display)
        time.sleep(0.12 * PACE)
    shot("book-panels", delay=0.8)
    click(1090, 615)
    shot("writing-preferences", delay=0.7)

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
    click(103, 134)  # Document, below the new research conversation
    wait(lambda: bool(api("list", "files")["drafts"]), "research notebook")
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
    manuscript_tool("preview")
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
    manuscript_tool("source")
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
    click(970, 241)  # Advanced keeps existing hand-written conditions editable.
    click(978, 360)
    time.sleep(0.6)
    condition = "論文の推敲や表現の調整をするとき"
    paste(condition)
    click(715, 490)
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
    # filesystem appears as an extra location for exports.
    for ext in ("pdf", "tex", "zip", "yu"):
        manuscript_tool(ext)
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
        elif ext == "zip":
            with zipfile.ZipFile(dest) as archive:
                assert archive.namelist() == ["main.tex", "folds.png"]
                assert archive.read("folds.png") == (target.parent / "folds.png").read_bytes()
                assert archive.read("main.tex") == dest.with_suffix(".tex").read_bytes()
        else:
            assert data == initial.encode()
        assert source.read_bytes() == before and target.read_text() == initial
        time.sleep(1.1)
    print(
        "v3 desktop: settings isolation, server switching, nested editing, undo and cross-server PDF, TeX, ZIP and manuscript saves passed"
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
    click(503, 121)  # Model settings
    time.sleep(1.2 * PACE)
    shot("models-default", delay=1.)
    model_y, rule_y = 475, 669
    click(855, model_y)
    click(435, model_y + 66)  # General
    click(940, model_y)
    click(930, model_y + 69)  # Medium
    click(953, 541)  # Add a rule
    click(350, rule_y)
    click(339, rule_y + 143)  # Book
    click(575, rule_y)
    shot("models-task")
    click(448, 757)  # Revision (the menu fits above the bottom edge)
    click(788, rule_y)
    click(680, rule_y + 66)  # Editor
    click(835, rule_y)  # Fast, independent of the reasoning level
    click(925, rule_y)
    shot("models-effort")
    click(899, rule_y + 92)  # High
    click(1005, 830)
    expected = {
        "default": "model-general",
        "effort": "medium",
        "rules": [
            {
                "app": "book",
                "condition": "推敲",
                "model": "model-editor",
                "effort": "high",
                "fast": True,
            }
        ],
    }
    wait(
        lambda: settings(addr, op="model_preferences")["models"] == expected,
        "model selection",
    )
    shot("models-saved")
    click(740, rule_y)
    click(655, rule_y + 36)  # Changing the model resets effort and Fast.
    click(1005, 830)
    rule = expected["rules"][0]
    rule.update(model="model-general")
    del rule["effort"], rule["fast"]
    wait(
        lambda: settings(addr, op="model_preferences")["models"] == expected,
        "reset reasoning level and Fast",
    )
    click(382, 376)  # Automatic Fast
    click(1005, 830)
    wait(
        lambda: settings(addr, op="model_preferences")["fast_mode"] == "auto",
        "automatic Fast",
    )
    assert settings(addr, op="model_preferences")["models"] == expected
    shot("models-auto")
    print("v3 model menus: task, model, effort, changing model and automatic Fast passed")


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
    thread_test = os.environ.get("V3_SHOT_THREADS") == "1"
    desktop_chat = os.environ.get("V3_SHOT_WORKSPACES")
    keys = (
        {}
        if connections or desktop_chat or os.environ.get("V3_SHOT_ROOTS") or os.environ.get("V3_SHOT_HOME")
        else None
    )
    login = os.environ.get("V3_SHOT_LOGIN")
    model_test = os.environ.get("V3_SHOT_MODELS") == "1"
    book = os.environ.get("V3_SHOT_BOOK") == "1"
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
    blog = os.environ.get("V3_SHOT_BLOG")
    if blog == "body":
        (root / PAPER).write_text(format_sample())
    elif blog:
        (root / PAPER).write_text("".join(blog_fixture()))
        (root / "庭の記録").mkdir()
    diagram = os.environ.get("V3_SHOT_SLOPED") or os.environ.get("V3_SHOT_DIAGRAM")
    pages = os.environ.get("V3_SHOT_PAGES") in ("1", "select", "indent", "jump", "slides")
    locate = os.environ.get("V3_SHOT_PAGES") == "locate"
    advanced = os.environ.get("V3_SHOT_PAGES") == "advanced"
    article = os.environ.get("V3_SHOT_PAGES") == "article"
    composition = advanced or article or os.environ.get("V3_SHOT_PAGES") == "settings"
    if article:
        (root / PAPER).write_text(r'''use std::mark::format::*
use std::mark::typeset::*
use std::mark::*
use std::mark::js::*
use std::mark::print::*

article(size=11, margin=25, manuscript::get())

...

# Length of an interval

Let $ a < b $ be real numbers. The length of the closed interval with endpoints $ a $ and $ b $ is the integral of the constant function over this interval.

$$ integral_a^b 1 d x = b - a $$

The endpoints have measure zero. The same formula holds for an open interval.
''')
    elif advanced:
        (root / PAPER).write_text(advanced_sample())
    elif composition:
        grid = (ROOT / "crates/fuzukue/src/v3/document.yu").read_text()
        (root / PAPER).write_text(
            grid.replace("新しい原稿", "日英の組版").replace("はじめに", "行とページの分け方")
            .replace("ここから書き始めよう。", "設定を変えても、この本文はそのまま残ります。\n\n" +
                     "The geometry of metric measure spaces and approximation by finite spaces. " * 6)
        )
    tex_sync = os.environ.get("V3_SHOT_TEX_SYNC")
    if tex_sync in ("1", "plot"):
        tex_pair(root)
    if locate:
        (root / PAPER).write_text(locator_manuscript())
    if pages:
        (root / PAPER).write_text(continuous_manuscript())
    if os.environ.get("V3_SHOT_PAGES") == "slides":
        header = (ROOT / "crates/fuzukue/src/v3/slides.yu").read_text().split("...", 1)[0]
        slides = [f"\\slide[スライド {i}]{{\nここは {i} 枚目の本文。\n}}" for i in (1, 2, 3)]
        (root / PAPER).write_text(header + "...\n\n" + "\n\n".join(slides) + "\n")
    method = os.environ.get("V3_SHOT_PAGES") == "method"
    if method:
        header = (ROOT / "crates/fuzukue/src/v3/slides.yu").read_text().split("...", 1)[0]
        sample = header + r"""...

// step: A
\slide[長方形の面積]{
\place(x=72, y=110, shape="rect", fill="mint", width=180, height=100){底辺と高さ}

\place(x=380, y=110, shape="round", width=180, height=100){\jump("example")[計算例へ]}
}

// step: B
\slide[計算例]{
\anchor("example")

底辺が 3、高さが 4 なら、面積は 12。
}
"""
        (root / PAPER).write_text(sample)
    if os.environ.get("V3_SHOT_DRAWING") in ("slides", "indent"):
        slide = (ROOT / "crates/fuzukue/src/v3/slides.yu").read_text()
        if os.environ["V3_SHOT_DRAWING"] == "indent":
            slide = slide.replace("]{\n", "]:\n    ").replace("\n}\n", "\n")
        (root / PAPER).write_text(slide)
    if os.environ.get("V3_SHOT_DRAWING") == "program":
        base = (ROOT / "crates/fuzukue/src/v3/document.yu").read_text()
        (root / PAPER).write_text("use std::mark::drawing::*\n" + base + "\n" + PROGRAM_DRAWING + "\n")
    if os.environ.get("V3_SHOT_PAPER_EDIT") == "repair":
        path = root / PAPER
        path.write_text(path.read_text().replace("$0.1$", "$0.1", 1))
    if os.environ.get("V3_SHOT_PAPER_EDIT") == "indent":
        (root / PAPER).write_text((ROOT / "crates/fuzukue/tests/yumark/article.yu").read_text())
    if os.environ.get("V3_SHOT_PAPER_EDIT") == "format":
        (root / PAPER).write_text(format_sample())
    if os.environ.get("V3_SHOT_PAPER_EDIT") == "dark":
        dark_pdf_sample(root)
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
        if os.environ.get("V3_SHOT_SERVERS") == "1":
            # Only the second server owns the figure. A same-named file
            # on the destination must never be used for the ZIP.
            (root / "folds.png").write_bytes(b"unrelated")
            (target.parent / "folds.png").write_bytes(base64.b64decode(helpers["PNG"]))
            (target.parent / "unused.png").write_bytes(b"unrelated")
            target.write_text(
                "use std::mark::print::graphic\n" + target.read_text()
                + '\n\n\\graphic(points=72, height=36, "folds.png")\n'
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
    if development in ("office", "office-claude", "hub"):
        # The import tab discovers local sessions as soon as it opens.
        os.environ["CODEX_HOME"] = str(d / "codex-demo")
        os.environ["CLAUDE_CONFIG_DIR"] = str(d / "claude-demo")
        os.environ["XDG_STATE_HOME"] = str(d / "state")
    if development == "team":
        dev = runpy.run_path(str(ROOT / "scripts/test-v3-office.py"))
        keys = {}
        primary = helpers["server"](
            os.environ["V3SERVER"], root, d / "home", desktop=keys, codex=team_fixture(d, root)
        )
    elif development in ("office-plus", "office-stop", "office-claude"):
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
    elif development == "agents" or book:
        dev = runpy.run_path(str(ROOT / "scripts/test-v3-agents.py"))
        os.environ["FUZUKUE_SERVER_CLAUDE"] = str(d / "claude")
        keys = None if book else {}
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
        primary = models["server"](os.environ["V3SERVER"], d, fake, timeout=60 * PACE)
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
        elif development == "office-claude":
            claude_history = claude_history_fixture()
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
        elif development == "guide":
            api("develop", "thread", file=":dialogue", key=next(iter(keys.values())),
                previous=None, workspaces=dev["folders"][:1])
        elif development == "restricted":
            assert api("list", "files")["chat_permissions"] is False
        elif development:
            dev["prepare"](api, keys, submit=False)
        elif thread_test:
            older = api("create_thread", "thread")["thread"]["key"]
            api("ask", "accepted", file=older, id="schedule", message="予定を整理\n15:00 面談\n9:00 読書")
            history = helpers["until_complete"](api, "schedule", older)["chat"]
            assert history[0]["phase"] == "done"
            newer = api("create_thread", "thread")["thread"]["key"]
            api("rename_thread", "thread", file=newer, previous="", title="読書会の資料")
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
        if method:
            extras.append("--local")
        if connections:
            extras = ["--remember-start", "demo"]
        if dock or mixed or keys is not None:
            extras.extend(["--name", "WSL" if development else "Windows"])
        cli = mock_github(d) if starters or login else {}
        paper_test = os.environ.get("V3_SHOT_PAPER_EDIT")
        drawing = os.environ.get("V3_SHOT_DRAWING")
        if composition or locate or paper_test or pages or drawing or blog or book:
            # Terminating the client can skip the language server's tempdir
            # destructor. Keep its manuscript copies inside this fixture.
            cli["TMPDIR"] = str(d)
            if os.environ.get("V3_SHOT_REMOTE_PREVIEW") == "1":
                cli["FUZUKUE_YUMARK_CANVAS"] = ""
        if login:
            (d / "offline/mode").write_text("signed-out")
        # Earlier click scenarios exercise a saved, narrow sidebar.
        if not development:
            (d / "local").mkdir(exist_ok=True)
            (d / "local/desk-layout.json").write_text(json.dumps({"preferred": [222, 310], "invite": True}))
        dark_edit = os.environ.get("V3_SHOT_DARK_PAPER") == "1" and (
            blog
            or paper_test in ("1", "repair", "indent", "format")
            or drawing in ("corners", "knots", "through", "precision", "transform", "transfer", "plot", "pull", "part")
        )
        if dark_edit:
            (d / "local/appearance.json").write_text(json.dumps(
                {"dark": True, "invert_pdf_lightness": True, "ui": "", "code": ""}
            ))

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
            elif development == "office-claude":
                exercise_claude_import(api, d / "local", *claude_history)
            elif development == "agents":
                time.sleep(2)
                click(1238, 18)
                shot("agents-settings", delay=1.2)
                click(537, 244)
                time.sleep(1.8 * PACE)
                click(821, 403)  # Fast for the Codex processor
                click(544, 502)  # Three Git workers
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
                assert json.loads(common.read_text())["fast"] is True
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
                click(508, 502)  # Two Git workers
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
                tasks = api("sync", "snapshot", file=":dialogue")["chat"][-1]["tasks"]
                assert [task.get("fast", False) for task in tasks] == [True, False], tasks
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
            elif development == "guide":
                exercise_guide(api, d / "local")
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
            elif tex_sync == "plot":
                exercise_plot_sync(root)
            elif tex_sync == "1":
                exercise_tex_sync(root, d / "local")
            elif locate:
                exercise_locator(root / PAPER, d / "local")
            elif method:
                wait(first_project_frame, "rendered manuscript", timeout=90)
                def first_slide():
                    return bytes.fromhex("eaf4f3") in paper_pixels("80x18+366+315")

                def second_slide():
                    return bytes.fromhex("126759") in paper_pixels("5x40+58+220")

                wait(first_slide, "two shapes on the first slide", timeout=60)
                shot("slide-editor")
                control_click(821, 362)
                wait(second_slide, "Ctrl-click should select the second slide")
                shot("slide-link")
                assert not first_slide()
                key("Control_L", "5", delay=1)
                click(90, 144)
                wait(lambda: bytes.fromhex("e2f1eb") in paper_pixels("64x10+110+140"),
                     "Method should highlight step B")
                shot("method")
                click(100, 65)
                wait(second_slide, "return to the second slide")
                shot("returned")
                assert (root / PAPER).read_text() == sample
            elif pages:
                exercise_continuous(root / PAPER)
            elif book:
                exercise_book(api, d)
            elif drawing:
                exercise_drawing(root / PAPER, dark_edit)
            elif blog == "body":
                exercise_body(root / PAPER)
            elif blog:
                exercise_blog(root / PAPER, api)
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
            elif thread_test:
                exercise_threads(api, d / "local", older, newer, history)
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
            elif os.environ.get("V3_SHOT_APP_TABS") == "work":
                exercise_work_drafts(api, d)
            elif os.environ.get("V3_SHOT_APP_TABS"):
                exercise_app_tabs(api, d)
            elif login:
                exercise_login(d)
            elif os.environ.get("V3_SHOT_FILES"):
                exercise_attachments(api, d)
            elif advanced:
                exercise_advanced(root / PAPER)
            elif article:
                exercise_article(root / PAPER)
            elif composition:
                exercise_composition(root / PAPER)
            elif os.environ.get("V3_SHOT_TEX_ZIP"):
                exercise_tex_zip(api, d)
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
            elif paper_test == "dark":
                exercise_dark_pdf(d, start_client)
            elif paper_test in ("1", "repair", "indent", "format"):
                exercise_paper_edit(api, d, dark_edit)
            elif os.environ.get("V3_SHOT_TABS") == "1":
                exercise_tabs(api, d)
            else:
                exercise(api, d)
        finally:
            client.terminate()
            client.wait(timeout=5)
