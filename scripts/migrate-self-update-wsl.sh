#!/usr/bin/env bash
set -euo pipefail
umask 077

repo=$1
state=$2
old=$(wslpath -u "$3")
new=$(wslpath -u "$4")
action=$5
stamp=${6:-}
enrollment="$repo/target/self-update"
[[ -d $enrollment && -d $state ]]
[[ $action == check || $action == dry-run || ( ( $action == apply || $action == rollback ) && $stamp =~ ^[0-9]{8}T[0-9]{13}Z$ ) ]]

python3 - "$repo" "$state" "$old" "$new" "$action" "$stamp" "$0" <<'PYTHON'
from contextlib import ExitStack
import os
from pathlib import Path
import runpy
import sys
import tomllib

repo, state = map(Path, sys.argv[1:3])
old, new, action, stamp, script = sys.argv[3:]
migration = runpy.run_path(str(Path(script).with_name("migrate-state-root.py")))
enrollment = repo / "target/self-update/dogfood.toml"

config_dir = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
read = migration["read"]
write = migration["write"]
replace_root = migration["replace_root"]

with ExitStack() as locks:
    migration["lock_parent"](locks, state.parent)
    roots = [state]
    if state.name == "fuzukue-self-update":
        roots.append(state.with_name("fuzukue"))
    try:
        migration["assert_closed"](locks, roots, enrollment.parent)
    except RuntimeError as error:
        raise SystemExit(str(error)) from error
    with enrollment.open("rb") as handle:
        config = tomllib.load(handle)
    if config.get("windows_root") not in (old, new):
        raise SystemExit(f"{enrollment} belongs to another Windows installation.")
    if action == "check":
        raise SystemExit(0)

    paths = set(migration["candidates"](state, repo, config_dir))
    for root in roots[1:]:
        paths.update(migration["config_files"](root))
    changed = []
    for path in sorted(paths):
        backup = path.with_name(f"{path.name}.root-migration-{stamp}")
        original = read(path)
        if action == "rollback":
            if backup.is_file():
                write(path, backup.read_bytes())
                changed.append(str(path))
            continue
        updated = replace_root(original, old, new)
        if updated == original:
            if action == "apply" and backup.is_file():
                changed.append(str(path))
            continue
        if action == "dry-run":
            print(f"Rewrite {path}")
            print(f"Save rollback copy {path}.root-migration-<timestamp>")
            changed.append(str(path))
            continue
        if not backup.exists():
            temp_backup = backup.with_suffix(".pending")
            temp_backup.write_bytes(original)
            temp_backup.replace(backup)
        write(path, updated)
        changed.append(str(path))
    if action == "dry-run" and any("/systemd/user/" in path for path in changed):
        print("Reload the systemd user manager")
    elif action in ("apply", "rollback"):
        migration["reload_units"](changed)
PYTHON
