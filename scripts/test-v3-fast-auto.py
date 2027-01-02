"""Opt-in speed policy and live changes. Loopback only, synthetic inputs and no account."""
import json
import os
import runpy
import shutil
import sys
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Event, Thread
from unittest.mock import patch

HERE = Path(__file__).parent
v3 = runpy.run_path(str(HERE / "test-v3.py"))
models = runpy.run_path(str(HERE / "test-v3-models.py"))
settings = models["settings"]
D = ":dialogue"
BINARY = Path(sys.argv[1]).resolve(strict=True)


def enable(address, fast=True, mode="auto"):
    base = settings(address, op="model_preferences")["revision"]
    # Use a CLI catalog entry with live service-tier switching support.
    saved = settings(address, op="set_model_preferences", base=base, fast_mode=mode,
             models=dict(default="gpt-6.3-astra", effort="xhigh", fast=fast, rules=[]))
    assert saved["fast_mode"] == mode
    if base != saved["revision"]:
        settings(address, "conflict", op="set_model_preferences", base=base,
                 fast_mode="on", models=saved["models"])


def ordinary():
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp).resolve()
        (d / "documents").mkdir()
        (d / "state").mkdir()
        log = d / "tiers"
        cli = d / "cli"
        cli.write_text('''#!/usr/bin/env python3
import json, sys
from pathlib import Path
if sys.argv[1:] == ["exec","--help"]:
    print("--sandbox <MODE>")
    sys.exit()
args = sys.argv
pkt = json.loads(sys.stdin.read().splitlines()[-1])
stage = pkt["stage"]["phase"]
msg = pkt["input"]["message"]
tiers = [a.split("=")[1] for a in args if a.startswith("service_tier=")]
assert len(tiers)==1, tiers
assert 'model_reasoning_effort="xhigh"' in args
assert "/fast" not in str(pkt["input"].get("history", []))
with Path(__file__).with_name("tiers").open("a") as f:
    print(stage, json.loads(tiers[0]), file=f)
if stage == "dispatch":
    task = json.loads(msg)["request"]["message"]
    print(json.dumps({"reply":"", "tasks":[{"task":task,"choice":0,"paths":[]}]}))
elif stage == "respond":
    print(json.dumps({"reply":"OK"}))
elif stage == "plan":
    print(json.dumps({"reply":"OK", "tasks":["調査1", "調査2"] if msg=="一括変換" else []}))
elif stage == "worker":
    print(json.dumps({"report":"OK"}))
elif stage == "synthesize":
    print(json.dumps({"reply":"OK", "edits":[]}))
else:
    raise ValueError(stage)
''')
        cli.chmod(0o700)
        count = 0

        def ask(message, expected="", file=D, **extra):
            nonlocal count
            count += 1
            id_ = str(count)
            log.write_text("")
            call("ask", "accepted", file=file, id=id_, message=message, **extra)
            t = v3["until_complete"](call, id_, file)["chat"][-1]
            assert t["phase"] == "done", t
            assert log.read_text().splitlines() == expected.splitlines(), (message, log.read_text(), expected)
            if expected:
                assert t.get("fast", False) == expected.endswith(" fast"), t
                assert t.get("effort") == "xhigh", t
            return t

        with models["server"](BINARY, d, cli) as address, v3["client"](address) as call:
            enable(address)
            assert "自動" in ask("/fast")["reply"]
            ask("進捗は？", "plan fast")
            ask("この定理を証明して", "plan default")
            ask("50万行を短く要約", "plan default")
            ask("１，０００行を短く", "plan default")
            ask("3行で短く", "plan fast")
            t = ask("一括変換", "plan default\nworker default\nworker default\nsynthesize default")
            assert all(not w.get("fast") for w in t["tasks"])
            agent = dict(front="front", front_fast=True, front_effort="xhigh",
                         model="worker", fast=True, effort="xhigh")
            t = ask("実装して", "dispatch fast\nrespond default\nrespond default", agents=agent)
            assert not t["tasks"][0].get("fast")
            t = ask("誤字を直して", "dispatch fast\nrespond fast\nrespond default", agents=agent)
            assert t["tasks"][0]["fast"]
            ask("誤字を直して", "dispatch default\nrespond fast\nrespond default",
                agents=dict(agent, front_fast=False))
            ask("誤字を直して", "dispatch fast\nrespond default\nrespond default",
                agents=dict(agent, fast=False))
            ask("誤字を直して", "dispatch default\nrespond default\nrespond default",
                agents=dict(agent, front_fast=False, fast=False))
            ask("/fast off")
            ask("今の進捗は？", "plan default")
            other = call("create_thread", "thread")["thread"]["key"]
            ask("今の進捗は？", "plan fast", file=other)
            ask("次の一回だけ Fast")
        with models["server"](BINARY, d, cli) as address, v3["client"](address) as call:
            assert settings(address, op="model_preferences")["fast_mode"] == "auto"
            assert "次の依頼だけ" in ask("/fast status")["reply"]
            ask("全件を調査", "plan fast")
            ask("今の進捗は？", "plan default")
            ask("ここから Fast")
            ask("実装して", "plan fast")
            ask("/fast auto")
            ask("実装して", "plan default")
            enable(address, mode="on")
            ask("実装して", "plan default")  # thread overrides the server
            ask("/fast default")
            ask("実装して", "plan fast")
            enable(address, mode="off")
            ask("進捗は？", "plan default")
            enable(address, False)
            ask("/fast on")
            ask("進捗は？", "plan default")
        print(f"OK: {count} server turns including restart, role and thread isolation")


