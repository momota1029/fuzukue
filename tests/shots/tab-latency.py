"""Measure actual tab clicks against a disposable production server over delayed loopback."""
import asyncio
from collections import Counter
from contextlib import contextmanager
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import sys
import threading

setup = int(os.getenv("FUZUKUE_SHOT_CONNECT_MS", "240")) / 1000
rtt = int(os.getenv("FUZUKUE_SHOT_RTT_MS", "80")) / 1000
counts = Counter()


def seed(home):
    with sqlite3.connect(home / "conversations.sqlite3") as db:
        for index in range(2):
            thread = f"thread-{index:032x}"
            db.execute("INSERT INTO threads(id,title) VALUES (?,?)", (thread, f"Discussion {index}"))
            db.execute("INSERT INTO editor_tabs(thread_id,generation,last_used_at) VALUES (?,1,unixepoch())", (thread,))
            def events():
                for turn in range(1, 14401):
                    yield thread, turn*3-2, json.dumps(dict(type="user_message", client_request_id=str(turn), text=f"Question {turn}"))
                    yield thread, turn*3-1, json.dumps(dict(type="reply_delta", text=f"Reply {index}/{turn}"))
                    yield thread, turn*3, '{"type":"turn_finished","outcome":"completed"}'
            db.executemany("INSERT INTO events(thread_id,cursor,body) VALUES (?,?,?)", events())
        db.execute("INSERT INTO memos(id,text) VALUES ('memo-local','Notes')")
        db.execute("INSERT INTO editor_tabs(memo_id,generation,last_used_at) VALUES ('memo-local',1,unixepoch())")


async def relay(reader, writer, requests):
    # Schedule delivery independently for each frame, so pipelined requests
    # pay one round trip. Apply the connection cost only once per socket.
    loop = asyncio.get_running_loop()
    ready = loop.time() + (setup if requests else 0)
    while line := await reader.readline():
        if requests:
            counts[json.loads(line)["op"]] += 1
        loop.call_at(max(ready, loop.time()) + rtt / 2, writer.write, line)


async def proxy(reader, writer):
    upstream, output = await asyncio.open_connection("127.0.0.1", port, limit=2**24)
    tasks = [asyncio.create_task(relay(reader, output, True)),
             asyncio.create_task(relay(upstream, writer, False))]
    try:
        await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
    finally:
        for task in tasks:
            task.cancel()
        writer.close()
        output.close()
        await asyncio.gather(*tasks, return_exceptions=True)


async def run():
    stopped = asyncio.Event()
    asyncio.get_running_loop().add_signal_handler(signal.SIGTERM, stopped.set)
    async with await asyncio.start_server(proxy, "127.0.0.1", 0, limit=2**24) as listener:
        print(f"listening on 127.0.0.1:{listener.sockets[0].getsockname()[1]}", flush=True)
        await stopped.wait()
        print(f"tab_transport setup_ms={setup*1000:g} rtt_ms={rtt*1000:g} {dict(counts)}", flush=True)


home = Path(sys.argv[2]) / "server"
home.mkdir()
(home / "config.toml").write_text("""port = 0
[models]
front = 'fixture'
[toryo]
host = 'fixture-toryo'
distro = 'fixture'
user = 'fixture'
bridge = '/nonexistent'
socket = '/nonexistent'
owner_key_file = '/nonexistent'
project_workspace = 'fixture'
project_model = 'fixture'
""")
def stop_during_seed(*_):
    raise SystemExit(0)


@contextmanager
def serve(trace):
    # Do not probe the developer's GitHub account or read live usage logs.
    env = {"HOME": str(home), "PATH": str(home / "empty-bin")}
    if trace and os.getenv("FUZUKUE_SHOT_MODEL_PROFILE") == "1":
        sys.dont_write_bytecode = True
        sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "crates/fuzukue-server/tests"))
        from model_latency import install_fixtures
        install_fixtures(home, env)
    if trace and os.getenv("FUZUKUE_TRACE_MS") == "1":
        env["FUZUKUE_TRACE_MS"] = "1"
    with subprocess.Popen(
        [sys.argv[1], "serve", "--home", home], stderr=subprocess.PIPE, text=True, env=env,
    ) as service:
        diagnostics = None
        try:
            for address in service.stderr:
                if "listening on 127.0.0.1:" in address:
                    break
                print(address, end="", file=sys.stderr)
            else:
                raise RuntimeError("Server exited before listening")

            # Keep diagnostics from blocking the measured server on a full pipe.
            def drain():
                for message in service.stderr:
                    print(message, end="", file=sys.stderr)

            diagnostics = threading.Thread(target=drain)
            diagnostics.start()
            yield int(address.split(":")[-1])
        finally:
            service.terminate()
            if diagnostics is not None:
                diagnostics.join()


signal.signal(signal.SIGTERM, stop_during_seed)
# Initialize the production schema, then insert the test data offline.
# Otherwise the independent 86,400-row write contends with the live dispatcher.
with serve(trace=False):
    pass
seed(home)
with serve(trace=True) as port:
    asyncio.run(run())
