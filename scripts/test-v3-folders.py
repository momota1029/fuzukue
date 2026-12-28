#!/usr/bin/env python3
"""Check public folders over loopback with real Yumark and offline demo chat.

Set FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS as for test-v3.py, then run
python3 scripts/test-v3-folders.py /path/to/fuzukue-v3-server
"""

import argparse
import base64
import hashlib
import io
import json
import os
import runpy
import socket
import subprocess
import tempfile
import zipfile
import zlib
from contextlib import contextmanager
from pathlib import Path
from threading import Timer

V3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
PAPER = r"""use std::mark::format::*
use std::mark::typeset::*
use std::mark::article::*

write_article manuscript::get()

...

\title: Survey

\embed mod chapter
"""
FOLDERS = {"原稿": "documents", "研究": "papers", "教材": "lessons"}


def launch(binary, work, folders):
    cmd = [
        binary,
        "--demo",
        "--listen",
        "127.0.0.1:0",
        "--root",
        work / FOLDERS["原稿"],
        "--home",
        work / "documents" / "履歴",
    ]
    for name, directory in folders.items():
        if name != "原稿":
            cmd += ["--folder", f"{name}={work / directory}"]
    return cmd


@contextmanager
def server(cmd):
    with subprocess.Popen(
        cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE
    ) as proc:
        timer = Timer(15, proc.kill)
        timer.start()
        try:
            line = proc.stdout.readline().decode().strip()
            timer.cancel()
            assert line.startswith("LISTEN 127.0.0.1:"), line
            yield "127.0.0.1", int(line.rsplit(":", 1)[1])
        finally:
            timer.cancel()
            proc.kill()


@contextmanager
def client(address):
    # Directory requests use path, whereas manuscript requests use file.
    with (
        socket.create_connection(address, timeout=45) as sock,
        sock.makefile("rb") as f,
    ):

        def call(op, expected, *, payload=None, **kwargs):
            data = json.dumps({"op": op, **kwargs}).encode()
            sock.sendall(len(data).to_bytes(4, "big") + data)
            if payload is not None:
                sock.sendall(payload)
            length = int.from_bytes(f.read(4), "big")
            assert 0 < length <= 32 << 20, (op, length)
            reply = json.loads(f.read(length))
            assert reply["result"] == expected, (op, expected, str(reply)[:300])
            if expected == "export_tex_zip":
                size = reply["bytes"]
                assert 20 << 20 < size <= 64 << 20
                reply["bytes"] = f.read(size)
                assert len(reply["bytes"]) == size
            return reply

        yield call


def encoded(data):
    return base64.b64encode(data).decode("ascii")


def save_as(call, directory, path, data):
    assert call("check_destination", "destination", path=path)["current"] is None
    saved = call("write_file", "saved", path=path, base=None, bytes=encoded(data))
    token = hashlib.sha256(data).hexdigest()
    assert saved["revision"] == token
    assert call("check_destination", "destination", path=path)["current"] == token
    # A second window cannot replace an existing destination without its token.
    other = encoded(data + b"\n")
    call("write_file", "conflict", path=path, base=None, bytes=other)
    call("write_file", "conflict", path=path, base="stale", bytes=other)
    actual = directory / path.rsplit("/", 1)[1]
    assert actual.read_bytes() == data
    read = call("read_material", "material", path=path)
    assert base64.b64decode(read["bytes"], validate=True) == data
    return token


