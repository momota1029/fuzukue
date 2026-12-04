"""Run one read-only Toryo job against real Codex and a local dummy MCP server."""

import ctypes
import hashlib
import json
import os
from pathlib import Path
import secrets
import select
import signal
import socket
import subprocess
import sys
import tempfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread


def protect_credentials():
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(4, 0, 0, 0, 0) != 0:  # Linux PR_SET_DUMPABLE
        errno = ctypes.get_errno()
        raise OSError(errno, os.strerror(errno))


def stop_on_term(_signal, _frame):
    raise SystemExit(143)


def run(root, bins, model):
    repo = root / "repo"
    repo.mkdir()
    subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
    subprocess.run(
        ["git", "-c", "user.name=Toryo Smoke", "-c", "user.email=smoke@example.invalid",
         "commit", "--allow-empty", "-qm", "Initial empty commit"],
        cwd=repo, check=True,
    )
    marker = "skill-" + secrets.token_hex(8)
    reply = "mcp-" + secrets.token_hex(8)
    bearer = secrets.token_hex(16)
    calls = []
    skill_file = root / "SKILL.md"
    skill_file.write_text(
        "# Toryo smoke skill\n\n"
        f"Call the fuzukue MCP tool smoke_echo with marker {marker}. "
        "Reply with the marker and the tool's response on separate lines.\n",
        encoding="utf-8",
    )
    digest = hashlib.sha256(skill_file.read_bytes()).hexdigest()

    class DummyMcp(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_GET(self):
            self.send_error(405)

        def do_POST(self):
            if self.path != "/mcp" or self.headers.get("Authorization") != f"Bearer {bearer}":
                self.send_error(403)
                return
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            method = request["method"]
            params = request.get("params", {})
            if "id" not in request:
                self.send_response(202)
                self.end_headers()
                return
            response = {"jsonrpc": "2.0", "id": request["id"]}
            if method == "initialize":
                response["result"] = {
                    "protocolVersion": params["protocolVersion"],
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "toryo-smoke", "version": "1"},
                }
            elif method == "tools/list":
                response["result"] = {"tools": [{
                    "name": "smoke_echo",
                    "description": "Return a harmless test value for the supplied marker.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {"marker": {"type": "string"}},
                        "required": ["marker"],
                    },
                    "annotations": {"readOnlyHint": True},
                }]}
            elif method == "tools/call" and params.get("name") == "smoke_echo":
                calls.append(params["arguments"]["marker"])
                response["result"] = {"content": [{"type": "text", "text": reply}]}
            else:
                response["error"] = {"code": -32601, "message": "Method not found"}
            body = json.dumps(response).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with ThreadingHTTPServer(("127.0.0.1", 0), DummyMcp) as mcp:
        thread = Thread(target=mcp.serve_forever)
        thread.start()
        try:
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

                    return verify(toryo, mcp.server_port, repo, model, skill_file,
                                  digest, bearer, calls, marker, reply)
                finally:
                    if server.poll() is None:
                        server.terminate()
                    try:
                        server.wait(timeout=15)
                    except subprocess.TimeoutExpired:
                        server.kill()
                        server.wait()
        finally:
            mcp.shutdown()
            thread.join()


def verify(toryo, port, repo, model, skill_file, digest, bearer, calls, marker, reply):
    workspace = toryo("owner", "register_workspace", request="register",
                      root=list(os.fsencode(repo)),
                      settings={"slots": 1, "allowed_ignored_inputs": []})["accepted"]["id"]
    toryo("owner", "open_workspace", request="open", workspace=workspace)
    snapshot = toryo("owner", "observe_workspace", workspace=workspace)["id"]
    job = toryo("agent", "submit_with_skills", request="smoke",
                input={"workspace": workspace, "snapshot": snapshot, "adapter": "codex",
                       "model": model, "instruction": "Follow the selected Toryo job skill.",
                       "mcp_tools": ["smoke_echo"], "mcp_auto_approve": ["smoke_echo"],
                       "permissions": {"mode": "ReadOnly"}},
                skills={"skills": [{
                    "extension_id": "toryo-smoke", "distribution_version": "1",
                    "distribution_digest": digest, "element_id": "smoke",
                    "content": skill_file.read_text(encoding="utf-8"), "content_sha256": digest,
                }]},
                connection={"url": f"http://127.0.0.1:{port}/mcp", "bearer": bearer}
                )["accepted"]["id"]
    print(f"Accepted Toryo job {job}", flush=True)
    result = toryo("agent", "result", job=job)
    if result["job"]["end"] != {"Exit": 0}:
        reasons = [command["reason"] for command in result["commands"]]
        raise RuntimeError(f"Codex job {job} ended with {result['job']['end']}: {reasons}")
    answers = []
    cursor = None
    while (progress := toryo("agent", "events", job=job, after=cursor)) is not None:
        cursor = progress["cursor"]
        event = progress["event"]
        if event["type"] == "native" and event["method"] == "item/completed":
            item = event["details"]["item"]
            if item["type"] == "agentMessage":
                answers.append(item["text"])
    if calls != [marker] or not any(marker in text and reply in text for text in answers):
        raise RuntimeError(f"Missing skill/MCP proof for {job} (MCP calls: {len(calls)})")
    print(f"Codex result for {job}: {marker} {reply}")


if __name__ == "__main__":
    if len(sys.argv) != 4:
        raise SystemExit("usage: toryo-skill-mcp-smoke.py <scratch-parent> <bin-directory> <model>")
    protect_credentials()
    signal.signal(signal.SIGTERM, stop_on_term)
    with tempfile.TemporaryDirectory(prefix="run-", dir=sys.argv[1]) as directory:
        os.environ["TMPDIR"] = directory
        run(Path(directory), Path(sys.argv[2]).resolve(), sys.argv[3])
