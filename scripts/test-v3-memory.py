#!/usr/bin/env python3
"""Check durable v3 memory and offline device exchange with only local test data.

python3 scripts/test-v3-memory.py /path/to/fuzukue-v3-server
"""

import argparse
import json
import runpy
import socket
import subprocess
import tempfile
from pathlib import Path

# Reuse the real demo-server launcher and chat protocol, without a canvas.
v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
server = v3["server"]
client = v3["client"]
until_complete = v3["until_complete"]
FILE = v3["FILE"]


def tools(executable, home, *calls):
    """Invoke a new MCP process so every read must come from durable records."""

    def request(method, number=None, **params):
        msg = {"jsonrpc": "2.0", "method": method, "params": params}
        if number is not None:
            msg["id"] = number
        return json.dumps(msg, ensure_ascii=False) + "\n"

    data = request(
        "initialize",
        0,
        protocolVersion="2025-06-18",
        capabilities={},
        clientInfo={"name": "v3-test", "version": "1"},
    )
    data += request("notifications/initialized")
    data += request("tools/list", 1)
    for number, (name, args) in enumerate(calls, 2):
        data += request("tools/call", number, name=name, arguments=args)
    output = subprocess.run(
        [executable, "memory-mcp", "--home", home],
        input=data.encode(),
        stdout=subprocess.PIPE,
        check=True,
        timeout=30,
    ).stdout
    replies = [json.loads(line) for line in output.splitlines()]
    assert [r["id"] for r in replies] == list(range(len(calls) + 2))
    assert "tools" in replies[0]["result"]["capabilities"]
    names = {t["name"] for t in replies[1]["result"]["tools"]}
    assert {"memory_save", "memory_search", "memory_read"} <= names
    values = []
    for reply in replies[2:]:
        result = reply["result"]
        assert not result["isError"], result
        [item] = result["content"]
        assert item["type"] == "text"
        values.append(json.loads(item["text"]))
    return values


def save(title, body):
    return "memory_save", {"title": title, "body": body}


def search(query):
    return "memory_search", {"query": query, "limit": 20}


def read(result):
    return "memory_read", {"id": result["id"]}


def sync(executable, home, addr):
    subprocess.run(
        [
            executable,
            "memory-sync",
            "--home",
            home,
            "--connect",
            f"{addr[0]}:{addr[1]}",
        ],
        check=True,
        timeout=30,
    )


def chat(addr):
    with client(addr) as call:
        call("create", "saved", source="OnlyInManuscript")
        initial = call("sync", "snapshot")
        call("state", "saved", base=initial["known"]["app"], state=["OnlyInAppState"])
        call("ask", "accepted", message="雨上がりの散歩に行こう", id="walk")
        first = until_complete(call, "walk")["chat"][-1]
        assert first["phase"] == "done" and first["reply"]
        call(
            "ask",
            "accepted",
            message="「旧」を「新」に置換",
            id="change",
            app="旧 OnlyInDefinition",
        )
        first, second = until_complete(call, "change")["chat"]
        assert second["phase"] == "proposed" and second["reply"]
        return [first, second]


def check_conversations(executable, home, turns):
    walk, change, *private = tools(
        executable,
        home,
        search("雨上がり 散歩"),
        search("置換"),
        search("OnlyInManuscript"),
        search("OnlyInAppState"),
        search("OnlyInDefinition"),
    )
    assert all(item["items"] == [] for item in private)
    [a], [b] = walk["items"], change["items"]
    records = tools(executable, home, read(a), read(b))
    for turn, hit, record in zip(turns, (a, b), records):
        assert record == {
            "kind": "conversation",
            "file": FILE,
            "turn_id": turn["id"],
            "id": hit["id"],
            "message": turn["message"],
            "reply": turn["reply"],
        }
    return {a["id"], b["id"]}


def check_delta(executable, home, known, missing):
    """A peer missing one record should receive only that record, once."""
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        listener.settimeout(10)
        address = "127.0.0.1:" + str(listener.getsockname()[1])
        cmd = [executable, "memory-sync", "--home", home, "--connect", address]
        with subprocess.Popen(cmd) as process:
            try:
                conn, _ = listener.accept()
                conn.settimeout(10)
                with conn, conn.makefile("rb") as stream:

                    def exchange(reply):
                        size = int.from_bytes(stream.read(4), "big")
                        assert 0 < size < 65536, size
                        request = json.loads(stream.read(size))
                        body = json.dumps(reply).encode()
                        conn.sendall(len(body).to_bytes(4, "big") + body)
                        return request

                    # The relay need not enumerate shared records in local order.
                    ids = exchange(
                        {"result": "memory_ids", "ids": sorted(known, reverse=True)}
                    )
                    assert ids == {"op": "memory_ids"}
                    upload = exchange({"result": "accepted"})
                    assert upload["op"] == "memory_import"
                    [record] = upload["records"]
                    assert record["id"] == missing
                    assert stream.read(1) == b""
                assert process.wait(timeout=10) == 0
            finally:
                if process.poll() is None:
                    process.kill()


def test(executable, temp):
    root, relay, a, b = [temp / name for name in ("documents", "relay", "a", "b")]
    for folder in (root, relay, a, b):
        folder.mkdir()

    # More than one batch, and the same note independently entered on A and B.
    notes = [save(f"校正 {i:02}", f"図版の確認 {i:02}") for i in range(17)]
    stored = tools(executable, a, *notes)
    shared, offline = tools(executable, b, notes[0], save("旅行", "水筒と方位磁針"))
    assert shared == stored[0]
    expected = {item["id"] for item in stored}
    assert len(expected) == len(notes)

    with server(executable, root, relay) as addr:
        turns = chat(addr)
        sync(executable, a, addr)
    check_conversations(executable, a, turns)
    (missing,) = tools(executable, b, search("散歩"))
    assert not missing["items"]

    # The first client has exited. B can recover its records after a server restart.
    with server(executable, root, relay) as addr:
        sync(executable, b, addr)
        sync(executable, b, addr)
    check_conversations(executable, b, turns)
    (on_b,) = tools(executable, b, search("校正 図版"))
    assert {item["id"] for item in on_b["items"]} == expected
    assert len(on_b["items"]) == len(expected)
    (before,) = tools(executable, a, search("方位磁針"))
    assert not before["items"]

    # A comes back without B. Previously replicated records must stay unchanged.
    with server(executable, root, relay) as addr:
        sync(executable, a, addr)
    conversations = check_conversations(executable, a, turns)
    on_a, trip = tools(executable, a, search("校正 図版"), search("方位磁針"))
    assert {item["id"] for item in on_a["items"]} == expected
    [hit] = trip["items"]
    assert hit["id"] == offline["id"]
    check_delta(executable, a, expected | conversations, offline["id"])
    (record,) = tools(executable, a, read(hit))
    assert record == {
        "kind": "note",
        "title": "旅行",
        "body": "水筒と方位磁針",
        "id": hit["id"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        test(args.server, Path(folder))
    print(
        "v3 memory: demo conversations, MCP notes/search and offline device sync passed"
    )


if __name__ == "__main__":
    main()
