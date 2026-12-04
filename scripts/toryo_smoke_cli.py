"""Start a disposable Toryo server and call its CLI as the protected owner."""
import ctypes
from contextlib import contextmanager
import json
import os
import select
import socket
import subprocess


def protect_credentials():
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(4, 0, 0, 0, 0) != 0:  # Linux PR_SET_DUMPABLE
        errno = ctypes.get_errno()
        raise OSError(errno, os.strerror(errno))


def stop_on_term(_signal, _frame):
    raise SystemExit(143)


@contextmanager
def owner_cli(root, bins):
    key_path = root / "owner-key"
    # The server and client protect their memory with PR_SET_DUMPABLE too.
    with subprocess.Popen(
        [bins / "toryo-server", root / "management", "smoke-owner",
         "--agent-owner", "--owner-key-file", key_path],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
    ) as server:
        try:
            if not select.select([server.stdout], [], [], 20)[0]:
                raise RuntimeError("Toryo did not announce its socket")
            endpoint = server.stdout.readline().decode().strip()
            if not endpoint:
                raise RuntimeError("Toryo exited before announcing its socket")
            key = key_path.read_bytes().strip()
            key_path.unlink()

            def toryo(kind, op, **args):
                payload = json.dumps({"op": op, **args}).encode()
                # A socketpair keeps the key out of argv, env, files, and reopenable pipes.
                writer, reader = socket.socketpair()
                with writer, reader:
                    with subprocess.Popen(
                        [bins / "toryo", endpoint, "-", kind], stdin=reader,
                        stdout=subprocess.PIPE,
                    ) as client:
                        writer.sendall(key + b"\n" + payload)
                        writer.shutdown(socket.SHUT_WR)
                        output, _ = client.communicate()
                        if client.returncode:
                            raise RuntimeError(f"Toryo {kind} {op} failed")
                return json.loads(output).get("value")

            yield toryo
        finally:
            if server.poll() is None:
                server.terminate()
            try:
                server.wait(timeout=15)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()
