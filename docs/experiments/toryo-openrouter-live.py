#!/usr/bin/env python3
"""Interactive, bounded OpenRouter experiment. No third-party packages."""
import argparse
import getpass
import hmac
import http.client
import http.server
import json
import math
import pathlib
import re
import secrets
import sys
import tempfile
import threading

HOST = "openrouter.ai"
PATH = "/api/v1/chat/completions"
CAPS = (256, 1024, 256, 256)
MAX_REQUESTS = 4
PROMPTS = (
    "「こんにちは」とだけ返してください。",
    "架空の港町の一日を、登場人物と情景を含め、日本語で長めの物語にしてください。実在の人物や場所は使わないでください。",
    "fixed_greeting ツールを一度呼び、その結果を使って短く挨拶してください。",
)
TOOL = {"type": "function", "function": {
    "name": "fixed_greeting", "description": "Return a fixed harmless greeting.",
    "parameters": {"type": "object", "properties": {}, "additionalProperties": False}}}


def usage_only(value):
    """Keep only numeric usage fields; no upstream text or headers are persisted."""
    if not isinstance(value, dict):
        return {}
    return {k: v for k, v in value.items()
            if k in ("prompt_tokens", "completion_tokens", "total_tokens", "cost")
            and type(v) in (int, float) and math.isfinite(v) and v >= 0}


class Relay(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, key, model, connection_factory=None):
        super().__init__(("127.0.0.1", 0), Handler)
        self.key = key
        self.model = model
        self.token = secrets.token_urlsafe(32)
        self.connection_factory = connection_factory or (
            lambda: http.client.HTTPSConnection(HOST, 443, timeout=60))
        self.lock = threading.Lock()
        self.calls = 0
        self.tool_call = None

    def payload(self, step):
        body = {"model": self.model, "max_tokens": CAPS[step], "usage": {"include": True}}
        if step < 2:
            body["messages"] = [{"role": "user", "content": PROMPTS[step]}]
            if step == 1:
                body.update(stream=True, stream_options={"include_usage": True})
        else:
            body["tools"] = [TOOL]
            body["messages"] = [{"role": "user", "content": PROMPTS[2]}]
            if step == 2:
                body["tool_choice"] = {"type": "function", "function": {"name": "fixed_greeting"}}
            else:
                body["messages"] += [
                    {"role": "assistant", "content": None, "tool_calls": [self.tool_call]},
                    {"role": "tool", "tool_call_id": self.tool_call["id"], "content": "こんにちは。"},
                ]
                body["tool_choice"] = "none"
        return body

    def perform(self):
        with self.lock:
            if self.calls >= MAX_REQUESTS:
                return 429, {"error": "request limit reached"}
            step = self.calls
            if step == 3 and self.tool_call is None:
                return 409, {"error": "tool call unavailable"}
            self.calls += 1
            body = self.payload(step)
            # The cap and request count are enforced here, independent of the client.
            if body["max_tokens"] != CAPS[step] or sum(CAPS[:self.calls]) > sum(CAPS):
                return 429, {"error": "token limit reached"}
            conn = None
            try:
                conn = self.connection_factory()
                conn.request("POST", PATH, json.dumps(body, ensure_ascii=False).encode(),
                             {"Authorization": "Bearer " + self.key,
                              "Content-Type": "application/json"})
                response = conn.getresponse()
                status = response.status
                # HTTP errors and redirects are never followed or exposed.
                if status != 200:
                    return 502, {"error": "upstream rejected request", "upstream_status": status}
                result = {"step": step + 1, "usage": {}}
                if step == 1:
                    count = 0
                    for line in response:
                        if len(line) > 1048576:
                            raise ValueError("oversized event")
                        if line.startswith(b"data:"):
                            data = line[5:].strip()
                            if data and data != b"[DONE]":
                                event = json.loads(data)
                                count += 1
                                if isinstance(event, dict) and event.get("usage"):
                                    result["usage"] = usage_only(event["usage"])
                    result["stream_events"] = count
                else:
                    raw = response.read(4 * 1024 * 1024 + 1)
                    if len(raw) > 4 * 1024 * 1024:
                        raise ValueError("oversized response")
                    data = json.loads(raw)
                    result["usage"] = usage_only(data.get("usage"))
                    if step == 2:
                        calls = data["choices"][0]["message"].get("tool_calls", [])
                        call = calls[0] if len(calls) == 1 else {}
                        function = call.get("function", {})
                        call_id = call.get("id", "")
                        args = function.get("arguments", "")
                        if (call.get("type") == "function"
                                and function.get("name") == "fixed_greeting"
                                and isinstance(call_id, str)
                                and re.fullmatch(r"[A-Za-z0-9_-]{1,128}", call_id)
                                and self.key not in call_id
                                and isinstance(args, str)
                                and json.loads(args) == {}):
                            self.tool_call = {"id": call_id, "type": "function",
                                              "function": {"name": "fixed_greeting", "arguments": "{}"}}
                        result["tool_call_accepted"] = self.tool_call is not None
                return 200, result
            except Exception:
                return 502, {"error": "upstream connection or response failed"}
            finally:
                if conn:
                    conn.close()


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        auth = self.headers.get("Authorization", "")
        if not hmac.compare_digest(auth, "Bearer " + self.server.token):
            status, data = 401, {"error": "unauthorized"}
        elif self.path != "/run" or self.headers.get("Content-Length") != "0":
            status, data = 400, {"error": "invalid request"}
        else:
            status, data = self.server.perform()
        encoded = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(encoded)))
        self.end_headers()
        self.wfile.write(encoded)


