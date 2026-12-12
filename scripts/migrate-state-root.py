"""Offline WSL state migration. The journal lives beside both state roots."""
import argparse
from contextlib import ExitStack
import fcntl
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile


MARKER = ".self-update-state"
SKIP_DIRECTORIES = {".git", "build-cache", "release-work", "target", "tmp", "update-feed", "versions", "work"}
CONFIG_SUFFIXES = {".cmd", ".conf", ".json", ".ps1", ".service", ".sh", ".toml"}


def present(path):
    return path.exists() or path.is_symlink()


def replace_root(content, old, new):
    old_bytes = os.fsencode(old)
    new_bytes = os.fsencode(new)
    content = re.sub(
        re.escape(old_bytes) + rb"""(?=$|[/\s"'\],;:])""",
        lambda _: new_bytes, content,
    )
    # Toryo serializes Unix paths as byte arrays in its JSON store.
    units = rb",\s*".join(str(unit).encode() for unit in old_bytes)
    return re.sub(
        rb"(\[\s*)" + units + rb"(?=\s*(?:\]|,\s*47\b))",
        lambda match: match[1] + b",".join(str(unit).encode() for unit in new_bytes),
        content,
    )


def candidates(root, repo, config):
    yield from (repo / "target/self-update").glob("*.toml")
    yield from config_files(config / "fuzukue")
    units = config / "systemd/user"
    yield from units.glob("fuzukue*.service")
    yield from units.glob("fuzukue*.service.d/*.conf")
    yield from units.glob("*.wants/fuzukue*.service")
    yield from config_files(root)


def config_files(root):
    for directory, folders, files in os.walk(root):
        for name in folders:
            path = Path(directory) / name
            if path.is_symlink():
                yield path
        # Build trees and job checkouts can contain arbitrary source and binaries.
        folders[:] = [name for name in folders if name not in SKIP_DIRECTORIES
                      and not (Path(directory) / name).is_symlink()]
        for name in files:
            path = Path(directory) / name
            if (path.is_symlink() or path.suffix in CONFIG_SUFFIXES or name in {
                    "update-feed-source", "environment-management", "workspace-repository",
            } or (name == "SKILL.md" and "skills" in path.relative_to(root).parts)):
                yield path


def read(path):
    if path.is_symlink():
        return os.fsencode(os.readlink(path))
    if not path.is_file():
        return b""
    return path.read_bytes()


def write(path, content):
    with tempfile.TemporaryDirectory(dir=path.parent) as directory:
        replacement = Path(directory) / "replacement"
        if path.is_symlink():
            replacement.symlink_to(os.fsdecode(content))
        else:
            replacement.write_bytes(content)
            shutil.copystat(path, replacement)
        replacement.replace(path)
    if read(path) != content:
        raise RuntimeError(f"Verification failed for {path}")


def assert_closed(locks, roots, enrollment):
    # Tests set this so the live dogfood processes on the host do not block fixtures.
    skip_scan = os.environ.get("FUZUKUE_MIGRATION_SKIP_PROCESS_SCAN") == "1"
    for proc in ([] if skip_scan else Path("/proc").iterdir()):
        if not proc.name.isdecimal():
            continue
        try:
            name = (proc / "comm").read_text().strip()
        except (FileNotFoundError, ProcessLookupError):
            continue
        # Linux truncates executable names in comm to 15 characters.
        if name in {"fuzukue", "secretaire"} or name.startswith(("fuzukue-", "toryo")):
            raise RuntimeError(f"Close Fuzukue and Toryo before migrating (PID {proc.name}).")
    paths = [root / "worker.lock" for root in roots]
    for root in roots:
        paths.extend(root.glob("toryo*/core.lock"))
        paths.extend(root.glob("toryo-workspaces/*/core.lock"))
    paths.extend([enrollment / "enrollment.lock", enrollment / "coordinator.lock",
                  enrollment / "runs/dispatch.lock"])
    paths.extend((enrollment / "runs").glob("*/active.lock"))
    for path in paths:
        if path.is_file():
            try:
                fcntl.flock(locks.enter_context(path.open("rb")), fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as error:
                raise RuntimeError(f"Close Fuzukue and Toryo before migrating ({path}).") from error


def lock_parent(locks, parent):
    # Lock the parent inode without creating a file in the state tree.
    fd = os.open(parent, os.O_RDONLY | os.O_DIRECTORY)
    locks.callback(os.close, fd)
    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)


