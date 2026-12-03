#!/usr/bin/env python3
"""Stage W28 inputs and run their version-matched readers in a fresh directory."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import xml.etree.ElementTree as ET

FIXTURES = Path("tests/fixtures/w28")
REPOSITORY = Path(__file__).resolve().parents[3]
BASELINE = "48a6f4f"
SPLIT = "3e165c3"
OVERLAYS = {
    "public_reader.rs": "crates/secretaire/tests/split_transport/public_upload.rs",
    "view_reader.rs": "crates/secretaire/tests/split_context.rs",
}


def git(*args):
    return subprocess.check_output(("git", "-C", str(REPOSITORY), *args))


def archive(revision, destination):
    destination.mkdir()
    process = subprocess.Popen(("git", "-C", str(REPOSITORY), "archive", revision), stdout=subprocess.PIPE)
    with process.stdout, tarfile.open(fileobj=process.stdout, mode="r|") as source:
        source.extractall(destination, filter="data")
    if process.wait():
        raise RuntimeError(f"git archive {revision} failed")


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def inventory(root):
    return {
        path.relative_to(root).as_posix(): {
            "bytes": path.stat().st_size,
            "sha256": digest(path),
        }
        for path in sorted(root.rglob("*")) if path.is_file()
    }


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")


def prepare(root):
    if root.is_relative_to(REPOSITORY):
        raise ValueError("choose a run directory outside the source checkout")
    git("merge-base", "--is-ancestor", BASELINE, "HEAD")
    root.mkdir()
    source = root / "source"
    archive("HEAD", source)
    changed = git("ls-files", "-m", "-o", "--exclude-standard", "-z", "--",
                  "crates", "android", str(FIXTURES), "docs/split")
    for name in sorted(set(changed.split(b"\0")) - {b""}):
        relative = Path(os.fsdecode(name))
        old = REPOSITORY / relative
        new = source / relative
        if old.is_file():
            new.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(old, new)
        elif new.is_file():
            new.unlink()

    fixtures = source / FIXTURES
    # Reuse the exact pair emitted by the legacy Tojihimo writer.
    pair = fixtures / "D05/project/.tojihimo/writing~/example~"
    pair.mkdir(parents=True, exist_ok=True)
    for suffix in ("map", "patch"):
        legacy = source / f"crates/secretaire/src/source_cards/fixtures/legacy.{suffix}"
        shutil.copy2(legacy, pair / f"main.{suffix}")

    split = root / "split"
    archive(SPLIT, split)
    shutil.copytree(fixtures / "D13", split / FIXTURES / "D13", dirs_exist_ok=True)
    for overlay, path in OVERLAYS.items():
        target = split / path
        with target.open("ab") as output:
            output.write((fixtures / "D13" / overlay).read_bytes())

    for directory in ("evidence", "tmp", "home"):
        (root / directory).mkdir()
    for copy in ("input", "baseline", "working", "restore"):
        shutil.copytree(fixtures, root / copy)
        for credential in (root / copy / "D04").rglob("github-*.json"):
            credential.chmod(0o600)

    manifest = inventory(root / "input")
    preflight(root, manifest)
    write_json(root / "evidence/inputs.json", {
        "head": git("rev-parse", "HEAD").decode().strip(),
        "baseline": git("rev-parse", BASELINE).decode().strip(),
        "split": git("rev-parse", SPLIT).decode().strip(),
        "files": manifest,
        "source_overlays": sorted(os.fsdecode(name) for name in set(changed.split(b"\0")) - {b""}),
    })
    print(f"Staged {len(manifest)} files for D01–D13 under {root}")


def preflight(root, manifest):
    for copy in ("baseline", "working", "restore"):
        if inventory(root / copy) != manifest:
            raise ValueError(f"{copy} differs from the pre-operation snapshot")
    inputs = root / "input"
    if sorted(path.name for path in inputs.iterdir() if path.is_dir()) != [f"D{i:02}" for i in range(1, 14)]:
        raise ValueError("expected D01–D13")
    prefs = inputs / "D12/shared_prefs"
    values = {node.attrib["name"]: node.text for node in ET.parse(prefs / "conversation_drafts.xml").getroot()}
    if values != {
        "http://127.0.0.1:19001/ws\nworkspace-a\nt-a": "synthetic A",
        "http://127.0.0.1:19001/ws\nworkspace-a\nt-b": "synthetic B",
    }:
        raise ValueError("draft XML did not preserve the composite keys")


def run_command(root, name, directory, command, extra=None):
    environment = {
        key: value for key, value in os.environ.items()
        if not key.startswith(("FUZUKUE_", "LABO_", "GIT_", "XDG_"))
    }
    home = root / "home"
    temporary = str(root / "tmp")
    if name == "desktop":
        temporary = os.environ.get("W28_DESKTOP_TMPDIR", temporary)
    environment.update({
        "HOME": str(home),
        "CARGO_HOME": os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")),
        "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")),
        "GRADLE_USER_HOME": os.environ.get("GRADLE_USER_HOME", str(Path.home() / ".gradle")),
        "TMPDIR": temporary,
        "TMP": temporary,
        "TEMP": temporary,
        "CARGO_TARGET_DIR": str(root / "target"),
        "W28_FIXTURE_INPUT": str(root / "input"),
        "CARGO_PROFILE_TEST_DEBUG": "0",
        "CARGO_INCREMENTAL": "0",
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": os.devnull,
        "RUST_FONTCONFIG_DLOPEN": "1",
    })
    for folder in ("config", "state", "data", "cache"):
        environment[f"XDG_{folder.upper()}_HOME"] = str(home / folder)
    environment.update(extra or {})
    if command[0] == "cargo":
        memory = subprocess.check_output(("free", "-g"), text=True)
        print(memory, end="", flush=True)
        available = int(next(line for line in memory.splitlines() if line.startswith("Mem:")).split()[-1])
        if available < 8:
            print(f"Skipped {name}: {available} GiB available, need 8 GiB", flush=True)
            return 77

    artifacts = root / "evidence" / "generated" / name
    environment["W28_ARTIFACT_DIR"] = str(artifacts)
    log = root / "evidence" / f"{name}.log"
    print(f"{name}: {shlex.join(command)} → {log}", flush=True)
    with log.open("w", encoding="utf-8") as output:
        output.write(shlex.join(command) + "\n")
        output.flush()
        result = subprocess.run(command, cwd=directory, env=environment, stdout=output, stderr=subprocess.STDOUT)
        output.write(f"\nexit {result.returncode}\n")
    if artifacts.is_dir():
        write_json(root / "evidence" / f"{name}-artifacts.json", inventory(artifacts))
    return result.returncode


def config_checks(root, cargo):
    results = {}
    for variant, legacy, current, trial, port in (
        ("legacy-only", True, False, False, 19001),
        ("current-only", False, True, False, 19002),
        ("conflict", True, True, False, 19002),
        ("restore-trial", True, True, True, 19001),
    ):
        config = root / "working" / "D10" / variant
        for enabled, tree in ((legacy, "legacy"), (current, "current")):
            if enabled:
                base = root / "input" / "D10" / tree / "config"
                shutil.copytree(base, config, dirs_exist_ok=True)
        extra = {"XDG_CONFIG_HOME": str(config), "W28_D10_EXPECT_LISTEN": f"127.0.0.1:{port}"}
        if trial:
            extra["LABO_SELF_UPDATE_READY"] = "synthetic-trial"
        results[variant] = run_command(root, variant, root / "source", cargo + [
            "--bin", "secretaire", "w28_d10_server_config_reader", "--", "--nocapture",
        ], extra)
    return results


def run(root, suite):
    cargo = ["cargo", "test", "--locked", "-j", "2", "-p", "secretaire"]
    source = root / "source"
    if suite == "work":
        results = {"work": run_command(root, "work", source, cargo + [
            "--bin", "secretaire", "w28_", "--", "--nocapture", "--test-threads=1",
        ])}
        results.update(config_checks(root, cargo))
        results["wsl-argv"] = run_command(root, "wsl-argv", source, [
            "cargo", "test", "--locked", "-j", "2", "-p", "fuzukue-view", "w28_d10_wsl_settings",
        ])
    elif suite == "desktop":
        results = {"desktop": run_command(root, "desktop", source / "crates/fuzukue", [
            "cargo", "test", "--locked", "-j", "2", "--features", "headless-shot", "w28_d01", "--", "--nocapture",
        ])}
    elif suite == "android":
        results = {"android": run_command(root, "android", source / "android", [
            "bash", "gradlew", "--offline", "--no-daemon", "--max-workers=2",
            ":app:testDebugUnitTest", "--tests", "dev.labgui.remote.W28PreferencesTest",
        ])}
    else:
        results = {
            name: run_command(root, name, root / "split", cargo + [
                "--test", target, filter_name, "--", "--nocapture",
            ])
            for name, target, filter_name in (
                ("split-history", "split_transport", "w28_d13_attachment"),
                ("split-view", "split_context", "w28_d13_saved_view"),
                ("split-interruption", "split_cutover", "split_cutover_recovers_across_ready_commit_and_ack"),
            )
        }
    write_json(root / "evidence" / f"{suite}-status.json", results)
    print(json.dumps(results), flush=True)
    failures = [code for code in results.values() if code not in (0, 77)]
    return failures[0] if failures else (77 if 77 in results.values() else 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("prepare", "work", "desktop", "android", "split"))
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    path = args.directory.resolve()
    if args.operation == "prepare":
        prepare(path)
        return 0
    if not (path / "evidence/inputs.json").is_file():
        parser.error("prepare the isolated directory first")
    return run(path, args.operation)


if __name__ == "__main__":
    sys.exit(main())
