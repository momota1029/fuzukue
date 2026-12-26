"""Check launcher races, shared connections and shutdown with disposable v3 servers."""
import json
import os
import re
import runpy
import socket
import subprocess as sp
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path
from threading import Timer

v3 = runpy.run_path(str(Path(__file__).with_name("test-v3-folders.py")))
server = Path(sys.argv[1]).resolve()
desktop = ["--desktop", "--reuse"]


def command(d, *args, codex=None):
    return [server, "--home", d / "home", "--root", d / "docs",
            "--listen", "127.0.0.1:0", *(["--codex", codex] if codex else ["--demo"]), *args]


@contextmanager
def launch(cmd):
    with sp.Popen(cmd, stdin=sp.DEVNULL, stdout=sp.PIPE) as child:
        timer = Timer(40, child.kill)
        timer.start()
        try:
            yield child
        finally:
            timer.cancel()
            if child.poll() is None:
                child.kill()
            child.wait(timeout=5)


def join(cmd, success=True):
    result = sp.run(cmd, capture_output=True, timeout=8)
    assert (result.returncode == 0) == success, result.stderr
    if not success:
        assert not result.stdout
    return result.stdout.split()


def probe(d, stop=None):
    args = ["--session-status"] if stop is None else ["--stop-session", stop]
    result = sp.run([server, *args, "--home", d / "home"], capture_output=True,
                    check=True, timeout=8)
    assert re.fullmatch(rb"[A-Z]+(?: [a-f0-9]{32})?\r?\n", result.stdout), result
    return result.stdout.decode().strip()


def generation(d, kind="DESKTOP"):
    mode, token = probe(d).split()
    assert mode == kind
    return token


def tray(d):
    cmd = command(d, *desktop)
    home = d / "home"
    assert probe(d) == probe(d, "0" * 32) == "STOPPED"
    assert not home.exists()
    with launch(cmd) as first:
        *_, key = first.stdout.readline().decode().split()
        previous = generation(d)
        assert previous != key and probe(d, key) == "STALE"
        # A crash leaves both the announcement and the history lock file.
        first.kill()
        first.wait(timeout=5)
    assert probe(d) == "STOPPED"
    if os.name == "posix":
        # A new owner has arrived but has not yet published its own session.
        import fcntl
        with (home / "server.lock").open("r+") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            assert probe(d) == probe(d, previous) == "UNAVAILABLE"
    with launch(cmd) as proc:
        _, address, key = proc.stdout.readline().decode().split()
        token = generation(d)
        assert token not in (previous, key)
        assert probe(d, previous) == probe(d, "../server.lock") == "STALE"
        # A quit helper that crashed or timed out must not arm a later stop.
        abandoned = home / ("server-stop-" + token)
        abandoned.write_text("a" * 32)
        deadline = time.monotonic() + 3
        while abandoned.exists() and time.monotonic() < deadline:
            time.sleep(0.025)
        assert not abandoned.exists() and generation(d) == token
        endpoint = ("127.0.0.1", int(address.split(":")[1]))
        with v3["client"](endpoint) as api:
            api("list", "files")
            # Requests in flight include an incomplete frame, even before
            # deserialization, and a transfer paused between files.
            with socket.create_connection(endpoint, timeout=4) as partial:
                partial.sendall(b"\x00\x00")
                time.sleep(0.15)
                assert probe(d, token) == "BUSY"
            api("start_folder", "accepted", path="原稿/report", source="copy", count=1)
            assert probe(d, token) == "BUSY"
            api("finish_folder", "error")
            time.sleep(0.6)
            assert generation(d) == token
            api("list", "files")
            # The user confirmed an explicit stop with an idle desk open.
            assert probe(d, token) == "STOPPED"
        assert proc.wait(timeout=5) == 0
        assert probe(d, token) == "STOPPED"
        assert not (home / "server-session.json").exists()
        assert not list(home.glob("server-stop-*")) and not list(home.glob("server-busy-*"))


