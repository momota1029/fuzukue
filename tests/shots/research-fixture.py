"""Run the research shot against local servers and entirely synthetic inputs."""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys


def isolate(work):
    for key in list(os.environ):
        if key.startswith(("FUZUKUE_", "TORYO_", "SECRETAIRE_", "CODEX_", "CLAUDE_")):
            del os.environ[key]
    for key, name in (("HOME", "home"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"),
                      ("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"), ("TMPDIR", "tmp")):
        folder = work / name
        folder.mkdir(exist_ok=True)
        os.environ[key] = str(folder)


def prepare(root, binary):
    root.mkdir()
    def put(name, contents):
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents, encoding="utf-8")

    put("Method/harness.toml", "title = 'Synthetic Method'\n[literature_harnesses]\nlit = '../Lantern'\n")
    put("Method/route/paper/route.yaml", "title: 検算の記録\nsections:\n- title: 結果\n  items: [run-toy]\n")
    put("Method/src/src-toy.md", """---
id: src-toy
kind: source
title: 試験用資料
edition: sample-v1
code_root: implementation
access: open
url: https://example.invalid/toy
license: CC0
license_url: https://example.invalid/terms
checked: '2026-01-01'
---
## 書誌
架空の検算データ。
""")
    put("Method/implementation/input.txt", "42\n")
    put("Method/pool/toy/run-toy.md", """---
id: run-toy
kind: run
title: 架空の図書館の集計
src: src-toy
references: [lit:reader]
command: ["/bin/sh", "-c", "printf selected >> called; printf result-42"]
files: [input.txt]
---
## 内容
選んだ記録の検算。
""")
    put("Method/Manuscript/cards/book/chapter.md", """---
id: chapter
title: 巡回図書館の章
evidence: [method:run-toy]
---
集計に使った方法を辿る。
""")
    put("Lantern/harness.toml", "[project]\ntitle = '灯台図書館'\n")
    put("Lantern/src/log.md", "---\nid: log\ntitle: 巡回図書館の記録\nlicense: CC0\n---\n利用記録。\n")
    put("Lantern/pool/claims/reader.md", "---\nid: reader\ntitle: 巡回図書館の利用\nsupports: [survey]\nsearches: [loans]\n---\n週末に利用が増える。\n")
    put("Lantern/pool/claims/waiting.md", "---\nid: waiting\nkind: gap\ntitle: 予約待ちの期間\n---\n資料が不足。\n")
    put("Lantern/inbox/query.yaml", "src: log\nquery: 利用調査\ndate: '2026-01-01'\nids_file: inbox/ids.txt\n")
    put("Lantern/inbox/ids.txt", "weekend\nweekday\n")
    put("Lantern/inbox/evidence.yaml", "id: survey\nsrc: log\nloc: p. 4\nabout: 週末に利用増\n")
    def literature(*args):
        return subprocess.check_output([binary, "research-harness", "literature", "--root", root / "Lantern", *args])
    literature("import", "loans", "inbox/query.yaml")
    literature("screen", "loans", "weekend", "include")
    literature("record", "loans", "weekend", "inbox/evidence.yaml")
    basis = json.loads(literature("compare", "--json"))["claims"]["reader"]["basis"]
    put("Lantern/pool/reviews.yaml", json.dumps({"reader": {"result": "findings", "basis": basis}}))
    literature("export", "--method", "method=Method", "--writing", "writing=Method/Manuscript")
    subprocess.run(["git", "init", "--quiet", "--template=", root], check=True)


def stop(process):
    process.terminate()
    try:
        process.wait(timeout=4)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


def run(target, work):
    isolate(work)
    root = work / "research"
    prepare(root, target / "fuzukue-server")
    with ExitStack() as stack:
        key = work / "owner-key"
        toryo = subprocess.Popen([target / "toryo-server", work / "toryo", "fixture",
                                   "--agent-owner", "--owner-key-file", key], stdout=subprocess.PIPE)
        stack.callback(stop, toryo)
        endpoint = toryo.stdout.readline().decode().strip()
        if not endpoint:
            raise RuntimeError("Research fixture Toryo did not start")
        registered = json.loads(subprocess.check_output(
            [target / "toryo", endpoint, key, "owner"],
            input=json.dumps({"op": "register_workspace", "request": "fixture-research",
                              "root": list(os.fsencode(root)),
                              "settings": {"slots": 1, "allowed_ignored_inputs": []}}).encode() + b"\n"))
        workspace = registered["value"]["accepted"]["id"]
        home = work / "research-server"
        home.mkdir()
        (home / "config.toml").write_text(f"""
port = 0
[models]
front = 'fixture'
[toryo]
host = 'fixture-toryo'
distro = 'fixture'
user = 'fixture'
bridge = {json.dumps(str(target / "toryo-server"))}
socket = {json.dumps(endpoint)}
owner_key_file = {json.dumps(str(key))}
project_workspace = {json.dumps(workspace)}
writable = true
project_model = 'fixture'
""")
        server = subprocess.Popen([target / "fuzukue-server", "serve", "--home", home], stderr=subprocess.PIPE)
        stack.callback(stop, server)
        startup = server.stderr.readline().decode().strip()
        if not re.fullmatch(r"fuzukue-server listening on 127\.0\.0\.1:\d+", startup):
            raise RuntimeError(f"Research fixture failed: {startup}")
        print(startup, flush=True)
        for line in server.stderr:
            sys.stderr.buffer.write(line)


def terminate(*_):
    raise SystemExit(0)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, terminate)
    run(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
