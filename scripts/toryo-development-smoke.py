"""Exercise the development queue with a disposable repository and real Codex."""
from concurrent.futures import ThreadPoolExecutor
import json
import hashlib
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

from toryo_smoke_cli import owner_cli, protect_credentials, stop_on_term


def finished(call, job):
    deadline = time.monotonic() + 300
    while time.monotonic() < deadline:
        status = call("agent", "status", job=job)
        if status["questions"]:
            raise RuntimeError(f"{job} requires interactive input")
        if status["job"]["state"] not in {"Queued", "Running", "Cancelling"}:
            result = call("agent", "result", job=job)["job"]
            if result["end"] != {"Exit": 0}:
                raise RuntimeError(f"{job} ended with {result['end']}")
            return call("agent", "git_result", job=job)
        time.sleep(0.5)
    raise TimeoutError(job)


def run(root, bins, model, single=False):
    repo = root / "repo"
    repo.mkdir()
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=repo, text=True).strip()

    git("init", "-qb", "working")
    (repo / "colors").write_text("green\n")
    (repo / "Cargo.toml").write_text('[package]\nname="colors"\nversion="0.1.0"\n[lib]\npath="colors.rs"\n')
    (repo / "colors.rs").write_text(
        '#[test] fn colors() { assert!(matches!(include_str!("colors").trim(), '
        '"green red" | "green blue" | "green red blue" | "green blue red")); }\n'
    )
    (repo / "check.sh").write_text("""set -eu
mkdir -p "$CARGO_TARGET_DIR"
mkdir "$CARGO_TARGET_DIR/active"
trap 'rmdir "$CARGO_TARGET_DIR/active"' EXIT
if test -f "$CARGO_TARGET_DIR/seen"; then echo warm; else echo cold; fi
touch "$CARGO_TARGET_DIR/seen"
cat colors
sleep 2
cargo test --offline --quiet
""")
    git("add", ".")
    git("-c", "user.name=Toryo Smoke", "-c", "user.email=smoke@localhost", "commit", "-qm", "Base")
    git("branch", "integration")
    original = git("rev-parse", "HEAD")
    with owner_cli(root, bins) as call:
        ws = call("owner", "register_workspace", request="register", root=list(os.fsencode(repo)),
                  settings={"slots": 2, "allowed_ignored_inputs": []})["accepted"]["id"]
        call("owner", "open_workspace", request="open", workspace=ws)
        snap = call("owner", "observe_workspace", workspace=ws)["id"]
        test = {"argv": ["sh", "check.sh"], "timeout": 60000}

        def implement(color):
            content = f"Change only colors from green to green {color} using apply_patch. Call run_tests after editing and finish when it passes."
            digest = hashlib.sha256(content.encode()).hexdigest()
            skills = {"skills": [{"extension_id": "toryo-smoke", "distribution_version": "1",
                                  "distribution_digest": digest, "element_id": "development",
                                  "content": content, "content_sha256": digest}]}
            task = "Follow the selected development skill."
            job = call("agent", "develop", request=color, test=test, skills=skills, input={
                "workspace": ws, "snapshot": snap, "adapter": "codex", "model": model,
                "instruction": task, "permissions": {"mode": "Writable"}, "codex_approval": "elicitation_only",
            })["accepted"]["id"]
            result = finished(call, job)
            assert git("rev-parse", result["reference"]) == result["commit"]
            assert git("show", result["commit"] + ":colors") == "green " + color
            print(color, job, result["commit"], flush=True)
            return job

        if single:
            jobs = [implement("red")]
        else:
            with ThreadPoolExecutor(2) as pool:
                jobs = list(pool.map(implement, ("red", "blue")))
        reports = sorted((json.loads(p.read_text()) for p in (root / "management/jobs").glob("*/tests/*/result.json")),
                         key=lambda r: r["started"])
        assert all(r["passed"] for r in reports)
        assert ({"green red"} if single else {"green red", "green blue"}) <= {r["stdout"].splitlines()[1] for r in reports}
        assert [r["stdout"].splitlines()[0] for r in reports] == ["cold"] + ["warm"] * (len(reports) - 1)
        assert all(a["finished"] <= b["started"] for a, b in zip(reports, reports[1:]))
        for r in reports:
            print("MCP test", r["started"], r["finished"], r["stdout"].splitlines()[:2], flush=True)

        def advance():
            return call("agent", "integrate_next", workspace=ws, target="integration")[0]

        for job in jobs:
            call("agent", "enqueue", job=job, target="integration", test=test)
        git("worktree", "add", "-q", str(root / "held"), "integration")
        try:
            assert advance()["status"] == "pending"
            assert git("rev-parse", "integration") == original
        finally:
            git("worktree", "remove", str(root / "held"))
        first = advance()
        assert first["status"] == "promoted" and len(first["attempts"]) == 1
        tested = first["attempts"][-1]["git"]["commit"]
        assert first["attempts"][-1]["test"]["passed"] and git("rev-parse", "integration") == tested
        if single:
            print("promoted", jobs[0], tested, flush=True)
            return
        second = advance()
        assert second["status"] == "conflict" and second["attempts"][-1]["base"] == tested
        repair = call("agent", "repair", item=second["id"])[0]["repair_job"]
        resolution = finished(call, repair)
        second = advance()
        if second["status"] == "promoted":
            assert second["resolution"] == resolution["commit"]
            assert second["attempts"][-1]["test"]["passed"]
            tested = second["attempts"][-1]["git"]["commit"]
            assert set(git("show", "integration:colors").split()) == {"green", "red", "blue"}
        else:
            assert second["status"] == "returned" and second["message"]
        assert git("rev-parse", "integration") == tested
        assert git("rev-parse", "HEAD") == original and not git("status", "--porcelain")
        print("merge job", repair, second["status"], "tested target", tested, flush=True)


if __name__ == "__main__":
    if len(sys.argv) not in (4, 5) or (len(sys.argv) == 5 and sys.argv[4] != "--single"):
        raise SystemExit("usage: toryo-development-smoke.py <scratch-parent> <bin-directory> <model> [--single]")
    protect_credentials()
    signal.signal(signal.SIGTERM, stop_on_term)
    directory = Path(tempfile.mkdtemp(prefix="development-", dir=sys.argv[1])).resolve()
    os.environ["TMPDIR"] = str(directory)
    if "TORYO_RUST_TOOLCHAIN" not in os.environ:
        os.environ["TORYO_RUST_TOOLCHAIN"] = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
    print("Disposable repository and logs:", directory, flush=True)
    run(directory, Path(sys.argv[2]).resolve(), sys.argv[3], len(sys.argv) == 5)