def check_paths(call, work):
    roots = call("roots", "roots")["roots"]
    assert roots == list(FOLDERS), roots
    assert call("browse", "entries", path="原稿")["entries"] == []
    assert call("browse", "entries", path="研究")["entries"] == [
        {"name": "共通", "folder": True},
        {"name": "メモ.txt", "folder": False},
    ]
    memo = call("read_material", "material", path="研究/メモ.txt")
    assert base64.b64decode(memo["bytes"]).decode() == "下書き"
    if os.name != "nt":
        (work / "papers" / "リンク").symlink_to(
            work / "lessons", target_is_directory=True
        )
        call("browse", "error", path="研究/リンク")
        call("check_destination", "error", path="研究/リンク/追記.yu")
        assert all(
            e["name"] != "リンク"
            for e in call("browse", "entries", path="研究")["entries"]
        )
    for path in (
        "未登録",
        "原稿/履歴",
        "研究/../教材",
        "研究//共通",
        str(work / "papers"),
    ):
        call("browse", "error", path=path)
        call("check_destination", "error", path=path + "/new.yu")
        call("read_material", "error", path=path + "/メモ.txt")
    for leaf in (r"別\原稿.yu", ".別.yu", "別.txt", "別", "NUL.pdf", "別.YU"):
        call("check_destination", "error", path="研究/" + leaf)
    for leaf, data in (
        ("無効.yu", b"\xff"),
        ("無効.tex", b"\xff"),
        ("無効.pdf", b"plain"),
    ):
        call("write_file", "error", path="教材/" + leaf, bytes=encoded(data))
        assert not (work / "lessons" / leaf).exists()

    # A large PDF outlives the transfer connection. The same destination
    # token still protects an existing file and the next JSON frame.
    path = "教材/book.pdf"
    raw = b"%PDF-1.4\n" + bytes(20 << 20) + b"\n%%EOF\n"
    token = hashlib.sha256(raw).hexdigest()
    saved = call("write_pdf", "saved", path=path, base=None, bytes=len(raw), payload=raw)
    assert saved["revision"] == token
    assert call("check_destination", "destination", path=path)["current"] == token
    call("write_pdf", "conflict", path=path, base="stale", bytes=6, payload=b"%PDF-1")
    assert (work / "lessons/book.pdf").read_bytes() == raw
    call("read_material", "error", path=path)
    call("write_file", "saved", path=path, base=token, bytes=encoded(b"%PDF-2"))
    assert (work / "lessons/book.pdf").read_bytes() == b"%PDF-2"


def check_tex_package(binary):
    # A transfer larger than the JSON limit must leave the connection
    # usable in both directions. The large ancillary chunk keeps each PNG valid.
    png = base64.b64decode(V3["PNG"])
    note = b"tEXtComment\0" + b"x" * (3500 << 10)
    chunk = (len(note) - 4).to_bytes(4, "big") + note + zlib.crc32(note).to_bytes(4, "big")
    png = png[:-12] + chunk + png[-12:]
    names = [f"図{i}.png" for i in range(6)]
    source = r"""use std::mark::format::*
use std::mark::typeset::*
use std::mark::*
use std::mark::js::*
use std::mark::print::*

jsarticle(manuscript::get())

...

""" + "\n\n".join(rf'\graphic(points=60, height=15, "{name}")' for name in [*names, names[0]])
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        for directory in FOLDERS.values():
            (work / directory).mkdir()
        papers = work / "papers"
        for name in [*names, "未使用.png"]:
            (papers / name).write_bytes(png)
        file, path = "研究/source.yu", "教材/論文.zip"
        (papers / "source.yu").write_bytes(source.encode())
        with server(launch(binary, work, FOLDERS)) as addr, client(addr) as api:
            known = api("sync", "snapshot", file=file)["known"]
            args = dict(file=file, base=known["source"], inputs=known["inputs"], format="zip")
            data = api("export", "export_tex_zip", **args)["bytes"]
            tex = V3["export"](api, file, known, "tex")
            with zipfile.ZipFile(io.BytesIO(data)) as archive:
                assert archive.namelist() == ["main.tex", *names]
                assert archive.read("main.tex") == tex.encode()
                for name in names:
                    assert archive.read(name) == png and name in tex
            saved = api("write_tex_zip", "saved", path=path, base=None, bytes=len(data), payload=data)
            token = hashlib.sha256(data).hexdigest()
            assert saved["revision"] == token
            assert api("check_destination", "destination", path=path)["current"] == token
            api("write_tex_zip", "conflict", path=path, base=None, bytes=4, payload=data[:4])
            api("write_tex_zip", "error", path=path, base=token, bytes=4, payload=data[:4])
            api("write_file", "error", path=path, base=token, bytes=encoded(b"not a package"))
            assert (work / "lessons/論文.zip").read_bytes() == data
            # A missing figure cannot silently produce a partial archive.
            (papers / names[0]).unlink()
            args["inputs"] = api("sync", "snapshot", file=file)["known"]["inputs"]
            api("export", "error", **args)
            assert (work / "lessons/論文.zip").read_bytes() == data