def save_journal(journal, plan, changes):
    staging = Path(tempfile.mkdtemp(prefix=f".{journal.name}-", dir=journal.parent))
    try:
        for index, (original, _) in enumerate(changes.values()):
            (staging / str(index)).write_bytes(original)
        (staging / "plan.json").write_text(json.dumps(plan))
        staging.rename(journal)
    finally:
        if staging.exists():
            shutil.rmtree(staging)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--dry-run", action="store_true")
    action.add_argument("--rollback", action="store_true")
    parser.add_argument("--state-parent", type=Path, default=Path.home() / ".local/state")
    parser.add_argument("--repository", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    parent = args.state_parent.resolve()
    old, new = (parent / name for name in ("fuzukue-self-update", "fuzukue"))
    journal = parent / "fuzukue.wsl-root-migration"
    config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    enrollment = args.repository / "target/self-update"

    with ExitStack() as locks:
        lock_parent(locks, parent)
        assert_closed(locks, (old, new), enrollment)

        if args.rollback:
            plan = json.loads((journal / "plan.json").read_text())
            # Older journals only recorded the rewritten paths and used a rename.
            entries = plan if isinstance(plan, list) else plan["rewrites"]
            merge = isinstance(plan, dict) and plan["merge"]
            if any(path.is_symlink() or (path.exists() and not path.is_dir()) for path in (old, new)):
                raise RuntimeError("Unexpected state root for rollback.")
            if merge:
                if not new.is_dir():
                    raise RuntimeError(f"Missing merge destination {new}.")
                for name in plan["names"]:
                    if present(old / name) == present(new / name):
                        raise RuntimeError(f"Expected exactly one copy of {name} for rollback.")
                (new / MARKER).unlink(missing_ok=True)
                if not old.exists():
                    old.mkdir(mode=plan["source_mode"])
                    old.chmod(plan["source_mode"])
                for name in plan["names"]:
                    if present(new / name):
                        (new / name).rename(old / name)
            else:
                if old.exists() == new.exists():
                    raise RuntimeError("Expected exactly one state root for rollback.")
                if new.is_dir():
                    if isinstance(plan, dict):
                        (new / MARKER).unlink(missing_ok=True)
                    new.rename(old)
            for index, name in enumerate(entries):
                write(Path(name), (journal / str(index)).read_bytes())
            reload_units(entries)
            shutil.rmtree(journal)
            print(f"Restored {old}")
            return

        if (not old.is_dir() or old.is_symlink() or new.is_symlink()
                or (new.exists() and not new.is_dir()) or present(journal)):
            raise RuntimeError(f"Expected a source directory {old}, a valid destination {new}, and vacant {journal}.")
        merge = new.is_dir()
        names = sorted(path.name for path in old.iterdir())
        collisions = {name for name in names if present(new / name)}
        if MARKER in names or present(new / MARKER):
            collisions.add(MARKER)
        if collisions:
            raise RuntimeError("State root name collisions: " + ", ".join(sorted(collisions)))
        changes = {}
        paths = set(candidates(old, args.repository.resolve(), config))
        if merge:
            paths.update(config_files(new))
        for path in sorted(paths):
            original = read(path)
            updated = replace_root(original, old, new)
            if updated != original:
                changes[path] = original, updated

        if merge:
            for name in names:
                print(f"Move {old / name} -> {new / name}")
        else:
            print(f"Rename {old} -> {new}")
        print(f"Write marker {new / MARKER}")
        for path in changes:
            print(f"Rewrite {path}")
        if any("/systemd/user/" in str(path) for path in changes):
            print("Reload the systemd user manager")
        print(f"Save rollback journal {journal}")
        if args.dry_run:
            return

        entries = [str(path) for path in changes]
        save_journal(journal, {
            "merge": merge, "names": names, "rewrites": entries,
            "source_mode": stat.S_IMODE(old.stat().st_mode),
        }, changes)
        try:
            if merge:
                for name in names:
                    destination = new / name
                    if present(destination):
                        raise RuntimeError(f"State root name collision: {name}")
                    (old / name).rename(destination)
                old.rmdir()
            else:
                if present(new):
                    raise RuntimeError(f"State root name collision: {new}")
                old.rename(new)
            for path, (_, updated) in changes.items():
                destination = new / path.relative_to(old) if path.is_relative_to(old) else path
                write(destination, updated)
            if old.exists() or not new.is_dir():
                raise RuntimeError("State root verification failed.")
            reload_units(entries)
            with (new / MARKER).open("x"):
                pass
        except Exception:
            print(f"Migration interrupted. Use --rollback with the same arguments. Journal: {journal}")
            raise


def reload_units(entries):
    if any("/systemd/user/" in path for path in entries):
        subprocess.run(["systemctl", "--user", "daemon-reload"], check=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, ValueError) as error:
        raise SystemExit(str(error)) from error