class Api(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == "/v1/responses", self.path
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        outputs = [item["output"] for item in body.get("input", []) if item.get("type") in ("function_call_output", "custom_tool_call_output")]
        if outputs:
            self.server.outputs.append(str(outputs[-1]))
        self.server.leaked |= any(x in str(body["input"]) for x in ("ここから Fast", "通常に戻して"))
        i = len(self.server.tiers)
        assert len(outputs) == i - self.server.start_index, (i, outputs)
        self.server.advertised.append("fuzukue_phase" in str(body.get("tools", [])) or "Set the next work phase" in str(body))
        self.server.tiers.append(body.get("service_tier", "default"))
        print("loopback", i, self.server.tiers[-1], flush=True)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if i in self.server.gates:
            assert self.server.gates[i].wait(15)
        action = self.server.actions[i - self.server.start_index]
        if action:
            item = {"type":"function_call", "call_id":f"call_{i}", "id":f"fc_{i}"}
            if action in ("light", "work"):
                args = json.dumps({"phase": action})
                if "--nested" in sys.argv:
                    item.update(type="custom_tool_call", namespace="functions", name="exec",
                                input="text(await tools.fuzukue_phase(" + args + "));")
                else:
                    item.update(name="fuzukue_phase", arguments=args)
            else:
                args = {"text":"対象の確認が終わったよ。"} if action == "workspace_progress" else {}
                item.update(namespace="mcp__fuzukue", name=action, arguments=json.dumps(args))
        else:
            item = {"type":"message","role":"assistant","id":"answer",
                    "content":[{"type":"output_text","text":json.dumps({"reply":"OK","edits":[]})}]}
        usage = {}
        usage["input_tokens"] = 12
        usage["output_tokens"] = 1
        usage["total_tokens"] = sum(usage.values())
        for event in [
            {"type":"response.created","response":{"id":f"response_{i}"}},
            {"type":"response.output_item.done","item":item},
            {"type":"response.completed","response":{"id":f"response_{i}",
                "usage":usage}},
        ]:
            self.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())