def local(d):
    cmd = command(d, *desktop)
    record = d / "home/server-session.json"
    with launch(cmd) as a, launch(cmd) as b:
        first = a.stdout.readline().split()
        assert len(first) == 3 and first[0] == b"LISTEN"
        assert first == b.stdout.readline().split()
        if os.name == "posix":
            assert record.stat().st_mode & 0o077 == 0
        address = ("127.0.0.1", int(first[1].split(b":")[1]))
        with v3["client"](address) as remaining:
            with v3["client"](address) as closing:
                closing("list", "files")
                remaining("desktop_idle", "accepted", key=first[2].decode())
                join(command(d), False)
                ready = d / "launch reply"
                assert not join([*cmd, "--ready-file", ready])
                assert ready.read_bytes().split() == first
                join([*cmd, "--ready-file", ready], False)
                assert ready.read_bytes().split() == first  # Never overwrite.
                ready.unlink()
                join([*cmd, "--ready-file", ready, "--root", d], False)
                assert ready.read_bytes().startswith(b"ERROR ")
            time.sleep(4)
            assert {a.poll(), b.poll()} == {None, 0}
            remaining("list", "files")
        time.sleep(1)
        assert join(cmd) == first
        with v3["client"](address) as again:
            again("list", "files")
        assert a.wait(timeout=7) == b.wait(timeout=7) == 0
        assert not record.exists()
    # Simulate a crash. A stale file never wins against a free lock.
    record.write_bytes(b"stale")
    with launch(cmd) as proc:
        fresh = proc.stdout.readline().split()
        assert fresh[0] == b"LISTEN" and fresh[2] != first[2]
        assert join(cmd) == fresh


def shared(d):
    # A stale address must not cause the helper to attach to another server.
    other = d / "unrelated"
    (other / "docs").mkdir(parents=True)
    with launch(command(d)) as owner, launch(command(other)) as second:
        address = owner.stdout.readline().split()[1]
        assert generation(d, "SHARED") != generation(other, "SHARED")
        assert join(command(d, *desktop)) == [b"CONNECT", address, b"plain"]
        record = d / "home/server-session.json"
        data = json.loads(record.read_bytes())
        data["address"] = second.stdout.readline().split()[1].decode()
        record.write_text(json.dumps(data))
        join(command(d, *desktop), False)
    pair = d / "tls"
    sp.run(["bash", Path(__file__).with_name("v3-identity.sh"), pair], check=True,
           stdout=sp.DEVNULL, timeout=15)
    cmd = command(d, "--tls", pair / "server", "--manage-workspaces")
    attach = command(d, *desktop, "--client-tls", pair / "client")
    with launch(cmd) as proc:
        _, address = proc.stdout.readline().split()
        join(command(d, *desktop), False)
        assert join(attach) == [b"CONNECT", address, b"tls"]
        assert proc.wait(timeout=20) == 0
    with launch([*cmd, "--keep-alive"]) as proc:
        _, address = proc.stdout.readline().split()
        assert join(attach) == [b"CONNECT", address, b"tls"]
        token = generation(d, "SHARED")
        time.sleep(16)
        assert join(attach) == [b"CONNECT", address, b"tls"]
        assert probe(d, token) == "STOPPED"
        assert proc.wait(timeout=5) == 0


def busy(d):
    # A turn outlives the initiating connection. Its final state must commit.
    fake = d / "codex"
    fake.write_text("""#!/bin/sh
if [ "$1" = exec ] && [ "$2" = --help ]; then exit 0; fi
cat >/dev/null
sleep 5
echo '{"reply":"finished","tasks":[]}'
""")
    fake.chmod(0o700)
    cmd = command(d, *desktop, codex=fake)
    with launch(cmd) as proc:
        address = proc.stdout.readline().split()[1]
        join(command(d, *desktop), False)  # Never switch a demo into paid chat.
        with v3["client"](("127.0.0.1", int(address.split(b":")[1]))) as api:
            api("ask", "accepted", file=":dialogue", message="hello", id="busy")
        assert probe(d, generation(d)) == "BUSY"
        assert proc.wait(timeout=16) == 0
    turns = [turn for f in (d / "home").glob("*.json")
             if len(f.stem) == 64 for turn in json.loads(f.read_bytes())["turns"]]
    assert turns[-1]["phase"] == "done" and turns[-1]["reply"] == "finished", turns


if __name__ == "__main__":
    for test in (tray, local, busy, shared):
        with tempfile.TemporaryDirectory() as folder:
            d = Path(folder)
            (d / "docs").mkdir()
            test(d)
            print(f"v3 session: {test.__name__} passed", flush=True)
