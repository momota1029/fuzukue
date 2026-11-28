#!/usr/bin/python3
"""Exercise stream-json approval replies while other requests are outstanding."""

import json
import sys
from pathlib import Path

settings = json.loads(sys.argv[sys.argv.index("--settings") + 1])
assert settings["sandbox"]["enabled"] is False
assert {"Read", "Write", "Bash"} <= set(settings["permissions"]["ask"])
assert sys.argv[sys.argv.index("--permission-prompt-tool") + 1] == "stdio"
cases = json.loads(Path(__file__).with_name("approval-matrix.json").read_text())
worker = "--no-session-persistence" in sys.argv


def send(**frame):
    print(json.dumps(frame), flush=True)


def request(id, tool, **input):
    send(type="control_request", request_id=id, request={
        "subtype": "can_use_tool", "tool_name": tool, "tool_use_id": id, "input": input,
    })


json.loads(sys.stdin.readline())
for index, command in enumerate(cases["protected"]):
    request(f"protected-{index}", "Bash", command=command)
local = {f"local-{index}": {"command": command} for index, command in enumerate(cases["local"])}
local["write"] = {"file_path": str(Path.cwd().parent / "outside.txt"), "content": "fixture"}
for id, input in local.items():
    request(id, "Write" if id == "write" else "Bash", **input)

for _ in range(len(local)):
    response = json.loads(sys.stdin.readline())["response"]
    assert response["response"] == {
        "behavior": "allow", "updatedInput": local.pop(response["request_id"]),
    }, response

send(type="assistant", message={"content": [{"type": "text", "text": "Matrix local requests accepted."}]})
protected = {f"protected-{index}" for index in range(len(cases["protected"]))}
while protected:
    response = json.loads(sys.stdin.readline())["response"]
    protected.remove(response["request_id"])
    assert response["response"]["behavior"] == "deny", response
send(type="result", result="Matrix complete.")
if not worker:
    sys.stdin.readline()
