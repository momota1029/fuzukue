#!/usr/bin/env python3
"""Run a fresh offline Linux demo. The printed directory keeps all edits.

Set V3CLIENT, V3SERVER, YULANG_DIR, FUZUKUE_YUMARK_CANVAS, FUZUKUE_YUMARK_APP
and YUMARK_FONTS to the built programs, Yulang checkout and fonts.
"""

import os
import re
import select
import shutil
import signal
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

PAPER = "観察ノート.yu"
SLIDES = "曲線.yu"


def copy_samples():
    yu = Path(os.environ["YULANG_DIR"]) / "examples"
    data = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    demos = data / "fuzukue-v3/demo"
    demos.mkdir(parents=True, exist_ok=True)
    run = Path(tempfile.mkdtemp(prefix="run-", dir=demos))
    print(f"Demo folder: {run}", flush=True)
    docs = run / "documents"
    docs.mkdir()
    shutil.copyfile(yu / "yumark_structure/main.yu", docs / PAPER)
    shutil.copyfile(yu / "yumark_slides/main.yu", docs / SLIDES)
    return run


@contextmanager
def launch(command, stdout=None):
    # Each demo owns its two child groups, including the layout and app processes.
    with subprocess.Popen(
        command, stdout=stdout, stdin=subprocess.DEVNULL, start_new_session=True
    ) as child:
        try:
            yield child
        finally:
            if child.poll() is None:
                os.killpg(child.pid, signal.SIGTERM)
                try:
                    child.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    os.killpg(child.pid, signal.SIGKILL)


def listen(pipe, stopped):
    deadline = time.monotonic() + 15
    data = b""
    while not stopped() and time.monotonic() < deadline and len(data) < 80:
        if not select.select([pipe], [], [], 0.2)[0]:
            continue
        chunk = os.read(pipe.fileno(), 80)
        if not chunk:
            break
        data += chunk
        if b"\n" in data:
            ready = re.fullmatch(rb"LISTEN (127\.0\.0\.1:[0-9]+)", data.splitlines()[0])
            if ready:
                return ready[1].decode("ascii")
            break
    if not stopped():
        raise SystemExit("Demo server did not announce its loopback address.")


def main():
    for variable in (
        "V3CLIENT",
        "V3SERVER",
        "YULANG_DIR",
        "FUZUKUE_YUMARK_CANVAS",
        "FUZUKUE_YUMARK_APP",
        "YUMARK_FONTS",
    ):
        if not os.environ.get(variable):
            raise SystemExit(f"Set {variable} before starting the demo.")

    # Defer interruption until Popen has returned and its cleanup is registered.
    interrupted = 0

    def stop(signum, frame):
        nonlocal interrupted
        interrupted = signum

    signal.signal(signal.SIGINT, stop)
    signal.signal(signal.SIGTERM, stop)
    run = copy_samples()
    server = [
        os.environ["V3SERVER"],
        "--root",
        run / "documents",
        "--home",
        run / "server",
        "--listen",
        "127.0.0.1:0",
        "--demo",
    ]
    with launch(server, stdout=subprocess.PIPE) as service:
        address = listen(service.stdout, lambda: interrupted)
        if not interrupted:
            client = [
                os.environ["V3CLIENT"],
                "--connect",
                address,
                "--profile",
                run / "client",
                "--file",
                PAPER,
            ]
            with launch(client) as window:
                while not interrupted:
                    try:
                        return window.wait(timeout=0.2)
                    except subprocess.TimeoutExpired:
                        pass
    return 128 + interrupted


if __name__ == "__main__":
    raise SystemExit(main())
