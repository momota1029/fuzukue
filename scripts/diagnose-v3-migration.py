#!/usr/bin/env python3
"""Try the chat TeX migration, save and PDF export in a new local copy."""
import argparse
import base64
from contextlib import suppress
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import select
import shutil
import signal
import socket
import stat
import subprocess
import sys
import time


common = runpy.run_path(str(Path(__file__).with_name("open-v3-card-copy.py")))
require = common["require"]
PROJECT = "原稿/study"
THREAD = ":dialogue"
MAX_WIRE = 32 << 20
MAX_PDF_BYTES = 64 << 20  # fuzukue_v3::PDF_BYTES
TYPES = set(("tex inc sty cls def bib bibtex png jpg jpeg py jl r m c h cc cpp hpp rs lean java "
             "js ts scala f f90 hs go rb sh sql lua").split())
SKIP = {"target", "node_modules", "build", "dist", "out", "__pycache__", "fuzukue-backups"}


def allowed(name):
    return not name.startswith(".") and name.lower() not in SKIP and not name.endswith((" ", "."))


def entry_path(root, name):
    path = name if name.is_absolute() else root / name
    require(path.suffix.lower() == ".tex", "変換する .tex ファイルを指定してください。")
    # The macOS picker and temporary directories can give /var vs
    # /private/var for the same source. Resolve the chosen root only.
    if not path.is_relative_to(root):
        for parent in path.parents:
            if parent.exists() and parent.samefile(root):
                path = root / path.relative_to(parent)
                break
    rel = path.relative_to(root)
    folder = root
    for part in rel.parts:
        folder = folder / part
        require(allowed(part) and not folder.is_symlink() and not os.path.lexists(folder / ".git"), "リンクや対象外のフォルダを含むファイルです。")
        require(not any(c in part for c in "\n\r\t\\:"), "ファイル名を確認してください。")
    require(path.is_file(), "原稿を確認できません。")
    return rel


def visible_files(root):
    for parent, dirs, names in os.walk(root, followlinks=False):
        parent = Path(parent)
        dirs[:] = sorted(d for d in dirs if allowed(d) and not (parent/d).is_symlink()
                         and not os.path.lexists(parent/d/".git"))
        for name in sorted(names):
            if allowed(name):
                yield parent / name


def discover(root):
    # A shared preamble can contain the class declaration. Only select
    # files that actually open a document. This check never executes TeX.
    entries = []
    size = count = 0
    for src in visible_files(root):
        if src.suffix.lower() != ".tex":
            continue
        info = src.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_size > 16 << 20:
            continue
        size += info.st_size
        count += 1
        require(count <= 30000 and size <= 2 << 30, "検索上限を超えました。小さい原稿フォルダを選んでください。")
        # Skip control symbols (including escaped percent signs), comments
        # and doubled backslashes before inspecting the next command.
        if any(token[1] for token in re.finditer(
                rb"%[^\r\n]*|\\(begin\s*\{\s*document\s*\})|\\.", src.read_bytes())):
            entries.append(entry_path(root, src))
    require(entries, r"\begin{document} のある原稿が見つかりません。--entry で指定してください。")
    return entries


def input_pdfs(server, root, entry, work):
    # The server sees only the text copy. Use the same ordered candidates
    # as the chat importer, including edition-specific output folders.
    try:
        data = subprocess.run([server, "--tex-copy-inputs", work, entry],
                              capture_output=True, check=True, timeout=180)
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
        # A broken manuscript still goes through the normal chat diagnosis.
        print("  参照 PDF と PDF 図の確認を完了できない原稿がありました。", flush=True)
        return
    inputs = json.loads(data.stdout)
    if inputs["figures"] is None:
        print("  PDF 図の確認を完了できない原稿がありました。", flush=True)
    # A reference can be stale or unreadable. Copy the same candidates as
    # /tex. Only the selected entry's exact compiler output may be hidden.
    compiler_pdf = entry.parent / ".temp" / entry.with_suffix(".pdf").name
    for choices in [[p] for p in inputs["references"]] + (inputs["figures"] or []):
        for name in choices:
            rel = Path(name)
            compiler = rel == compiler_pdf and name in inputs["references"]
            if rel.is_absolute() or not all(
                    (allowed(p) or (compiler and p == ".temp"))
                    and p.lower() != "reference" and not any(c in p for c in "\n\r\t\\:")
                    for p in rel.parts):
                continue
            if (work / rel).is_file():
                break
            if rel.suffix.lower() != ".pdf":
                continue
            # Recheck every original component. The server knows only the
            # copy, so a missing directory here can still be a symlink there.
            current = root
            for part in rel.parts:
                current = current / part
                if current.is_symlink() or os.path.lexists(current / ".git"):
                    break
            else:
                if current.is_file():
                    yield current
                    break


