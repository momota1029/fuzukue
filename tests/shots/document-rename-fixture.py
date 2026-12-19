"""Run the production servers with deterministic faults at their fixture transports."""

import contextlib
import json
import os
from pathlib import Path
import re
import shlex
import signal
import socket
import socketserver
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread


def frame(value):
    return json.dumps(value).encode() + b"\n"


def line(process):
    result = process.stdout.readline()
    if not result:
        raise RuntimeError(f"{process.args[0]} exited during fixture startup")
    return result.decode().strip()


def stop(process):
    process.terminate()
    try:
        process.wait(timeout=3)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


class FixtureConnection(socketserver.StreamRequestHandler):
    def first_request(self, upstream, replies):
        # Both protocols negotiate before sending the request we need to inspect.
        request = self.rfile.readline()
        if request and json.loads(request)["op"] == "hello":
            upstream.sendall(request)
            self.wfile.write(replies.readline())
            request = self.rfile.readline()
        return request


class Bridge(FixtureConnection):
    def handle(self):
        with socket.socket(socket.AF_UNIX) as upstream:
            upstream.connect(self.server.upstream)
            with upstream.makefile("rwb") as stream:
                self.wfile.write(stream.readline())
                request = self.first_request(upstream, stream)
                if not request:
                    return
                value = json.loads(request)
                # The reference picker must use the same project document ID
                # as --document, not a second ID for an absolute host path.
                if value.get("call", {}).get("op") == "environment_info":
                    self.wfile.write(frame({"type": "error", "value": "Unsupported"}))
                    return
                command = value.get("command", {})
                destination = command.get("destination")
                if destination == "unavailable.md":
                    self.wfile.write(frame({"type": "error", "value": "DocumentRenameUnavailable"}))
                    return
                if destination == "renamed.md":
                    # The first request yields an uncertain location. The real
                    # service must retain its reservation and replay the exact
                    # command for the second attempt.
                    previous = self.server.rename
                    if previous is None:
                        self.server.rename = command
                        self.wfile.write(frame({"type": "error", "value": "DocumentRenameUnconfirmed"}))
                        return
                    assert previous == command, "Toryo replay changed its request or arguments"
                stream.write(request)
                stream.flush()
                self.wfile.write(stream.readline())


class ClientConnection(FixtureConnection):
    def handle(self):
        with socket.create_connection(self.server.upstream) as upstream:
            with upstream.makefile("rb") as replies:
                request = self.first_request(upstream, replies)
                if not request:
                    return
                value = json.loads(request)
                if self.server.mcp:
                    import desktop_mcp
                    reply = desktop_mcp.response(value)
                    if reply is None:
                        upstream.sendall(request)
                        self.relay(upstream, replies)
                    else:
                        self.wfile.write(frame(reply))
                    return
                assert value["op"] != "watch_thread", "Fixture does not open threads"
                upstream.sendall(request)
                if value.get("destination") != "renamed.md":
                    self.relay(upstream, replies)
                    return
                response = replies.readline()
                previous = self.server.confirmed
                if json.loads(response)["type"] == "document_renamed":
                    if previous is None:
                        # Drop a completed server response so only an
                        # exact client replay can confirm the result.
                        self.server.confirmed = value
                        return
                    assert value == previous, "Client replay changed its operation ID or arguments"
                self.wfile.write(response)

    def relay(self, upstream, replies):
        """Carry one-shot requests and the long-lived draft session alike."""

        def forward():
            with contextlib.suppress(OSError, ValueError):
                for data in iter(self.rfile.readline, b""):
                    # Read-only requests may reuse a negotiated socket.
                    if self.server.mcp:
                        import desktop_mcp
                        reply = desktop_mcp.response(json.loads(data))
                        if reply is not None:
                            self.wfile.write(frame(reply))
                            continue
                    upstream.sendall(data)
                upstream.shutdown(socket.SHUT_WR)

        Thread(target=forward, daemon=True).start()
        with contextlib.suppress(OSError):
            for data in iter(replies.readline, b""):
                self.wfile.write(data)


