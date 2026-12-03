#!/usr/bin/env python3
"""Observe Seatbelt, environment and process-group behavior on macOS."""
import json
import os
from pathlib import Path
import select
import signal
import socket
import subprocess
import sys
import tempfile


SANDBOX = "/usr/bin/sandbox-exec"
SENTINEL = "TORYO_PROBE_PARENT_ONLY"
CLEAN_ENV = {"PATH": "/usr/bin:/bin", "TORYO_PROBE_ALLOWED": "visible"}


def file_access(path, flags):
    try:
        fd = os.open(path, flags)
    except PermissionError:
        return False
    os.close(fd)
    return True


def child(root, port):
    try:
        with socket.socket() as client:
            client.settimeout(2)
            client.connect(("127.0.0.1", port))
        tcp = True
    except PermissionError:
        tcp = False
    return {
        "input_read": file_access(root / "input", os.O_RDONLY),
        "input_write": file_access(root / "input", os.O_WRONLY),
        "outside_read": file_access(root / "outside", os.O_RDONLY),
        "outside_write": file_access(root / "outside", os.O_WRONLY),
        "link_read": file_access(root / "scratch" / "link", os.O_RDONLY),
        "scratch_write": file_access(root / "scratch" / "file", os.O_WRONLY),
        "tcp": tcp,
        "parent_env": SENTINEL in os.environ,
        "allowed_env": os.environ.get("TORYO_PROBE_ALLOWED") == "visible",
    }


def compare(actual, expected):
    print(json.dumps(actual, sort_keys=True), flush=True)
    if actual != expected:
        raise RuntimeError(f"Unexpected result; expected {expected}")


def spawn_members():
    for detach in (False, True):
        if os.fork() == 0:
            if detach:
                os.setsid()
            signal.alarm(15)
            print(f"{'new-session' if detach else 'same-group'}:{os.getpid()}", flush=True)
            signal.pause()
            os._exit(0)
    signal.alarm(15)
    signal.pause()


def check_process_group(launcher, probe):
    members = {}
    with subprocess.Popen(
        launcher + probe + ["members"], env=CLEAN_ENV, stdout=subprocess.PIPE,
        start_new_session=True, bufsize=0,
    ) as leader:
        try:
            for _ in range(2):
                ready, _, _ = select.select([leader.stdout], [], [], 5)
                if not ready:
                    raise RuntimeError("Child did not report its PID")
                kind, pid = leader.stdout.readline().decode().split(":")
                members[kind] = int(pid)
            if os.getpgid(members["same-group"]) != leader.pid:
                raise RuntimeError("Child is not in the leader's group")
            if os.getpgid(members["new-session"]) != members["new-session"]:
                raise RuntimeError("Child did not enter its own session")
            os.killpg(leader.pid, signal.SIGKILL)
            leader.wait(timeout=5)
            # The detached child still holds stdout open after group cancellation.
            ready, _, _ = select.select([leader.stdout], [], [], 0.5)
            compare({"leader_killed": leader.returncode == -signal.SIGKILL,
                     "new_session_survives": not ready},
                    {"leader_killed": True, "new_session_survives": True})
        finally:
            if leader.poll() is None:
                os.killpg(leader.pid, signal.SIGKILL)
            if "new-session" in members:
                try:
                    os.kill(members["new-session"], signal.SIGKILL)
                except ProcessLookupError:
                    pass
            if leader.stdout.read() != b"":
                raise RuntimeError("Unexpected output after cleanup")


def main():
    print(f"macOS {os.uname().release} {os.uname().machine}", flush=True)
    probe = [sys.executable, "-I", str(Path(__file__).resolve())]
    os.environ[SENTINEL] = "fixture"
    if not Path(SANDBOX).is_file():
        raise RuntimeError(f"{SANDBOX} is unavailable")
    with tempfile.TemporaryDirectory(prefix="toryo-probe-") as directory, socket.socket() as listener:
        root = Path(directory).resolve()
        (root / "scratch").mkdir()
        for name in ("input", "outside", "scratch/file"):
            (root / name).write_text("fixture")
        (root / "scratch" / "link").symlink_to(root / "outside")
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        argv = probe + ["child", str(root), str(listener.getsockname()[1])]
        inherited = os.environ | CLEAN_ENV
        control = dict.fromkeys(("input_read", "input_write", "outside_read", "outside_write",
                                 "link_read", "scratch_write", "tcp", "parent_env", "allowed_env"), True)
        compare(json.loads(subprocess.check_output(argv, env=inherited, timeout=10)), control)
        listener.accept()[0].close()
        runtime = {sys.base_prefix, str(Path(sys.executable).resolve().parent), "/System", "/usr/lib"}
        paths = " ".join(f"(subpath {json.dumps(path)})" for path in sorted(runtime))
        profile = f"""
(version 1)
(deny default)
(allow process-fork process-exec sysctl-read)
(allow file-read* {paths} (literal {json.dumps(str(Path(__file__).resolve()))})
    (literal {json.dumps(str(root / 'input'))})
    (subpath {json.dumps(str(root / 'scratch'))}))
(allow file-write* (subpath {json.dumps(str(root / 'scratch'))}))
"""
        launcher = [SANDBOX, "-p", profile]
        expected = dict.fromkeys(control, False)
        expected.update(input_read=True, scratch_write=True, allowed_env=True)
        compare(json.loads(subprocess.check_output(launcher + argv, env=CLEAN_ENV, timeout=10)), expected)
        check_process_group(launcher, probe)


if __name__ == "__main__":
    if len(sys.argv) == 1:
        main()
    elif sys.argv[1] == "child":
        print(json.dumps(child(Path(sys.argv[2]), int(sys.argv[3]))))
    elif sys.argv[1] == "members":
        spawn_members()