def generated_bibliography(src):
    # A repeat import re-creates this file next to the new draft. Never
    # follow a name from a map or discard a locally edited bibliography.
    side = src.with_suffix(".map.json")
    try:
        for path in (src, side):
            info = path.lstat()
            if not stat.S_ISREG(info.st_mode) or info.st_size > 16 << 20:
                return False
        record = json.loads(side.read_bytes())
        return (record["format"] == "yumark-tex-map"
                and record["version"] == 1
                and record["hash"] == "sha256"
                and record["project"]["bibliography"] is True
                and Path(record["draft"]["path"]).name == src.with_suffix("").name
                and record["sync"]["generated"][src.name] == hashlib.sha256(src.read_bytes()).hexdigest())
    except (OSError, ValueError, TypeError, KeyError, RecursionError):
        return False


def copy_inputs(server, root, entries, work):
    # Only visible types consumed by the static importer. Leave old drafts,
    # history, app settings, VCS files and independent nested checkouts behind.
    count = size = skipped = 0
    def copy(src):
        nonlocal size, count, skipped
        ext = src.suffix.lower()[1:]
        info = src.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_size > (64 if ext == "pdf" else 16) << 20:
            skipped += 1
            return
        size += info.st_size
        count += 1
        require(count <= 30000 and size <= 2 << 30,
                "コピー上限（3万ファイル・2 GiB）を超えました。小さい原稿フォルダを選び直してください。")
        dst = work / src.relative_to(root)
        dst.parent.mkdir(parents=True, exist_ok=True)
        with src.open("rb") as original, dst.open("xb") as out:
            shutil.copyfileobj(original, out)

    outputs = {root / entry.with_suffix(".yu.bib") for entry in entries}
    for src in visible_files(root):
        if src in outputs and generated_bibliography(src):
            continue
        if src.suffix.lower()[1:] in TYPES:
            copy(src)
    require(all((work / p).is_file() for p in entries), "選択した原稿をコピーできません。原稿のあるフォルダを選択してください。")
    for n, entry in enumerate(entries, 1):
        if n == 1 or n == len(entries) or n % 10 == 0:
            print(f"参照 PDF と図の確認  {n}/{len(entries)}", flush=True)
        for src in input_pdfs(server, root, entry, work):
            copy(src)
    return dict(files=count, bytes=size, skipped=skipped)


def call(address, op, expected, file=THREAD, **fields):
    request = json.dumps(dict(op=op, file=file, **fields), ensure_ascii=False).encode()
    with socket.create_connection(address, timeout=900) as sock, sock.makefile("rb") as stream:
        sock.sendall(len(request).to_bytes(4, "big") + request)
        return read_reply(stream, expected)


def read_reply(stream, expected):
    header = stream.read(4)
    size = int.from_bytes(header, "big")
    if len(header) != 4 or not 0 < size <= MAX_WIRE:
        raise ValueError("サーバーから応答を受け取れません。")
    frame = stream.read(size)
    if len(frame) != size:
        raise ValueError("サーバーの応答が途中で切れました。")
    answer = json.loads(frame)
    result = answer.get("result")
    if expected == "export_pdf" and result in ("export", "export_pdf"):
        # Large exports follow the JSON frame on the same connection.
        if result == "export_pdf":
            count = answer["bytes"]
            if type(count) is not int or not 0 < count <= MAX_PDF_BYTES:
                raise ValueError("PDF のバイト数が不正です。")
            pdf = stream.read(count)
            if len(pdf) != count:
                raise ValueError("PDF の受信が途中で切れました。")
        else:
            pdf = base64.b64decode(answer["bytes"], validate=True)
        if not pdf.startswith(b"%PDF-") or not pdf.rstrip().endswith(b"%%EOF"):
            raise ValueError("PDF を読み取れません。")
        return pdf
    if result != expected:
        raise ValueError(answer.get("message", "アプリの版を確認してください。"))
    return answer