def external_routes(target, run_dir, root, folder_actions, stack, endpoint):
    key = run_dir / "owner-key"
    toryo = subprocess.Popen(
        [target / "toryo-server", endpoint / "toryo", "fixture",
         "--agent-owner", "--owner-key-file", key],
        stdout=subprocess.PIPE,
        env={**os.environ, "TMPDIR": str(endpoint)},
    )
    stack.callback(stop, toryo)
    toryo_socket = line(toryo)
    def register(directory, request):
        reply = subprocess.run(
            [target / "toryo", toryo_socket, key, "owner"], check=True, stdout=subprocess.PIPE,
            input=frame({"op": "register_workspace", "request": request,
                         "root": list(os.fsencode(directory)),
                         "settings": {"slots": 1, "allowed_ignored_inputs": []}}),
        )
        registered = json.loads(reply.stdout)
        if registered["type"] != "workspace":
            raise RuntimeError(f"Could not register the fixture workspace: {registered}")
        return registered["value"]["accepted"]["id"]

    routes = [("fixture-toryo", register(root, "fixture-root"))]
    if folder_actions and os.environ.get("FUZUKUE_SHOT_WORKSPACE_ENTRY") == "1":
        second = run_dir / "survey"
        (second / "Notes").mkdir(parents=True)
        (second / "Notes" / "survey.md").write_text("# Survey\n")
        subprocess.run(["git", "init", "--quiet", "--template=", second], check=True)
        routes.append(("survey", register(second, "fixture-survey")))
    # Folder creation uses the real transports without the rename faults.
    bridge_path = toryo_socket
    if not folder_actions:
        bridge_path = endpoint / "bridge"
        bridge = stack.enter_context(socketserver.ThreadingUnixStreamServer(str(bridge_path), Bridge))
        bridge.upstream = toryo_socket
        bridge.rename = None
        Thread(target=bridge.serve_forever, daemon=True).start()
    return routes, bridge_path, key


def workspace_root(port):
    with socket.create_connection(("127.0.0.1", int(port)), timeout=5) as stream:
        stream.sendall(frame({"op": "list_document_roots"}))
        with stream.makefile("rb") as replies:
            reply = json.loads(replies.readline())
        [root] = reply["roots"]
        assert root["toryo_id"] == "fixture-toryo"
        return root["root_id"]