def request_relay(relay, token):
    conn = http.client.HTTPConnection("127.0.0.1", relay.server_port, timeout=90)
    try:
        conn.request("POST", "/run", body=b"", headers={"Authorization": "Bearer " + token})
        response = conn.getresponse()
        return response.status, json.loads(response.read())
    finally:
        conn.close()


def start(relay):
    thread = threading.Thread(target=relay.serve_forever, daemon=True)
    thread.start()
    return thread


def stop(relay, thread):
    relay.shutdown()
    relay.server_close()
    thread.join()


def self_test():
    key = "mock-secret-never-log-123456"
    class FakeResponse:
        status = 200
        def __init__(self, body):
            self.body = body
        def read(self, limit):
            return self.body[:limit]
        def __iter__(self):
            return iter(self.body.splitlines(keepends=True))
    class FakeConnection:
        def request(self, method, path, body, headers):
            assert method == "POST" and path == PATH
            assert headers["Authorization"] == "Bearer " + key
            self.body = json.loads(body)
        def getresponse(self):
            if self.body.get("stream"):
                return FakeResponse(('data: ' + json.dumps({"choices": [{"delta": {"content": key}}],
                    "usage": {"total_tokens": 3, "cost": 0.001}}) + '\n\ndata: [DONE]\n\n').encode())
            call = {"id": "call_1", "type": "function",
                    "function": {"name": "fixed_greeting", "arguments": "{}"}}
            return FakeResponse(json.dumps({"choices": [{"message": {"content": key,
                "tool_calls": [call]}}], "usage": {"total_tokens": 3, "other": key}}).encode())
        def close(self):
            pass
    relay = Relay(key, "test/model", FakeConnection)
    thread = start(relay)
    try:
        assert request_relay(relay, "wrong")[0] == 401
        assert relay.calls == 0
        output = [request_relay(relay, relay.token) for _ in range(4)]
        assert all(status == 200 for status, _ in output)
        assert output[1][1]["stream_events"] == 1
        assert output[2][1]["tool_call_accepted"]
        assert request_relay(relay, relay.token)[0] == 429
        assert relay.calls == MAX_REQUESTS
        assert key not in json.dumps(output)
        original_payload = relay.payload
        relay.calls = 0
        relay.payload = lambda step: {**original_payload(step), "max_tokens": CAPS[step] + 1}
        assert request_relay(relay, relay.token)[0] == 429
        relay.payload = original_payload
        class ErrorConnection(FakeConnection):
            def getresponse(self):
                response = FakeResponse(key.encode())
                response.status = 302
                return response
        relay.connection_factory = ErrorConnection
        relay.calls = 0
        assert key not in json.dumps(request_relay(relay, relay.token))
    finally:
        stop(relay, thread)
    print("Self-test passed: redaction, authentication, streaming, tool loop, and limits.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", help="OpenRouter model ID")
    parser.add_argument("--output-dir", help="new directory for results")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return
    if not args.model or not re.fullmatch(r"[A-Za-z0-9._:/-]{1,160}", args.model):
        parser.error("--model must be an OpenRouter model ID")
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        raise SystemExit("An interactive terminal is required.")
    print("Destination: https://openrouter.ai" + PATH)
    print("Model:", args.model)
    print("Prompts:")
    for prompt in PROMPTS:
        print(" -", prompt)
    print("Tool: fixed_greeting (no arguments), returns こんにちは。; tool result is sent back.")
    print("Limits: 4 upstream requests; output token caps 256, 1024, 256, 256 (total 1792).")
    print("The second request streams. Input tokens and provider pricing also affect cost.")
    if input("Type YES to proceed: ") != "YES":
        raise SystemExit("Cancelled.")
    key = getpass.getpass("OpenRouter API key: ")
    if len(key) < 16 or not all(33 <= ord(c) <= 126 for c in key):
        raise SystemExit("Invalid key format.")
    # Ensure arbitrary user-provided fields cannot reproduce the key in outputs.
    if key in args.model or (args.output_dir and key in args.output_dir):
        raise SystemExit("Model and output directory must not contain the key.")
    if args.output_dir:
        output = pathlib.Path(args.output_dir)
        output.mkdir(mode=0o700, parents=False, exist_ok=False)
    else:
        output = pathlib.Path(tempfile.mkdtemp(prefix="toryo-openrouter-"))
    relay = Relay(key, args.model)
    del key
    thread = start(relay)
    results = []
    try:
        for _ in range(MAX_REQUESTS):
            status, result = request_relay(relay, relay.token)
            results.append({"status": status, **result})
            if status != 200 or result.get("tool_call_accepted") is False:
                break
    finally:
        stop(relay, thread)
    report = {"model": args.model, "destination": "https://" + HOST + PATH,
              "output_token_caps": CAPS, "requests": results,
              "cli_tests": "omitted: safe tool execution restrictions not established"}
    # The report contains only fixed strings, validated model and numeric metadata.
    text = json.dumps(report, ensure_ascii=False, indent=2)
    text = text.replace(relay.key, "[REDACTED]")
    (output / "results.json").write_text(text + "\n", encoding="utf-8")
    summary = "# OpenRouter experiment\n\n```json\n" + text + "\n```\n"
    (output / "results.md").write_text(summary, encoding="utf-8")
    print("Results:", str(output).replace(relay.key, "[REDACTED]"))
    if len(results) != 4 or any(r["status"] != 200 for r in results):
        raise SystemExit("Experiment incomplete; see results.")


if __name__ == "__main__":
    try:
        main()
    except (KeyboardInterrupt, EOFError):
        raise SystemExit("Cancelled.")
    except Exception:
        # Never display exception text, which may contain credentials.
        raise SystemExit("Experiment failed; no exception details are displayed.")
