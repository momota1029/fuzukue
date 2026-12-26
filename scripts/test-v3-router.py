#!/usr/bin/env python3
"""Exercise OpenRouter settings with temporary v3 servers and a dummy environment key.

Run python3 -B scripts/test-v3-router.py /path/to/fuzukue-v3-server.
No authorized network operation, OS credential access, or inference is needed.
"""

import argparse
import json
import os
import runpy
import subprocess
import tempfile
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
v3 = runpy.run_path(str(HERE / "test-v3.py"))
tls = runpy.run_path(str(HERE / "test-v3-tls.py"))
ENV_KEY = "sk-or-v1-" + "0" * 64
OTHER_KEY = "sk-or-v1-" + "1" * 64
DIALOGUE = ":dialogue"
POLICY = dict(monthly=12.5, chat=0.75, free_only=True)


def no_secret(data):
    if any(key.encode() in data for key in (ENV_KEY, OTHER_KEY)):
        raise AssertionError("OpenRouter credential disclosed") from None


def router(call, key, kind="status", *, file=DIALOGUE, revision="", denied=False, **fields):
    expect = "error" if denied else "router"
    reply = call("router", expect, file=file, key=key, revision=revision,
                 action=dict(kind=kind, **fields))
    no_secret(json.dumps(reply).encode())
    assert reply["result"] == expect, kind
    if denied:
        assert reply["message"] and "state" not in reply
    else:
        return reply["state"]


def restricted(call, key):
    state = router(call, key)
    assert not state["can_manage"] and not state["source"] and state["account"] is None
    for kind, fields in [("policy", POLICY), ("save", dict(secret=OTHER_KEY)),
                         ("delete", {}), ("test", {})]:
        router(call, key, kind, revision=state["revision"], denied=True, **fields)


def desktop(server, work):
    root, home = work / "documents", work / "state"
    root.mkdir()
    keys = {}
    with (v3["server"](server, root, home, desktop=keys, agents=True) as addr,
          v3["client"](addr) as first, v3["client"](addr) as second):
        key = next(iter(keys.values()))
        initial = router(first, key)
        assert initial["can_manage"] and initial["source"] == "environment"
        assert initial["account"] is None and initial["chat"] is None
        base = initial["revision"]
        assert base and router(second, key)["revision"] == base
        restricted(second, "")
        # A configured environment key is read-only, even for the owning desktop.
        router(first, key, "save", revision=base, secret=OTHER_KEY, denied=True)
        router(first, key, "delete", revision=base, denied=True)
        for file in ("../not-a-chat", ":dialogue:" + "a" * 32):
            router(first, key, "policy", file=file, revision=base, denied=True, **POLICY)
        for field in ("monthly", "chat"):
            router(first, key, "policy", revision=base, denied=True, **(POLICY | {field: -1}))
        assert router(second, key)["revision"] == base

        updated = router(first, key, "policy", revision=base, **POLICY)
        assert updated["revision"] != base
        assert all(updated[k] == v for k, v in POLICY.items())
        router(second, key, "policy", revision=base, denied=True,
               monthly=20, chat=None, free_only=False)
        router(second, key, "save", revision=base, secret=OTHER_KEY, denied=True)
        assert router(second, key)["revision"] == updated["revision"]
        other = second("create_thread", "thread")["thread"]["key"]
        sibling = router(second, key, file=other)
        assert sibling["chat"] is None and sibling["monthly"] == POLICY["monthly"]
        assert sibling["free_only"] and router(second, key, file="")["chat"] is None

    keys.clear()
    with (v3["server"](server, root, home, desktop=keys, agents=True) as addr,
          v3["client"](addr) as call):
        key = next(iter(keys.values()))
        restored = router(call, key)
        assert all(restored[k] == v for k, v in POLICY.items())
        assert router(call, key, file=other)["chat"] is None
        global_state = router(call, key, file="")
        router(call, key, "policy", file="", revision=global_state["revision"],
               monthly=8.0, chat=None, free_only=False)
        state = router(call, key)
        assert state["monthly"] == 8.0 and not state["free_only"]
        assert state["chat"] == POLICY["chat"]


def shared(server, work):
    root = work / "loopback"
    root.mkdir()
    # Being able to run code on a loopback server is not a management grant.
    with (v3["server"](server, root, work / "private", development=True, agents=True) as addr,
          v3["client"](addr) as call):
        restricted(call, "")

    pair = work / "test identities"
    subprocess.run(["bash", HERE / "v3-identity.sh", pair], check=True,
                   timeout=15, capture_output=True)
    for flags in ((), ("--manage-workspaces",), ("--development",),
                  ("--manage-workspaces", "--development")):
        with tls["listen"](server, work, pair / "server", *flags) as addr:
            def call(op, _expect, **args):
                return tls["rpc"](addr, pair / "client", True, op=op, **args)

            if len(flags) < 2:
                restricted(call, "")
            else:
                state = router(call, "")
                assert state["shared"] and state["can_manage"]
                assert state["source"] == "environment"
                result = router(call, "", "policy", revision=state["revision"], **POLICY)
                assert all(result[k] == v for k, v in POLICY.items())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    server = parser.parse_args().server.resolve()
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        env = dict(PATH=os.environ["PATH"], HOME=tmp, USERPROFILE=tmp,
                   OPENROUTER_API_KEY=ENV_KEY, FUZUKUE_SERVER_CODEX=str(work / "missing"),
                   HTTPS_PROXY="http://127.0.0.1:1")
        # Both fixtures inherit stderr. Check server diagnostics alongside
        # persisted data and do not repeat sensitive RPC results on failure.
        with patch.dict(os.environ, env, clear=True), (work / "stderr").open("wb") as log:
            original = os.dup(2)
            try:
                os.dup2(log.fileno(), 2)
                for exercise in (desktop, shared):
                    folder = work / exercise.__name__
                    folder.mkdir()
                    exercise(server, folder)
            except AssertionError as exc:
                no_secret(str(exc).encode())
                raise
            finally:
                os.dup2(original, 2)
                os.close(original)
        for path in work.rglob("*"):
            if path.is_file():
                no_secret(path.read_bytes())
    print("v3 OpenRouter: permissions, policy isolation, conflicts, restart and redaction passed")


if __name__ == "__main__":
    main()
