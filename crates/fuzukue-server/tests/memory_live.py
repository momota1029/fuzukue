#!/usr/bin/env python3
"""Use the native sign-in to check proactive memory and recall across a server restart."""

import argparse
from contextlib import closing
import os
from pathlib import Path
import secrets
import shlex
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from restart_client import replay, request, terminal


def exercise(args, home):
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    assert port not in {49943, 49954, 49964}
    address = ("127.0.0.1", port)
    config = home / "config.toml"
    config.write_text(f"""port = {port}
[models]
front = "{args.model}"
command = "{args.model}"
[desk]
adapter = "{args.adapter}"
[toryo]
host = "unused-memory-fixture"
distro = "absent"
user = "nobody"
bridge = "/unused-memory-fixture/no-toryo-bridge"
socket = "/unused-memory-fixture/no-toryo-socket"
project_workspace = "unused"
project_model = "unused"
owner_key_file = "unused"
""")
    env = os.environ.copy()
    if args.adapter == "claude":
        # Only record that the documented disable switch reached the CLI process.
        claude = shutil.which("claude")
        assert claude, "Claude Code executable is unavailable"
        wrapper = home / "check-claude-launch"
        wrapper.write_text(
            "#!/bin/sh\n"
            '[ "$CLAUDE_CODE_DISABLE_AUTO_MEMORY" = 1 ] || exit 81\n'
            'printf "disabled\\n" >> "$CLAUDE_LAUNCH_CHECK"\n'
            f'exec {shlex.quote(claude)} "$@"\n'
        )
        wrapper.chmod(0o700)
        env["FUZUKUE_SERVER_CLAUDE"] = str(wrapper)
        env["CLAUDE_LAUNCH_CHECK"] = str(home / "claude-launches")
    process = None

    def start():
        nonlocal process
        process = subprocess.Popen([args.server, "serve", "--home", str(home)], cwd=home, env=env)
        for _ in range(150):
            try:
                request(address, op="list_threads")
                return
            except ConnectionError:
                assert process.poll() is None, "Server exited before listening"
                time.sleep(0.05)
        raise AssertionError("Server did not bind")

    def stop():
        if process is not None and process.poll() is None:
            process.terminate()
            status = process.wait(timeout=10)
            # On Windows terminate uses TerminateProcess. On POSIX the server handles SIGTERM.
            assert status == (1 if os.name == "nt" else 0), status

    def ask(title, text):
        thread = request(address, op="create_thread", title=title)["thread"]["id"]
        posted = request(address, op="post_message", thread_id=thread, client_request_id="message", text=text)
        events = list(replay(address, thread, posted["cursor"] - 1, terminal, timeout=120))
        assert events[-1]["outcome"] == "completed", events
        return thread, events

    fact = f"Juniper Ledger {secrets.token_hex(3)}"
    try:
        start()
        first, saved = ask("First conversation",
                          f"By the way, my preferred heading for weekly reading notes is '{fact}'. How's it going?")
        with closing(sqlite3.connect(home / "conversations.sqlite3")) as db:
            rows = db.execute("SELECT title, body FROM memory_items WHERE archived_at IS NULL").fetchall()
            assert any(fact in title or fact in body for title, body in rows), rows
        assert any(e["type"] == "progress" and e["text"].startswith("memory_save ") for e in saved), saved
        stop()
        start()
        second, recalled = ask("New conversation", "What's my preferred heading for weekly reading notes? Give the exact heading.")
        assert first != second
        reply = "".join(e["text"] for e in recalled if e["type"] == "reply_delta")
        assert fact in reply, recalled
        if args.adapter == "claude":
            assert (home / "claude-launches").read_text().splitlines() == ["disabled", "disabled"]
        print(f"{args.adapter}: proactive memory_save visible; fresh conversation recalled the exact synthetic fact after restart")
    finally:
        stop()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", required=True, type=lambda value: str(Path(value).resolve()))
    parser.add_argument("--adapter", required=True, choices=("codex", "claude"))
    parser.add_argument("--model", required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="fuzukue-memory-live-") as directory:
        exercise(args, Path(directory))
