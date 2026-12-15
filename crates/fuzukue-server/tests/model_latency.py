"""Measure actual settings responses on an isolated socket. No chat turns."""
import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import shlex
import socket
import subprocess
import sys
import tempfile
from time import perf_counter

from restart_client import recv, send

CAPABILITY = "role_model_stream"


def install_fixtures(home, env):
    cli = str(Path(__file__).with_name("resident_desk.py").resolve())
    for backend, flag in (("codex", "--fixture"), ("claude", "--claude-fixture")):
        wrapper = home / backend
        delay = 'if [ "$1" = auth ]; then /bin/sleep 0.6; fi\n' if backend == "claude" else ""
        wrapper.write_text("#!/bin/sh\necho start >> " + backend + ".starts\n" + delay +
                           "exec " + shlex.join([sys.executable, cli, flag]) + ' "$@"\n')
        wrapper.chmod(0o700)
        env["FUZUKUE_SERVER_" + backend.upper()] = str(wrapper)


@contextmanager
def server(binary, home, installed):
    (home / "config.toml").write_text("""port = 0
[models]
front = "fixture-front"
front_effort = "high"
[toryo]
host = "fixture"
distro = "fixture"
user = "fixture"
bridge = "/absent"
socket = "/absent"
owner_key_file = "/absent"
project_workspace = "fixture"
project_model = "fixture-worker"
""")
    env = os.environ.copy()
    if not installed:
        install_fixtures(home, env)
    with subprocess.Popen([binary, "serve", "--home", home], env=env,
                          stderr=subprocess.PIPE, text=True) as service:
        try:
            for line in service.stderr:
                if "listening on 127.0.0.1:" in line:
                    yield ("127.0.0.1", int(line.split(":")[-1]))
                    return
            raise RuntimeError("Server exited before listening")
        finally:
            service.terminate()


def profile(address, installed):
    with socket.create_connection(address, timeout=15) as conn, conn.makefile("rb") as reader:
        send(conn, op="hello", protocol_current=3, protocol_min=1, protocol_max=3,
             capabilities=["role_model_settings", CAPABILITY])
        streaming = CAPABILITY in recv(reader)["enabled_capabilities"]
        for run in ("cold", "warm"):
            start = perf_counter()
            if streaming:
                send(conn, op="stream_role_model_settings", thread_id=None)
            else:
                send(conn, op="get_role_model_settings", thread_id=None, discover=True)
            frame = recv(reader)
            current = perf_counter()
            assert frame["type"] == "role_model_settings"
            assert len(frame["defaults"]) == 5
            assert frame["defaults"]["front"]["effort"] == "high"
            first = current
            catalog = frame["catalog"]
            if catalog is None:
                assert streaming
                catalog = []
                seen = set()
                for _ in range(2):
                    page = recv(reader)
                    assert page["type"] == "role_model_catalog"
                    assert page["backend"] not in seen
                    assert all(m["backend"] == page["backend"] for m in page["models"])
                    if not catalog and page["models"]:
                        first = perf_counter()
                    catalog.extend(page["models"])
                    seen.add(page["backend"])
            end = perf_counter()
            if not installed:
                assert {row["model"] for row in catalog} == {
                    "fixture-front", "fixture-consult", "fixture-light", "fixture-heavy",
                    "fixture-sonnet", "fixture-haiku",
                }
            print(f"model_settings run={run} stream={int(streaming)} count={len(catalog)} "
                  f"current_ms={1000*(current-start):.3f} first_ms={1000*(first-start):.3f} "
                  f"all_ms={1000*(end-start):.3f}", flush=True)
        # An older peer must receive exactly one reply per command.
        send(conn, op="get_role_model_settings", thread_id=None, discover=True)
        legacy = recv(reader)
        assert legacy["type"] == "role_model_settings"
        assert sorted(legacy["catalog"], key=str) == sorted(catalog, key=str)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--installed", action="store_true",
                        help="Query installed CLIs for model metadata instead of fixtures")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as root:
        home = Path(root)
        with server(args.binary.resolve(), home, args.installed) as address:
            profile(address, args.installed)
        if not args.installed:
            assert len((home / "codex.starts").read_text().splitlines()) == 1
            assert len((home / "claude.starts").read_text().splitlines()) == 2
