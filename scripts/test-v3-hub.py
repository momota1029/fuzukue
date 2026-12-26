"""Exercise the private supervisor with real temporary Git repos and a fake CLI."""
from contextlib import contextmanager
from pathlib import Path
import runpy
import sys
import tempfile

team = runpy.run_path(str(Path(__file__).with_name("test-v3-team.py")))
office, agents, v3 = (team[k] for k in ("office", "agents", "v3"))
task, expect = team["task"], team["expect"]


def fixture(cli):
    team["model"](cli)
    # Use the same survey, dispatch, consultation and response contracts.
    cli.write_text(cli.read_text().replace(
        'if "choose" in goal', '''if "handover" in goal and arg("--model") == "small":
            assert "processor（失敗）" in str(request["history"])
        if "choose" in goal''').replace(
        '    p = Path("answer.py")', '''    import time
    f = Path(".git/fuzukue-team.json")
    assert f.is_file()
    if arg("--model") == "processor":
        if "Previous worker action results" not in msg["message"]:
            Path(arg("--output-last-message")).write_text(json.dumps({"relay":"worker online"}))
            sys.exit()
        for _ in range(400):
            try:
                if "received" in f.read_text():
                    sys.exit(1)
            except ValueError:
                pass
            time.sleep(.05)
        raise AssertionError("No reply")
    assert "processor（失敗）" in json.loads(msg["message"].splitlines()[0])["previous_attempt"]["record"]
    p = Path("answer.py")'''))


def test(binary):
    with tempfile.TemporaryDirectory() as folder:
        d = Path(folder)
        root, home = d / "projects", d / "home"
        root.mkdir()
        cli = agents["fixture"](d, root)
        fixture(cli)

        @contextmanager
        def launch():
            keys = {}
            with (v3["server"](binary, root, home, desktop=keys, codex=cli) as addr,
                  v3["client"](addr) as api):
                yield office["office"](api, keys), api

        job = task("main", "absent handover", share=True)
        with launch() as (board, api):
            assert not board()["supervisor"]["enabled"]
            api("office", "error", key="not-owner", action=dict(kind="supervise", enabled=True))
            board("supervise", enabled=True)
            board("enqueue", jobs=[job])
            board("enqueue", jobs=[dict(job, id="dup")], fails=True)
            board("enqueue", jobs=[job])
            active = expect(board, "main", "running")
            turn = active["turn"]
            assert active["can_relay"]
            office["wait"](lambda: any("worker online" in line for line in
                          board()["jobs"][0]["notes"]), "worker note")
            board("relay", id="main", turn="stale", text="no", fails=True)
            board("relay", id="main", turn=turn, text="x" * 1025, fails=True)
            board("relay", id="main", turn=turn, text="received")
            failed = expect(board, "main", "attention")
            assert failed["attempts"] == 1 and len(failed["notes"]) == 2, failed
            assert failed["handoff"] == ["processor", "small"] and not failed["can_relay"]
            assert "processor（失敗）" in failed["checkpoint"] and failed["paths"] == ["answer.py"], failed
            board("relay", id="main", turn=turn, text="late", fails=True)
        with launch() as (board, api):
            assert board()["supervisor"]["enabled"]
            assert expect(board, "main", "attention")["checkpoint"] == failed["checkpoint"]
            board("handoff", id="main", turn="stale", model="small", fails=True)
            board("handoff", id="main", turn=turn, model="claude:forbidden", fails=True)
            board("handoff", id="main", turn=turn, model="small")
            board("handoff", id="main", turn=turn, model="small", fails=True)
            done = expect(board, "main", "done")
            assert done["attempts"] == 2 and done["workers"][0]["model"] == "small", done
            assert done["branch"] == failed["branch"] and not done["handoff"]
            assert done["turn"] != turn and done["permission"] == "auto"
            assert (root / "example/answer.py").read_text() == "answer = 41\n"
            scores = board()["supervisor"]["scores"]
            assert len(scores) == 2 and "small" in scores[0], scores
            board("enqueue", jobs=[job])
            assert len(board()["jobs"]) == 1
            print("hub: owner, duplicate, worker relay, interruption, restart, handoff and ranking passed")


if __name__ == "__main__":
    test(sys.argv[1])
