#!/usr/bin/env python3
"""Exercise the bundled Yulang apps over the real, local desk-v3 protocol."""

import argparse
import json
import os
import subprocess
from contextlib import contextmanager
from pathlib import Path
from threading import Timer

APPS = Path(__file__).resolve().parents[1] / "crates/fuzukue/src/v3/apps"


STUDIO = (APPS.parent / "studio.yu").read_text(encoding="utf-8")


def nodes(screen):
    for node in screen:
        yield node
        yield from nodes(node.get("children", []))


class Desk:
    def __init__(self, process, source, state):
        self.process = process
        self.frame = None
        self.send("resume", source=source, state=state)
        workspace, *inboxes = self.frame["screen"]
        assert workspace["kind"] == "workspace"
        assert workspace["children"] == [
            {"kind": "editor", "id": "manuscript", "value": ""}
        ]
        if 'inbox("policy")' in source:
            expected = ["notes", "policy"]
        elif 'inbox("chapters")' in source:
            expected = ["chapters", "cards", "references"]
            if 'inbox("voice")' in source:
                expected.append("voice")
        elif 'inbox("passage")' in source:
            expected = ["passage", "notes", "relations"]
        else:
            expected = ["inquiry", "evidence", "review"]
        # Also used with historical app sources by test-v3-compat.py.
        if 'inbox("desk-home")' in source:
            if "chapters" in expected:
                expected.insert(0, "math-cards")
            expected = ["desk-home", "desk-create", *expected, "resume", "inspection", "labo-shelf"]
            if 'inbox("math-desk")' in source:
                expected.insert(1, "math-desk")
            if "passage" in expected:
                expected.append("route")
        assert [n["id"] for n in inboxes] == expected
        assert all(n["kind"] == "inbox" for n in inboxes)

    def send(self, op, **args):
        message = json.dumps({"op": op, **args}, ensure_ascii=False)
        self.process.stdin.write(message.encode() + b"\n")
        self.process.stdin.flush()
        line = self.process.stdout.readline()
        assert line, "desk-v3 closed the stream"
        frame = json.loads(line)
        assert "error" not in frame, (op, frame.get("error"))
        if self.frame:
            assert frame["revision"] > self.frame["revision"]
        self.frame = frame

    @property
    def state(self):
        return self.frame["state"]

    def value(self, key):
        return next(
            n["value"] for n in nodes(self.frame["screen"]) if n.get("id") == key
        )

    def buttons(self):
        return {
            node["id"]: node["title"] for node in nodes(self.frame["screen"])
            if node["kind"] == "button"
        }

    def click(self, key):
        self.send("click", revision=self.frame["revision"], id=key)

    def edit(self, key, value):
        self.send("edit", revision=self.frame["revision"], id=key, value=value)
        assert self.value(key) == value, key


