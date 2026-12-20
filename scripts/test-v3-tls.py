#!/usr/bin/env python3
"""Check the v3 rustls listener with and without the issued client identity.

Run python3 scripts/test-v3-tls.py /path/to/fuzukue-v3-server
"""

import argparse
import json
import socket
import ssl
import subprocess
import tempfile
from contextlib import contextmanager
from pathlib import Path
from threading import Timer


@contextmanager
def listen(executable, work, identity):
    root = work / "documents"
    root.mkdir()
    (root / "main.yu").write_text("...\n", encoding="utf-8")
    command = [
        executable,
        "--root",
        root,
        "--home",
        work / "home",
        "--listen",
        "127.0.0.1:0",
        "--demo",
        "--tls",
        identity,
    ]
    with subprocess.Popen(
        command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE
    ) as process:
        timer = Timer(15, process.kill)
        timer.start()
        try:
            line = process.stdout.readline().decode().strip()
            timer.cancel()
            if not line.startswith("LISTEN 127.0.0.1:"):
                raise RuntimeError(f"v3 listener did not start ({line!r})")
            yield "127.0.0.1", int(line.rsplit(":", 1)[1])
        finally:
            timer.cancel()
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()


def list_files(address, folder, authenticated):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.load_verify_locations(cafile=folder / "ca.pem")
    if authenticated:
        ctx.load_cert_chain(folder / "cert.pem", folder / "key.pem")
    with (
        socket.create_connection(address, timeout=5) as raw,
        ctx.wrap_socket(raw, server_hostname="fuzukue.local") as tls,
    ):
        request = b'{"op":"list"}'
        tls.sendall(len(request).to_bytes(4, "big") + request)
        # TLS 1.3 may report a missing client certificate on the first read.
        with tls.makefile("rb") as stream:
            header = stream.read(4)
            length = int.from_bytes(header, "big")
            if len(header) != 4 or not 0 < length <= 32 << 20:
                raise RuntimeError("Invalid v3 reply length")
            return json.loads(stream.read(length))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        pair = work / "test pair"
        issue = ["bash", Path(__file__).with_name("v3-identity.sh"), pair]
        subprocess.run(issue, check=True, timeout=15)
        retry = subprocess.run(issue, check=False, stderr=subprocess.PIPE, timeout=15)
        if retry.returncode == 0:
            raise AssertionError("Existing identity directory accepted")
        with listen(args.server.resolve(), work, pair / "server") as address:
            reply = list_files(address, pair / "client", True)
            if reply != {
                "result": "files",
                "thread_settings": True,
                "journal": True,
                "files": ["main.yu"],
                "drafts": [],
                "demo": True,
                "threads": [{"key": ":dialogue", "title": ""}],
            }:
                raise AssertionError(reply)
            assert list_files(address, pair / "client-2", True) == reply
            assert (pair / "client" / "key.pem").read_bytes() != (
                pair / "client-2" / "key.pem"
            ).read_bytes()
            for identity in ("client", "client-2"):
                subprocess.run(
                    [
                        args.server.resolve(),
                        "memory-sync",
                        "--home",
                        work / identity,
                        "--connect",
                        f"{address[0]}:{address[1]}",
                        "--tls",
                        pair / identity,
                    ],
                    check=True,
                    timeout=8,
                )
            try:
                list_files(address, pair / "client", False)
            except ssl.SSLError as error:
                if error.reason not in {
                    "TLSV13_ALERT_CERTIFICATE_REQUIRED",
                    "SSLV3_ALERT_HANDSHAKE_FAILURE",
                }:
                    raise
            else:
                raise AssertionError("Anonymous client obtained a reply")
    print("v3 TLS passed (authenticated list, anonymous client rejected)")


if __name__ == "__main__":
    main()
