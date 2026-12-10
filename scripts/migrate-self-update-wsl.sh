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

lock() {
    flock -n "$1" || { echo 'Close Fuzukue and wait for its WSL worker and release jobs to finish.' >&2; exit 1; }
}
if [[ $action != dry-run ]]; then
exec 6>"$state/worker.lock" 7>"$enrollment/enrollment.lock" 8>"$enrollment/coordinator.lock"
lock 6
lock 7
lock 8
if pgrep -u "$(id -u)" -x 'fuzukue(-[^ ]*)?|toryo(-server)?|secretaire' >/dev/null; then
    echo 'Close the WSL Fuzukue server and client before migrating.' >&2
    exit 1
fi
if [[ -d $enrollment/runs ]]; then
    exec 9>"$enrollment/runs/dispatch.lock"
    lock 9
    for active in "$enrollment"/runs/*/active.lock; do
        [[ -f $active ]] || continue
        flock -n "$active" true || { echo 'Wait for the self-update release to finish.' >&2; exit 1; }
    done
fi

fi

python3 - "$repo" "$state" "$old" "$new" "$action" "$stamp" "$0" <<'PYTHON'
import os
from pathlib import Path
import runpy
import sys
import tomllib

repo, state = map(Path, sys.argv[1:3])
old, new, action, stamp, script = sys.argv[3:]
migration = runpy.run_path(str(Path(script).with_name("migrate-state-root.py")))
enrollment = repo / "target/self-update/dogfood.toml"
with enrollment.open("rb") as handle:
    config = tomllib.load(handle)
if config.get("windows_root") not in (old, new):
    raise SystemExit(f"{enrollment} belongs to another Windows installation.")

config_dir = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
candidates = migration["candidates"]
read = migration["read"]
write = migration["write"]
replace_root = migration["replace_root"]
changed = []
for path in sorted(set(candidates(state, repo, config_dir))):
    backup = path.with_name(f"{path.name}.root-migration-{stamp}")
    if action == "rollback":
        if backup.is_file():
            write(path, backup.read_bytes())
            changed.append(str(path))
        continue
    original = read(path)
    updated = replace_root(original, old, new)
    if action == "check" or updated == original:
        continue
    if action == "dry-run":
        print(f"Rewrite {path}")
        continue
    if not backup.exists():
        temp_backup = backup.with_suffix(".pending")
        temp_backup.write_bytes(original)
        temp_backup.replace(backup)
    write(path, updated)
    changed.append(str(path))
if action in ("apply", "rollback"):
    migration["reload_units"](changed)
PYTHON