def attachment_report(record, entry, row, local):
    """Compare attachment labels with captured inputs without opening a path from a label."""
    names = record.get("attachment_requests") or []
    if not names:
        return
    inputs = set(record.get("inputs", ())) | set(record.get("media", ()))
    direct = suggested = 0

    def match(value):
        paths = {value, (entry.parent / value).as_posix()}
        hits = paths.intersection(inputs)
        return next(iter(hits)) if len(hits) == 1 else None

    local.write(f"  PDF に未埋め込みの添付指定 {len(names)} 件（同じパスは1件）\n")
    for name in names:
        local.write("    " + str(name)[:1024].replace("\t", " ") + "\n")
        if not isinstance(name, str) or len(name) > 1024:
            continue
        path = name.removeprefix("./")
        parts = path.split("/")
        if len(parts) > 64 or any(not allowed(p) or not p or ":" in p or "\\" in p for p in parts):
            continue
        found = match(path)
        if found:
            direct += 1
            local.write("      取り込み済みの入力と同じパス  " + found + "\n")
            continue
        # A macro prepending a base directory may be called with an already
        # prefixed path. Preserve the actual expansion and suggest only a
        # unique existing input. Never search by basename or rewrite TeX.
        hits = set()
        for n in range(1, (len(parts) + 1) // 2):
            if parts[:n] == parts[n:2*n]:
                candidate = match("/".join(parts[n:]))
                if candidate:
                    hits.add(candidate)
        if len(hits) == 1:
            suggested += 1
            local.write("      先頭の重複を除いた入力候補  " + hits.pop() + "\n")
    row.update(attachment_requests=len(names), attachment_inputs=direct,
               attachment_suggestions=suggested)


def migrate(address, project, entry, number, row, local):
    path = project / entry
    data = path.read_bytes()
    row["sha256_prefix"] = hashlib.sha256(data).hexdigest()[:12]
    row["stage"] = "chat"
    task = "check-" + str(number)
    call(address, "ask", "accepted", project=PROJECT, id=task, permission="accept_edits",
         message="/tex " + entry.as_posix(), open_apps={"studio": "執筆"})
    start = time.monotonic()
    previous = None
    while time.monotonic() - start < 900:
        turns = call(address, "sync", "snapshot")["chat"]
        current = next((t for t in reversed(turns) if t["id"] == task), None)
        if current:
            kinds = [event["kind"] for event in current.get("progress", [])]
            if kinds and kinds[-1] != previous:
                previous = kinds[-1]
                print("  ", previous, flush=True)
            if current["phase"] not in ("planning", "running", "synthesizing"):
                break
        time.sleep(0.12 if not current else 0.3)
    else:
        raise TimeoutError("移行の待ち時間を超えました。")
    if current["phase"] != "done":
        raise ValueError(current.get("reply", "移行が完了しませんでした。"))
    target = path.with_suffix(".yu")
    row["stage"] = "save"
    if path.read_bytes() != data or not target.is_file():
        bibliography = path.with_suffix(".yu.bib")
        if not target.exists() and bibliography.is_file():
            local.write("同名の文献ファイルを保護しました。手元の変更と元の文献を照合してください。\n"
                        + bibliography.relative_to(project).as_posix() + "\n")
        raise ValueError(current["reply"])
    mapping = json.loads(Path(str(target) + ".map.json").read_bytes())
    text = target.read_text(encoding="utf-8")
    record = mapping.get("project") or {}
    formulas = (mapping.get("math") or {}).get("formulas", [])
    failed = [x for x in formulas if x.get("reason")]
    references = mapping.get("unresolved_references") or []
    reference = mapping.get("reference_pdf") or {}
    row.update(saved=True, formulas=len(formulas), unconverted=len(failed),
               reference=reference.get("status", "missing"),
               unresolved_references=len(references),
               literal=text.count(r"\literal(") + text.count(r"\tex_literal("),
               pending=len(record.get("pending") or []), guided=bool(mapping.get("layout_guide")),
               missing_inputs=len(record.get("missing_inputs") or []))
    if reference.get("path"):
        local.write(f"  参照 PDF  {row['reference']}  {reference['path']}\n")
    # File names and snippets stay in the local log. The shareable report
    # contains only counters, a short source digest and the last stage.
    line = 1
    previous_at = 0
    for literal in re.finditer(r'\\(?:tex_)?literal\("', text):
        line += text.count("\n", previous_at, literal.start())
        previous_at = literal.start()
        command = re.match(r"\\\\([a-zA-Z@]+)", text[literal.end():literal.end()+128])
        name = "\\" + command[1] if command else "原文のまま"
        local.write(f"  .yu 行 {line}  {name}\n")
    for issue in failed:
        local.write(f"  数式 {issue.get('start', '?')}  " + str(issue.get("reason"))[:200] + "\n")
    for key in references:
        local.write("  未解決の参照 " + str(key)[:200] + "\n")
    for item in (record.get("pending") or []) + (record.get("missing_inputs") or []):
        local.write(str(item)[:200] + "\n")
    attachment_report(record, entry, row, local)
    row["stage"] = "reopen"
    file = PROJECT + "/" + entry.with_suffix(".yu").as_posix()
    snap = call(address, "sync", "snapshot", file=file, app_id="studio")
    known = snap["known"]
    if snap.get("source") != text or known["source"] != hashlib.sha256(target.read_bytes()).hexdigest():
        raise ValueError("再読み込み後の原稿が一致しません。")
    row["reopened"] = True
    row["stage"] = "pdf"
    pdf = call(address, "export", "export_pdf", file=file, base=known["source"], inputs=known["inputs"], format="pdf")
    preview = project.parent.parent / "preview" / entry.with_suffix(".pdf")
    preview.parent.mkdir(parents=True, exist_ok=True)
    with preview.open("xb") as out:
        out.write(pdf)
    row.update(pdf=True, stage="complete")


def diagnose(address, base, entries, report):
    call(address, "bind_project", "thread", previous="", project=PROJECT)
    with (base / "local-only.txt").open("x", encoding="utf-8") as local:
        for n, entry in enumerate(entries, 1):
            print(f"{n}/{len(entries)}  {entry}", flush=True)
            local.write(f"\n{n}  {entry}\n")
            row = dict(number=n, saved=False, reopened=False, pdf=False, stage="source")
            report["entries"].append(row)
            try:
                migrate(address, base / "documents/study", entry, n, row, local)
            except (ValueError, OSError, KeyError, TypeError) as exc:
                local.write(str(exc)[:2000] + "\n")
                print("  中断した段階", row["stage"], "  詳細は local-only.txt を参照してください。", flush=True)
            else:
                print("  PDF 書き出し済み。式の未変換", row["unconverted"], "原文のまま", row["literal"],
                      "未解決の参照", row["unresolved_references"], "図・入力の要確認",
                      row["pending"] + row["missing_inputs"], flush=True)
                if row.get("attachment_requests"):
                    print("  PDF に未埋め込みの添付指定", row["attachment_requests"],
                          "うち入力と同じパス", row["attachment_inputs"],
                          "先頭の重複を除いた候補", row["attachment_suggestions"], flush=True)
            local.flush()
            temp = base / ".report.tmp"
            temp.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
            temp.replace(base / "report.json")
    print("集計   ", base / "report.json", flush=True)
    print("作業先 ", base / "documents/study", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--new", type=Path, metavar="PROJECT")
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--entry", action="append", type=Path, default=[])
    selection.add_argument("--discover", action="store_true", help=r"\begin{document} を含む .tex を検索して移行")
    parser.add_argument("--check", action="store_true", help="画面を開かずに終了")
    parser.add_argument("work", type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    client, data = common["locations"](args.app)
    server = client.with_name("fuzukue-v3-server")
    for binary in [server, client, client.with_name("yumark_canvas")]:
        require(binary.is_file() and os.access(binary, os.X_OK), "アプリの組版機能を確認してください。")
    source = args.new.expanduser().resolve(strict=True) if args.new else None
    require(bool(source) == bool(args.entry or args.discover),
            "初回に --new と --entry または --discover を指定してください。")
    if source:
        entries = discover(source) if args.discover else list(dict.fromkeys(entry_path(source, name) for name in args.entry))
        require(0 < len(entries) <= 30000, "コピーできる原稿は3万ファイルまでです。")
        print(f"原稿 {len(entries)} 件を作業用フォルダへコピーします。", flush=True)
    base = common["working_directory"](args.work, source)
    workspace = base / "documents/study"
    marker = base / ".fuzukue-tex-copy"
    if source:
        # The directory was created exclusively for this run. A failed
        # initial copy must not block the next launch or remove a saved edit.
        workspace.mkdir()
        try:
            copies = copy_inputs(server, source, entries, workspace)
            marker.write_text("v1\n", encoding="ascii")
        except (OSError, SystemExit, KeyboardInterrupt):
            shutil.rmtree(workspace, ignore_errors=True)
            with suppress(OSError):
                workspace.parent.rmdir()
                base.rmdir()
            raise
        report = dict(version=1, copied=copies, entries=[])
    else:
        require(not workspace.is_symlink() and workspace.is_dir() and not marker.is_symlink()
                and marker.read_text(encoding="ascii") == "v1\n", "TeX 移行の作業コピーを指定してください。")
    env = common["environment"](client.parent, data, base)
    command = [server, "--home", base / "state", "--demo", "--root", base / "documents", "--listen", "127.0.0.1:0"]
    with common["running"](command, base, env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE) as child:
        require(select.select([child.stdout], [], [], 30)[0], "サーバーを起動できません。")
        line = child.stdout.readline().decode().strip()
        require(line.startswith("LISTEN 127.0.0.1:"), "作業コピーが使用中です。")
        address = line.split()[1]
        if source:
            diagnose(("127.0.0.1", int(address.rsplit(":", 1)[1])), base, entries, report)
            if args.check:
                return int(not all(row["pdf"] for row in report["entries"]))
        if not args.check:
            command = [client, "--profile", base / "profile", "--connect", address, "--file", THREAD]
            with common["running"](command, base, env) as gui:
                return gui.wait()
    return 0


if __name__ == "__main__":
    def finish(number, frame):
        raise SystemExit(128 + number)

    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, finish)
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyboardInterrupt) as exc:
        sys.exit(str(exc) or 1)
