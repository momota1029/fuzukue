"""Select named frames from the Dev client's checked, isolated GPUI runs."""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parents[1]
# Only these fixtures may be requested in JSON. Never accept a command, path,
# server address, or environment variable name from the scenario.
SUITES = {
    "client": ("", {}),
    "chat": ("", {"SCENARIO": "chat"}),
    "tree": ("", {"SCENARIO": "tree"}),
    "sidebar": ("", {"SCENARIO": "sidebar", "RESEARCH": "1"}),
    "followups": ("", {"FOLLOWUPS": "1"}),
    "context": ("", {"CONTEXT": "1"}),
    "markdown": ("", {"CHAT_MARKDOWN": "1"}),
    "diagrams": ("", {"CHAT_DIAGRAMS": "1"}),
    "links": ("", {"CHAT_LINKS": "1"}),
    "files": ("", {"FILES": "1"}),
    "supplements": ("", {"FILES": "1", "SUPPLEMENTS": "1"}),
    "update": ("", {"DEV_UPDATE": "1"}),
    "client-update": ("", {"CLIENT_UPDATE": "1"}),
    "history": ("", {"LONG_CONVERSATION": "1"}),
    "tabs": ("-tabs", {}),
    "editor": ("-editor", {}),
    "manuscript-comments": ("-editor", {"MANUSCRIPT_COMMENTS": "1"}),
    "editor-wrap": ("-editor", {"EDITOR_WRAP": "1"}),
    "tex-pdf": ("-editor", {"TEX_PDF": "1"}),
    "japanese": ("-editor", {"FORMULA": "japanese"}),
    "matrix": ("-editor", {"FORMULA": "matrix"}),
    "citations": ("-editor", {"CITATIONS": "1"}),
    "folder-actions": ("-folder-actions", {}),
    "attachments": ("-attachments", {}),
}


def parse(data):
    if not isinstance(data, dict) or not isinstance(data.get("steps"), list):
        raise ValueError("expected scenario steps")
    groups = {}
    names = set()
    for index, step in enumerate(data["steps"], 1):
        # The screenshot inventory replaces deselected frames with wait(0).
        if step == {"action": "wait", "ms": 0}:
            continue
        if (not isinstance(step, dict) or step.get("action") != "screenshot"
                or step.keys() - {"action", "suite", "name", "source", "locale"}):
            raise ValueError(f"scenario step {index}: expected a Dev screenshot")
        name = step.get("name")
        source = step.get("source", name)
        suite = step.get("suite")
        locale = step.get("locale")
        if not isinstance(suite, str) or suite not in SUITES or locale not in (None, "en", "ja"):
            raise ValueError(f"scenario step {index}: unknown suite or locale")
        if not all(isinstance(s, str) and re.fullmatch(r"[A-Za-z0-9_-]+", s)
                   for s in (source, name)) or name in names:
            raise ValueError(f"scenario step {index}: invalid or duplicate frame")
        names.add(name)
        groups.setdefault((suite, locale), []).append((source, name))
    if not names:
        raise ValueError("scenario has no screenshots")
    return groups


def capture(suite, locale, dest):
    suffix, options = SUITES[suite]
    env = {k: v for k, v in os.environ.items()
           if not k.startswith("FUZUKUE_SHOT_")
           or k in ("FUZUKUE_SHOT_CLIENT_LOG", "FUZUKUE_SHOT_VK_DRIVER", "FUZUKUE_SHOT_EDITOR_RELEASE")}
    env.update({"FUZUKUE_SHOT_" + k: v for k, v in options.items()})
    if locale:
        env["FUZUKUE_HARNESS_LANG"] = locale
    if suite == "attachments":
        # Uploads need the regular service with the resident desk test provider.
        cargo = ["bash", "scripts/worker-cargo.sh"]
        target = subprocess.check_output(cargo + ["--target-path"], cwd=ROOT, env=env, text=True).strip()
        subprocess.run(cargo + ["build", "--locked", "-p", "fuzukue-server"],
                       cwd=ROOT, env=env, check=True)
        command = [sys.executable, "crates/fuzukue-server/tests/resident_desk.py",
                   Path(target) / "debug/fuzukue-server"]
    else:
        command = ["bash", "scripts/shot.sh", "--fuzukue-client" + suffix]
    subprocess.run([*command, dest], check=True, cwd=ROOT, env=env, stdout=subprocess.DEVNULL)


def run(project, scenario, out=None):
    batch = scenario == "--all"
    inputs = sorted((ROOT / "tests/shots").glob("*.json")) if batch else [Path(scenario)]
    if not inputs:
        raise ValueError("no screenshot scenarios found")
    groups = {}
    for path in inputs:
        data = json.loads(path.read_text(encoding="utf-8"))
        for (suite, locale), frames in parse(data).items():
            key = (suite, locale or os.environ.get("FUZUKUE_HARNESS_LANG", "en"))
            selected = groups.setdefault(key, {})
            for source, name in frames:
                target = Path(path.stem, name + ".png") if batch else Path(name + ".png")
                selected.setdefault(source, []).append(target)
    temp = Path(os.environ.get("TMPDIR") or "/tmp").resolve()
    default = temp / "lab-shots"
    if not batch:
        default /= Path(scenario).stem
    output = (Path(out) if out else default).resolve()
    if project:
        checkout = Path(project).resolve()
        if any(checkout == p or checkout in p.parents for p in (output, temp)):
            raise ValueError("choose output and temporary directories outside the project")
    if batch and any((output / path.stem).is_symlink() for path in inputs):
        raise ValueError("scenario output directories must not be symbolic links")
    output.mkdir(parents=True, exist_ok=True)
    # Use fresh directories so a stale PNG cannot satisfy a missing checkpoint.
    with TemporaryDirectory(prefix=".frames-", dir=output) as scratch:
        for index, ((suite, locale), frames) in enumerate(groups.items()):
            dest = Path(scratch) / str(index)
            print(f"Capturing {suite} ({locale})", file=sys.stderr)
            capture(suite, locale, dest)
            ready = []
            for source, names in frames.items():
                path = dest / (source + ".png")
                if not path.is_file():
                    raise ValueError(f"{suite} did not capture {source}.png")
                dimensions = subprocess.check_output(
                    ["identify", "-format", "%m %w %h %k", path], text=True)
                fmt, width, height, colors = dimensions.split()
                if fmt != "PNG" or int(width) < 320 or int(height) < 240 or int(colors) < 2:
                    raise ValueError(f"invalid capture {source}: {dimensions}")
                ready.append((path, names))
            # Keep the results of completed suites if a later one fails.
            for path, names in ready:
                for name in names:
                    target = output / name
                    target.parent.mkdir(exist_ok=True)
                    # Replace the entry without following an old destination symlink.
                    copy = Path(scratch) / "frame.png"
                    shutil.copyfile(path, copy)
                    copy.replace(target)
                    print(target, flush=True)
            shutil.rmtree(dest)


if __name__ == "__main__":
    try:
        run(*sys.argv[1:])
    except (ValueError, OSError) as error:
        sys.exit(f"shot: {error}")
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