@contextmanager
def open_app(binary, source, state):
    with subprocess.Popen(
        [binary, "desk-v3"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as process:
        timer = Timer(30, process.kill)
        timer.start()
        try:
            yield Desk(process, source, state)
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                raise
            finally:
                timer.cancel()
        assert process.returncode == 0


def reading(app):
    assert app.state == [""] * 8
    app.edit("question", "なぜ通り数は同じか？")
    app.click("record")
    assert app.state[2] and not app.state[3]  # Missing location keeps the question.
    app.edit("location", "見本 第2版・p.4")
    app.edit("summary", "一対一に対応する。\n補題 2 を使う。")
    app.click("revisit")
    assert app.state[:3] == ["", "", ""]
    note = app.value("notes-text")
    assert "【要再読】見本 第2版・p.4" in note
    assert "補題 2" in note and "なぜ通り数" in note
    app.edit("notes-text", note + "\n追記")
    app.edit("location", "見本 第2版・p.5")
    app.edit("summary", r"「\title」や %{x} は文字列")
    app.click("record")
    assert app.value("notes-text").startswith(note + "\n追記\n\n【読解】")
    assert r"\title" in app.state[3]
    app.edit("location", "次回 p.6")
    app.edit("start", "定理 A")
    app.edit("finish", "定理 B")
    app.click("extend")
    assert app.state[4:6] == ["定理 A", "定理 B"] and not app.state[7]
    app.edit("basis", "第2版 p.5、有限性の仮定を除く")
    app.click("extend")
    assert app.state[4:7] == ["", "", ""]
    chart = app.value("chart")
    assert "定理 A ─ 拡張 → 定理 B" in chart and "第2版 p.5" in chart
    for key, label in [
        ("repeat", "再現"),
        ("differ", "食い違い"),
        ("infer", "┄ 推測 ┄→"),
    ]:
        app.edit("start", "実験 A")
        app.edit("finish", "実験 B")
        app.edit("basis", "表 2、条件を比較")
        app.click(key)
        assert label in app.value("chart")
    app.edit("chart", app.state[7] + "\n追試の予定あり")


def book(app):
    assert app.state == ["", "", "1", "", "", "", "0", "", ""]
    app.edit("goal", "高校生が式を自力で説明できる")
    app.edit("draft", "定義と例\n見本 p.14")
    app.click("keep")
    assert app.state[4] and not app.state[5]  # No chapter yet.
    app.edit("outline", "準備\n\n数え上げ")
    assert "prev" not in app.buttons()
    assert "数え上げ" in app.buttons()["next"]
    assert app.state[2] == "1"
    app.click("next")
    assert app.value("current") == "第2章　数え上げ"
    app.click("keep")
    assert not app.state[4]
    card = app.value("cards-text")
    assert card == "【C1】第2章　数え上げ\n定義と例\n見本 p.14"
    app.edit("title", "応用")
    app.click("add")
    assert app.state[2:4] == ["3", ""]
    assert "next" not in app.buttons()
    assert "数え上げ" in app.buttons()["prev"]
    assert app.value("current") == "第3章　応用"
    app.edit("key", "C9")
    app.click("link")
    assert app.state[7:] == ["C9", ""]
    app.edit("key", "C1")
    assert "定義と例" in app.value("hint")
    app.click("link")
    app.edit("key", "C1")
    app.click("link")
    assert app.state[8] == "第3章　応用 → C1"
    app.click("prev")
    app.edit("outline", "序論")
    assert app.value("current") == "第1章　序論"
    assert app.state[5] == card  # Historical headings stay with the card.
    app.edit("cards-text", card + "\n再配置の候補")
    app.edit("draft", "補題")
    app.click("keep")
    assert "【C2】第1章　序論" in app.state[5] and app.state[6] == "2"
    app.edit("key", "C1")
    assert "補題" not in app.value("hint")
    app.edit("draft", "未記録の例")
    assert app.value("audience") == "高校生が式を自力で説明できる"
    app.edit("style", "常体、句読点は「，」「．」\n記号は序章に合わせる")
    app.edit("depth", "一次関数は既習。絶対値の符号の変化は詳しく")
    assert app.state[9:] == [app.value("style"), app.value("depth")]
    app.edit("goal", "別の読者")
    assert app.value("audience") == "別の読者"


def research(app):
    assert app.state == [""] * 8 + ["1", "0"]
    app.edit("observation", "試料 A・測定 1")
    app.click("hold")
    assert app.state[2] and not app.state[4]  # No hypothesis yet.
    app.edit("question", "日照時間と収穫量は関係するか")
    app.edit("hypothesis", "雨量一定なら収穫量が増す")
    app.edit("test", "同じ区画の前年と比較")
    app.click("support")
    first = app.value("log")
    assert "【支持材料】" in first and "測定 1" in first and app.state[3] in first
    assert not app.state[2]
    app.edit("hypothesis", "温度にも依存する")
    app.edit("observation", "試料 B・測定 2")
    app.click("challenge")
    app.edit("observation", "試料 C・測定 3")
    app.click("hold")
    log = app.value("log")
    assert log.startswith(first) and "雨量一定" in log
    assert "【反証候補】" in log and "【保留】" in log
    assert "測定 2" in log and "測定 3" in log
    app.edit("log", log + "\n再測定が必要")
    app.edit("point", "表 2・比較条件がない")
    app.click("fixed")
    assert app.state[5] and not app.state[7]
    app.click("todo")
    assert "未対応" in app.state[7]
    assert app.state[9] == app.state[8]
    app.edit("point", "表 2・比較条件がない")
    app.edit("reply", "表の脚注に条件を追加")
    app.click("fixed")
    assert "修正" in app.state[7] and "脚注" in app.state[7]
    app.edit("point", "比較する区画の指定")
    app.edit("reply", "図 1 で指定済み")
    app.click("rebut")
    assert "反論" in app.state[7]
    app.edit("observation", "処理中の記録")
    assert app.state[9] == app.state[8]
    app.edit("hypothesis", "区画によっても異なる")
    assert int(app.state[8]) > int(app.state[9])
    assert "再確認が必要" in app.value("status")


def work_drafts(binary, source, name, state):
    """Work data shares a column with an existing, independently editable note."""
    field, column = {
        "studio": ("memo", 0), "reading": ("notes-text", 3),
        "book": ("links", 8), "research": ("log", 4),
    }[name]
    with open_app(binary, source, state) as app:
        note = app.value(field)
        app.edit("home-next", "根拠を確認")
        before = app.value("queue").splitlines()
        app.click("desk-queue-brief")
        app.click("desk-queue-brief")
        queued = app.value("queue").splitlines()
        assert queued[:-1] == before and len(queued) == len(before) + 1
        app.edit("desk-center", "最初の欄")
        app.click("desk-swap-left")
        assert app.value("desk-left") == "最初の欄"
        app.edit("desk-material", "例 A")
        app.click("desk-slide")
        assert "例 A" in app.value("desk-center") and not app.value("desk-material")
        assert app.value(field) == note
        assert app.state[column].count("〔次の欄・labo-1〕") == 33
    with open_app(binary, source, app.state) as restored:
        assert restored.state == app.state
        assert restored.value("next-task") == "根拠を確認"
        assert "例 A" in restored.value("desk-center")
        restored.click("desk-mode-0")
        assert restored.value("desk-center") == "最初の欄"
        assert restored.value(field) == note
        restored.edit(field, note + "\n再開")
        assert restored.value("home-next") == "根拠を確認"


def previous_apps(binary, previous):
    """Run the actual apps from ce9f382640 against the installed VM."""
    fixtures = [
        ("studio", "memo", "本文\n校正", "terms", "定義の用語"),
        ("reading", "summary", "同型\n写像", "question", "逆はあるか"),
        ("book", "outline", "導入\n応用", "goal", "高校生\n例から説明"),
        ("research", "question", "標本の範囲", "hypothesis", "独立\n同分布"),
    ]
    for key, first, v1, second, v2 in fixtures:
        path = Path("studio.yu") if key == "studio" else Path("apps", f"{key}.yu")
        old = (previous / path).read_text(encoding="utf-8")
        new = (APPS.parent / path).read_text(encoding="utf-8")
        with open_app(binary, old, []) as original:
            original.edit(first, v1)
            if key == "book":
                original.edit("draft", "定義と例\n出典 p.1")
                original.click("keep")
                assert "【C1】" in original.value("cards-text")
                assert len(original.state) == 9
        with open_app(binary, new, original.state) as current:
            assert current.state == original.state
            current.edit(second, v2)
        with open_app(binary, old, current.state) as restored:
            assert restored.state == current.state
            assert restored.value(first) == v1 and restored.value(second) == v2
        print(f"{key}: previous app → current → previous preserved shared fields")
        if key != "book":
            continue
        # Check the precise limit on downgrade. A failed resume must never
        # be confused with a successful empty notebook.
        with open_app(binary, new, current.state) as expanded:
            expanded.edit("style", "常体")
            expanded.edit("depth", "場合分けは省かない")
        assert expanded.state == current.state + ["常体", "場合分けは省かない"]
        request = {"op": "resume", "source": old, "state": expanded.state}
        result = subprocess.run(
            [binary, "desk-v3"],
            input=json.dumps(request).encode() + b"\n",
            capture_output=True,
            check=True,
            timeout=30,
        )
        rejected = json.loads(result.stdout)
        assert "本の保存形式が異なります" in rejected["error"]
        assert "screen" not in rejected
        with open_app(binary, new, expanded.state) as recovered:
            assert recovered.state == expanded.state
            assert recovered.value("cards-text") == original.state[5]
        print("book: old app rejected 11 fields, current app reopened all 11")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "binary", nargs="?", default=os.environ.get("FUZUKUE_YUMARK_APP", "yumark-app")
    )
    parser.add_argument(
        "--previous", type=Path, help="crates/fuzukue/src/v3 from ce9f382640"
    )
    args = parser.parse_args()
    if args.previous:
        previous_apps(args.binary, args.previous)
    with open_app(args.binary, STUDIO, ["見直し", "1"]) as app:
        app.click("add")
        assert app.state == ["見直し", "2"]
        app.edit("audience", "高校生向けの講義")
        app.edit("tone", "親しみやすい常体")
        app.edit("terms", "数値は半角")
        policy = app.state
    with open_app(args.binary, STUDIO, policy) as app:
        assert app.value("tone") == "親しみやすい常体"
        app.click("remove")
        assert app.state == [
            "見直し",
            "1",
            "高校生向けの講義",
            "親しみやすい常体",
            "数値は半角",
        ]
    work_drafts(args.binary, STUDIO, "studio", policy)
    print("studio: earlier notes, manuscript policy and restart passed")
    for scenario in (reading, book, research):
        name = scenario.__name__
        source = (APPS / f"{name}.yu").read_text(encoding="utf-8")
        header, _, rest = source.partition("\n\n")
        assert header and all(
            line.startswith("-- skill: ") for line in header.splitlines()
        )
        assert "-- skill: " not in rest
        with open_app(args.binary, source, []) as app:
            scenario(app)
            frame = app.frame
        work_drafts(args.binary, source, name, frame["state"])
        # This starts another process, with no hidden VM state from the first.
        with open_app(args.binary, source, frame["state"]) as resumed:
            assert resumed.state == frame["state"]
            assert resumed.frame["screen"] == frame["screen"]
        if name == "book":
            indexed = frame["state"][:9]
            with open_app(args.binary, source, indexed) as old:
                assert old.state == indexed
                old.edit("depth", "符号に注意")
                assert old.state == indexed + ["", "符号に注意"]
        # Shorter arrays from the initial app definitions keep existing notes.
        count = {"reading": 4, "book": 6, "research": 5}[name]
        earlier = frame["state"][:count]
        with open_app(args.binary, source, earlier) as upgraded:
            assert upgraded.state == earlier
            field = {"reading": "start", "book": "style", "research": "point"}[name]
            upgraded.edit(field, "新しい欄")
            assert upgraded.state[:count] == earlier
            assert len(upgraded.state) == len(frame["state"])
        with open_app(args.binary, source, upgraded.state) as resumed:
            assert resumed.value(field) == "新しい欄"
        print(f"{name}: edits, actions, restart and previous state passed")


if __name__ == "__main__":
    main()
