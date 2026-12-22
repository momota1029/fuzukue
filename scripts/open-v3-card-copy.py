#!/usr/bin/env python3
"""Start a private writing-card copy with a matched v3 desktop and server.

The source is passed only to --copy-cards, never registered with the server.
The desktop runs without Codex. Reopen using the working directory alone.
"""
import argparse
from contextlib import contextmanager, suppress
import json
import os
from pathlib import Path
import select
import signal
import socket
import subprocess
import sys

PROJECT = "原稿/カード"
THREAD = ":dialogue"


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def locations(package):
    package = package.expanduser().resolve(strict=True)
    if (package / "Contents/MacOS").is_dir():
        programs = package / "Contents/MacOS"
        return programs / "fuzukue", package / "Contents/Resources"
    return package / "data/linux/fuzukue-v3-client", package / "data"


def working_directory(path, source):
    path = path.expanduser().absolute()
    require(path.name not in ("", ".", ".."), "作業用フォルダの名前を指定してください。")
    base = path.parent.resolve(strict=True) / path.name
    require(not base.is_symlink(), "リンクを作業先には使用できません。")
    for folder in (base, *base.parents):
        require(not os.path.lexists(folder / ".git"), "Git 管理外の作業先を指定してください。")
    if source is not None:
        require(source.is_dir(), "コピー元のフォルダを指定してください。")
        require(not any(source.samefile(p) for p in base.parents), "コピー元の外を指定してください。")
        require(not base.exists(), "作業先は既に存在します。再開するには --new を外してください。")
        base.mkdir(mode=0o700)
        (base / "documents").mkdir()
    for folder in (base, base / "documents"):
        require(folder.is_dir() and not folder.is_symlink(), "作業用フォルダを確認してください。")
    for name in ("home", "profile", "state"):
        require(not (base / name).is_symlink(), "設定フォルダにリンクは使用できません。")
    return base


def environment(programs, data, base):
    keys = ("PATH USER LOGNAME LANG LANGUAGE LC_ALL LC_CTYPE LC_MESSAGES TZ TMPDIR "
            "XAUTHORITY DISPLAY WAYLAND_DISPLAY XDG_RUNTIME_DIR XDG_DATA_DIRS XMODIFIERS "
            "GTK_IM_MODULE QT_IM_MODULE DBUS_SESSION_BUS_ADDRESS LIBGL_ALWAYS_SOFTWARE")
    env = {key: os.environ[key] for key in keys.split() if key in os.environ}
    if "XAUTHORITY" not in env and (Path.home() / ".Xauthority").is_file():
        env["XAUTHORITY"] = str(Path.home() / ".Xauthority")
    home = base / "home"
    home.mkdir(exist_ok=True)
    env.update(HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
               XDG_CACHE_HOME=str(home / ".cache"), XDG_DATA_HOME=str(home / ".local/share"),
               XDG_STATE_HOME=str(home / ".local/state"), YUMARK_FONTS=str(data / "fonts"),
               FUZUKUE_YUMARK_CANVAS=str(programs / "yumark_canvas"),
               FUZUKUE_YUMARK_APP=str(programs / "yumark-app"), FUZUKUE_V3_LANGUAGE="ja")
    return env


@contextmanager
def running(command, base, env, **options):
    with subprocess.Popen(command, env=env, cwd=base, start_new_session=True, **options) as child:
        try:
            yield child
        finally:
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(8)
                except subprocess.TimeoutExpired:
                    child.kill()


def connect(address, op, expected, **data):
    if op != "list":
        data.update(file=THREAD, project=PROJECT)
    payload = json.dumps(dict(op=op, **data)).encode()
    with socket.create_connection(address, timeout=30) as sock, sock.makefile("rb") as stream:
        sock.sendall(len(payload).to_bytes(4, "big") + payload)
        size = int.from_bytes(stream.read(4), "big")
        require(0 < size <= 32 << 20, "サーバーの応答を読み取れません。")
        reply = json.loads(stream.read(size))
        require(reply["result"] == expected, reply.get("message", "カード対応版を使用してください。"))
        return reply