def run(target, run_dir):
    # Keep both servers away from the account's own configuration and state.
    for name, child in (("HOME", "home"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state")):
        (run_dir / child).mkdir(exist_ok=True)
        os.environ[name] = str(run_dir / child)
    root = run_dir / "document"
    folder_actions = os.environ.get("FUZUKUE_SHOT_FOLDER_ACTIONS") == "1"
    editor = sys.argv[3:] == ["--workspace-editor"]
    workspace = editor or (folder_actions and os.environ.get("FUZUKUE_SHOT_TORYO_WORKSPACE") == "1")
    if workspace and os.environ.get("FUZUKUE_SHOT_WORKSPACE_ENTRY") == "1":
        raise ValueError("A workspace host can serve only one root")
    if not editor:
        root.mkdir()
    if folder_actions:
        fixtures = Path(__file__).resolve().parents[1] / "fixtures"
        (root / "observations.pdf").write_bytes((fixtures / "reading-companion/synthetic/note/main.pdf").read_bytes())
        if os.environ.get("FUZUKUE_SHOT_MCP") == "1":
            sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "crates/fuzukue-server/tests"))
            sys.dont_write_bytecode = True
            import desktop_mcp
            desktop_mcp.prepare(root, fixtures)
            (root / "paper.tex").write_text(r"""\documentclass{article}
\begin{document}
Here is some prose with $x+y$.
\input{chapter}
\end{document}
""")
            (root / "talk.tex").write_text(r"""\documentclass{beamer}
\begin{document}
\begin{frame}{Observation}
Light from a star.
\end{frame}
\end{document}
""")
            (root / "block.md").write_text('# Notes\n\n<fuzukue:markdown id="observation">\nStarlight.\n</fuzukue:markdown>\n')
            (root / "chapter.tex").write_text("Some text from the included chapter.\n")
            (root / "observations.study.json").write_bytes((fixtures / "reading-companion/synthetic/note/main.study.json").read_bytes())
            (root / "paper.pdf").write_bytes((root / "observations.pdf").read_bytes())
            (root / "観測.yu").write_text(r"""use std::mark::format::*
use std::mark::typeset::*
use std::mark::article::*
write_article manuscript::get()
...
\title: 観測記録
\author: Test

星の色と明るさ
""", encoding="utf-8")
            if os.environ.get("FUZUKUE_YUMARK_CANVAS"):
                (root.parent / "render-yumark").touch()
            (root / "model.rs").write_text("fn main() {}\n")
            (root / "figure.png").write_bytes((Path(__file__).resolve().parents[2] / "screenshots/sudare-chat-unit.png").read_bytes())
        drafts = root / "Notes" / "Archive" / "Drafts"
        drafts.mkdir(parents=True)
        for index in range(64):
            (drafts / f"note{index}.md").write_text(f"# Observation {index}\n")
        for hidden in (".lake", "target", "node_modules", "output"):
            (drafts.parent / hidden).mkdir()
        (drafts / "main.tex").write_text(r"\documentclass{article}\begin{document}Observations\end{document}")
        (drafts.parent / "summary.md").write_text("# Summary\n")
        (root / "Notes" / "Archive" / "existing.md").write_text("untouched")
        (root / "Notes" / "existing.md").write_text("untouched")
    if not editor:
        (root / "source.md").write_text("# Rename fixture\n\nThis text stays intact.\n")
        (root / "reference-owner.md").write_text("# Reference owner\n\nKeep the reference open.\n")
        (root / "occupied.md").write_text("# Existing file\n")
        subprocess.run(["git", "init", "--quiet", "--template=", root], check=True)

    # A short path is required by the Unix socket address used by the bridge.
    with TemporaryDirectory(prefix="fz-", dir="/tmp") as endpoint, contextlib.ExitStack() as stack:
        if workspace:
            routes = []
        else:
            routes, bridge_path, key = external_routes(target, run_dir, root, folder_actions, stack, Path(endpoint))

        home = run_dir / "state" / "rename-server"
        home.mkdir()
        models = "front = 'fixture'"
        if folder_actions:
            models = "front = 'fixture-front'\nfront_effort = 'low'\nchat_title = 'fixture-chat-title'"
        config_text = "port = 0\n"
        if not workspace:
            config_text += "default_workspace = 'fixture-toryo'\n"
        config_text += f"[models]\n{models}\n"
        if not workspace and folder_actions and os.environ.get("FUZUKUE_SHOT_MCP") == "1":
            routes.append(("fixture-environment", None))
        for host, workspace_id in routes:
            project = f"project_workspace = {json.dumps(workspace_id)}" if workspace_id else ""
            config_text += f'''
[[toryo]]
host = {json.dumps(host)}
distro = 'fixture'
user = 'fixture'
bridge = {json.dumps(str(target / "toryo-server"))}
socket = {json.dumps(str(bridge_path))}
owner_key_file = {json.dumps(str(key))}
{project}
writable = {json.dumps(folder_actions)}
project_model = 'fixture'
'''
        (home / "config.toml").write_text(config_text)
        if folder_actions:
            # Exercise the real desk MCP and Toryo bridge without starting a provider.
            desk = Path(__file__).resolve().parents[2] / "crates/fuzukue-server/tests/resident_desk.py"
            mock = home / "mock-codex"
            mock.write_text("#!/bin/sh\nexec " + shlex.join([sys.executable, str(desk), "--fixture", str(root), "--live-ui" if os.environ.get("FUZUKUE_SHOT_MCP")=="1" else "--folder"]) + "\n")
            mock.chmod(0o700)
            os.environ["FUZUKUE_SERVER_CODEX"] = str(mock)
            os.environ["FUZUKUE_SERVER_CLAUDE"] = "/bin/false"
            (home / "AGENTS.md").write_text("RESIDENT-FIXTURE\n")
        if editor:
            os.environ["FUZUKUE_SERVER_CODEX"] = os.environ["FUZUKUE_SERVER_CLAUDE"] = "/bin/false"
        args = ["serve", "--home", home]
        if workspace:
            args = ["workspace", "--home", home, "--root", root, "--name", "fixture-toryo"]
        server = subprocess.Popen([target / "fuzukue-server", *args], stderr=subprocess.PIPE)
        stack.callback(stop, server)
        startup = server.stderr.readline().decode().strip()
        address = re.fullmatch(r"fuzukue-server listening on 127\.0\.0\.1:(\d+)", startup)
        if address is None:
            raise RuntimeError(f"Could not start fuzukue-server: {startup}")

        config = run_dir / "config" / "fuzukue" / "client"
        config.mkdir(parents=True, exist_ok=True)
        root_id = workspace_root(address[1]) if workspace else routes[0][1]
        mapped_root = run_dir / "client-documents" if editor else root
        (config / "document-roots.json").write_bytes(frame([
            {"toryo_id": "fixture-toryo", "root_id": root_id, "path": str(mapped_root)},
        ]))
        mcp = folder_actions and os.environ.get("FUZUKUE_SHOT_MCP") == "1"
        if editor or (folder_actions and not mcp):
            print(f"fixture listening on 127.0.0.1:{address[1]}", flush=True)
            server.wait()
            return
        socketserver.ThreadingTCPServer.daemon_threads = True
        client = stack.enter_context(socketserver.ThreadingTCPServer(("127.0.0.1", 0), ClientConnection))
        client.upstream = ("127.0.0.1", int(address[1]))
        client.mcp = mcp
        client.confirmed = None
        print(f"fixture listening on 127.0.0.1:{client.server_address[1]}", flush=True)
        client.serve_forever()


def terminate(*_):
    raise SystemExit(0)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, terminate)
    run(Path(sys.argv[1]), Path(sys.argv[2]))