def check_document(a, b, directory, prefix, marker):
    path = prefix + "/main.yu"
    file = "main.yu" if prefix == "原稿" else path
    chapter = f"emit manuscript::get()\n\n...\n\n{marker} tides.\n"
    save_as(a, directory, prefix + "/chapter.yu", chapter.encode())
    source = save_as(a, directory, path, PAPER.encode())
    first = b("sync", "snapshot", file=file)
    known = first["known"]
    assert first["source"] == PAPER and known["source"] == source
    assert first["inputs"] == {"chapter.yu": chapter}
    assert first["chat"] == [] and first["app"] == []
    # The manuscript and companion have identical filenames in every folder.
    edited = PAPER.replace("Survey", marker)
    saved = a("save", "saved", file=file, base=source, source=edited)
    b("save", "conflict", file=file, base=source, source=PAPER)
    b("write_file", "conflict", path=path, base=source, bytes=encoded(PAPER.encode()))
    assert (directory / "main.yu").read_bytes() == edited.encode()
    a("state", "saved", file=file, base=known["app"], state=[marker])
    a("ask", "accepted", file=file, id="edit", message=f"{marker} 文字数は？")
    state = V3["until_complete"](b, "edit", file)
    [turn] = state["chat"]
    assert turn["phase"] == "done" and marker in turn["message"]
    assert state["source"] == edited and state["app"] == [marker]
    assert state["known"]["source"] == saved["revision"]
    page = a("view", "view", file=file, base=saved["revision"], page=0)
    [runs] = page["frame"]["selection"]
    assert marker + "tides" in "".join("".join(r[-1] for r in runs).split())
    for fmt in ("pdf", "tex"):
        output = V3["export"](a, file, state["known"], fmt)
        if fmt == "tex":
            assert marker + " tides" in output
            output = output.encode()
        dest = prefix + "/output." + fmt
        token = save_as(b, directory, dest, output)
        b("write_file", "saved", path=dest, base=token, bytes=encoded(output + b"\n"))
        assert (directory / ("output." + fmt)).read_bytes() == output + b"\n"
    return file, state


def check_copy(addr, call, work):
    target = work / "lab" / "report"
    source = "...\n\n本文"
    upload = {"name": "main.yu", "data": encoded(b"example")}

    def begin():
        call("start_folder", "accepted", path="研究室/report", source=source, count=1)

    # A partial copy is not visible, and another client cannot commit it.
    begin()
    with client(addr) as other:
        other("finish_folder", "error")
    call("finish_folder", "error")
    assert not target.exists()
    begin()
    call("add_to_folder", "error", upload={**upload, "name": "../outside"})
    assert not target.exists()
    begin()
    call("add_to_folder", "accepted", upload=upload)
    assert not target.exists()
    target.mkdir()
    call("finish_folder", "error")
    assert not list(target.iterdir())
    target.rmdir()
    begin()
    call("add_to_folder", "accepted", upload=upload)
    call("finish_folder", "saved")
    assert (target / "main.yu").read_text() == source
    assert (target / "inbox" / "main.yu").read_bytes() == b"example"
    assert {p.name for p in target.iterdir()} == {"main.yu", "inbox"}
    call("start_folder", "error", path="研究室/report", source="new", count=0)
    assert (target / "main.yu").read_text() == source
    assert not list(target.parent.glob(".fuzukue-*"))