def prepare(address):
    listing = connect(address, "list", "files")
    require(listing["demo"], "デモ用のサーバーを確認できません。")
    thread = next((t for t in listing["threads"] if t["key"] == THREAD), None)
    require(thread is not None, "作業用の対話が見つかりません。")
    if not thread.get("project"):
        connect(address, "bind_project", "thread", previous="")
    else:
        require(thread["project"] == PROJECT, "作業用の対話が別のフォルダに接続されています。")

    def query(kind, **values):
        return connect(address, "project_cards", "cards", query=dict(kind=kind, **values))["page"]

    decks = query("decks")["decks"]
    count = sum(query("index", deck=d)["total"] for d in decks)
    require(count, "作業先にカードが見つかりません。")
    print(f"原稿 {len(decks)} 件、カード {count} 枚。［対話］の［カード］から編集できます。", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True,
                        help="Fuzukue v3.app または WSL 版の Fuzukue-v3 フォルダ")
    parser.add_argument("--new", type=Path, metavar="SOURCE", help="初回のみコピー元を指定")
    parser.add_argument("--check", action="store_true", help="読込を確認し、画面を開かずに終了")
    parser.add_argument("work", type=Path, help="専用の作業先。初回は存在しないフォルダを指定")
    args = parser.parse_args()
    os.umask(0o077)
    client, data = locations(args.app)
    server = client.with_name("fuzukue-v3-server")
    for p in (client, server):
        require(p.is_file() and os.access(p, os.X_OK), f"実行ファイルを確認してください  {p}")
    source = args.new.expanduser().resolve(strict=True) if args.new else None
    base = working_directory(args.work, source)
    docs = base / "documents"
    copy = docs / "カード"
    manifest = copy / ".fuzukue-card-copy.json"
    if source:
        try:
            subprocess.run([server, "--copy-cards", source, copy], cwd=base, check=True,
                           env={k: v for k, v in os.environ.items() if not k.startswith("FUZUKUE_")})
        finally:
            # A wrong choice (for instance, the card folder itself) is
            # retryable. Remove only empty directories we just created.
            if not os.path.lexists(copy):
                with suppress(OSError):
                    docs.rmdir()
                    base.rmdir()
    require(not copy.is_symlink() and not manifest.is_symlink() and manifest.is_file()
            and not os.path.lexists(copy / ".git"), "検証済みのカードの作業コピーを指定してください。")
    record = json.loads(manifest.read_bytes())
    require(record.get("format") == "fuzukue-card-copy" and record.get("version") == 1,
            "作業コピーの形式を確認してください。")
    print(f"作業コピー  {copy}", flush=True)
    env = environment(client.parent, data, base)
    command = [server, "--home", base / "state", "--demo", "--root", docs, "--listen", "127.0.0.1:0"]
    with running(command, base, env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE) as child:
        require(select.select([child.stdout], [], [], 30)[0], "サーバーの起動を確認できません。")
        line = child.stdout.readline().decode().strip()
        require(line.startswith("LISTEN 127.0.0.1:"), "起動できません。作業先の重複を確認してください。")
        address = line.split()[1]
        prepare(("127.0.0.1", int(address.rsplit(":", 1)[1])))
        if not args.check:
            command = [client, "--profile", base / "profile", "--connect", address, "--file", THREAD]
            with running(command, base, env) as gui:
                raise SystemExit(gui.wait())


if __name__ == "__main__":
    def finish(number, frame):
        raise SystemExit(128 + number)

    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, finish)
    try:
        main()
    except (KeyboardInterrupt, subprocess.CalledProcessError):
        sys.exit(1)
    except (OSError, ValueError) as exc:
        sys.exit(str(exc))