def live():
    assert shutil.which("codex")
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Api) as api:
        d = Path(tmp).resolve()
        (d / "docs").mkdir()
        (d / "state").mkdir()
        api.tiers = []
        api.outputs = []
        api.advertised = []
        api.leaked = False
        api.start_index = 0
        api.actions = ["workspace_list", "workspace_list", None]
        api.gates = {0: Event(), 1: Event()}
        Thread(target=api.serve_forever, daemon=True).start()
        env = runpy.run_path(str(HERE / "test-v3-codex-mcp.py"))["fixture"](d, api)
        Path(env["CODEX_HOME"], "config.toml").write_text('service_tier="fast"\n')
        keys = {}
        with patch.dict(os.environ, env, clear=True), v3["server"](
            BINARY, d / "docs", d / "state", desktop=keys, agents=True
        ) as addr, v3["client"](addr) as call:
            enable(addr)
            key = next(iter(keys.values()))
            (d / "lab").mkdir()
            runpy.run_path(str(HERE / "test-v3-project.py"))["register"](addr, keys, "lab", d / "lab")
            scope = dict(file=D, permission="allow_all", desktop=dict(key=key, peers=[]),
                         commands=dict(workspaces=[]))
            call("ask","accepted", id="live", message="実装して", **scope)
            for i, message in enumerate(["ここから Fast", "通常に戻して"]):
                for _ in range(170):
                    turn = call("sync","snapshot",file=D)["chat"][-1]
                    assert turn["phase"] != "failed", turn
                    if turn.get("steerable") and len(api.tiers)>i:
                        break
                    time.sleep(.05)
                else:
                    raise AssertionError(turn)
                try:
                    args = dict(file=D, id="live", app_id="", key=key, note_id=str(i), message=message)
                    call("steer","accepted",**args)
                    call("steer","accepted",**args)
                finally:
                    api.gates[i].set()
            turn = v3["until_complete"](call, "live", D)["chat"][-1]
            assert turn["phase"] == "done" and len(turn["supplements"]) == 2, turn
            assert api.tiers == ["default", "priority", "default"], (api.tiers, turn)
            assert all("items" in v for v in api.outputs), api.outputs

            def check(name, message, actions, expected, advertised=True):
                api.start_index = len(api.tiers)
                api.actions = [*actions, None]
                api.outputs.clear()
                call("ask", "accepted", id=name, message=message, **scope)
                turn = v3["until_complete"](call, name, D)["chat"][-1]
                assert turn["phase"] == "done", turn
                print(name, " -> ".join(api.tiers[api.start_index:]), flush=True)
                for action, result in zip(actions, api.outputs, strict=True):
                    if action == "workspace_list":
                        assert "items" in result, result
                    if action == "workspace_progress":
                        assert '"sent":true' in result, result
                assert api.advertised[api.start_index:] == [advertised] * len(expected), api.advertised
                assert api.tiers[api.start_index:] == expected, (api.tiers, turn)
                assert bool(turn.get("fast")) == (expected[-1] == "priority"), turn
                assert turn.get("effort") == "xhigh", turn
                return turn

            fast, normal = "priority", "default"
            turn = check("auto", "進捗は？", ["workspace_list"], [fast, normal])
            assert "通常" in str(turn.get("progress")), turn
            check("phases", "50万行を短く要約", ["light", "work", "light", "workspace_list"],
                  [normal, fast, normal, fast, normal])
            assert all("Phase accepted" in v for v in api.outputs[:3]), api.outputs
            check("back", "いまの状況は？", ["workspace_list", "workspace_progress"], [fast, normal, fast])
            check("heavy", "実装して", ["workspace_progress", "light", "light"], [normal, normal, fast, fast])
            check("reset", "検証して", ["work"], [normal, normal])
            for mode, tier, hint in [("off", normal, "light"), ("on", fast, "work")]:
                call("ask", "accepted", id="set"+mode, message="/fast "+mode, **scope)
                check("fixed"+mode, "検証を続けて", [hint, "workspace_list"], [tier]*3)
                assert "overridden" in api.outputs[0], api.outputs
            enable(addr, False)
            check("disabled", "進捗は？", ["workspace_list"], [normal, normal], False)
            assert not api.leaked, "Manual speed instructions leaked into model context"
        api.shutdown()
        print("OK: live CLI manual and automatic changes on loopback")


if __name__ == "__main__":
    if "--live" in sys.argv:
        live()
    else:
        ordinary()