def check_desktop(binary):
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        docs, home = work / "docs", work / "home"
        docs.mkdir()
        project = work / "lab"
        project.mkdir()
        (project / "Proof.lean").write_text("#check Nat")
        (project / "paper.yu").write_text("old")
        keys = {}

        def browse(key):
            return dict(key=key, action={"kind": "browse", "path": "~/lab"})

        def launch_desktop():
            return V3["server"](binary, docs, home, desktop=keys)

        with launch_desktop() as addr, client(addr) as call:
            key = next(iter(keys.values()))
            call("desktop_folders", "error", **browse("invalid"))
            folder = call("desktop_folders", "desktop_folders", **browse(key))
            assert folder["folder"] == str(project.resolve())
            assert folder["fixed"] == {"原稿": str(docs.resolve())}
            assert folder["drafts"] == str(home.resolve() / "drafts")
            assert "workspaces" not in call("list", "files")
            action = {"kind": "add", "name": "研究室", "path": folder["folder"]}
            call(
                "desktop_folders",
                "error",
                key=key,
                action={**action, "path": str(docs)},
            )
            call("desktop_folders", "desktop_folders", key=key, action=action)
            assert call("roots", "roots")["roots"] == ["原稿", "研究室"]
            assert call("list", "files")["workspaces"] == ["研究室"]
            check_copy(addr, call, work)
            assert call("read_material", "material", path="研究室/Proof.lean")[
                "bytes"
            ] == encoded(b"#check Nat")
            assert call("sync", "snapshot", file="研究室/paper.yu")["source"] == "old"
            call(
                "desktop_folders",
                "error",
                key=key,
                action={"kind": "remove", "name": "原稿"},
            )

        # No startup key on an ordinary server, not even with the same home.
        with V3["server"](binary, docs, home) as addr, client(addr) as call:
            assert call("roots", "roots")["roots"] == ["原稿"]
            call("desktop_folders", "error", **browse(key))

        with launch_desktop() as addr, client(addr) as call:
            assert call("roots", "roots")["roots"] == ["原稿", "研究室"]
            call("desktop_folders", "error", **browse(key))
            new = keys["%s:%s" % addr]
            call(
                "desktop_folders",
                "desktop_folders",
                key=new,
                action={"kind": "remove", "name": "研究室"},
            )
            call("read_material", "error", path="研究室/Proof.lean")
            call(
                "desktop_folders",
                "error",
                key=new,
                action={**action, "path": str(work)},
            )
            assert (project / "paper.yu").read_text() == "old"
        with launch_desktop() as addr, client(addr) as call:
            assert call("roots", "roots")["roots"] == ["原稿"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    binary = parser.parse_args().server.resolve(strict=True)
    for variable in ("FUZUKUE_YUMARK_CANVAS", "YUMARK_FONTS"):
        if not os.environ.get(variable):
            parser.error(f"set {variable}")
    check_desktop(binary)
    check_tex_package(binary)
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        for name in FOLDERS.values():
            (work / name).mkdir()
        (work / "papers" / "共通").mkdir()
        (work / "lessons" / "共通").mkdir()
        (work / "papers" / "メモ.txt").write_text("下書き", encoding="utf-8")
        (work / "papers" / "共通" / "古いメモ.txt").write_bytes("表紙".encode("cp932"))
        cmd = launch(binary, work, FOLDERS)
        snapshots = {}
        with server(cmd) as address, client(address) as a, client(address) as b:
            check_paths(a, work)
            for name, marker in zip(FOLDERS, ("Sun", "Moon", "Earth")):
                suffix = "" if name == "原稿" else "/共通"
                directory = work / (FOLDERS[name] + suffix)
                file, state = check_document(a, b, directory, name + suffix, marker)
                snapshots[file] = state
            assert a("list", "files")["files"] == ["chapter.yu", "main.yu"]
            a("sync", "error", file="原稿/main.yu")
            for file, state in snapshots.items():
                assert a("sync", "snapshot", file=file) == state
        with server(cmd) as address, client(address) as after:
            for file, state in snapshots.items():
                assert after("sync", "snapshot", file=file) == state
        # A reused public name must not inherit the history of a different folder.
        # Overlapping names for the same document must not fork its history.
        for aliases in (
            {"研究": "lessons"},
            {"A": "papers", "B": "papers/共通"},
            {"A": "papers/共通", "B": "papers"},
        ):
            status = subprocess.run(
                launch(binary, work, aliases),
                check=False,
                timeout=10,
                capture_output=True,
            )
            assert status.returncode != 0 and b"LISTEN" not in status.stdout
    print(
        "v3 folders: private paths, reads, save conflicts, per-folder history, canvas and PDF/TeX passed"
    )


if __name__ == "__main__":
    main()
