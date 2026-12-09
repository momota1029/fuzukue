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
[[ $action == check || ( $action == apply && $stamp =~ ^[0-9]{8}T[0-9]{13}Z$ ) ]]

lock() {
    flock -n "$1" || { echo 'Close Fuzukue and wait for its WSL worker and release jobs to finish.' >&2; exit 1; }
}
exec 6>"$state/worker.lock" 7>"$enrollment/enrollment.lock" 8>"$enrollment/coordinator.lock"
lock 6
lock 7
lock 8
if pgrep -u "$(id -u)" -x 'fuzukue(-client|-server)?' >/dev/null; then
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

python3 - "$repo" "$state" "$old" "$new" "$action" "$stamp" <<'PYTHON'
import os
import re
import shutil
import sys
import tempfile
import tomllib
from pathlib import Path

repo, state = map(Path, sys.argv[1:3])
old, new, action, stamp = sys.argv[3:]
enrollment = repo / "target/self-update/dogfood.toml"
with enrollment.open("rb") as handle:
    config = tomllib.load(handle)
if config.get("windows_root") not in (old, new):
    raise SystemExit(f"{enrollment} belongs to another Windows installation.")

for path in (enrollment, state / "update-install/update-feed-source",
             state / "toryo/state.json", state / "supervise.toml"):
    if not path.is_file():
        continue
    original = path.read_text(encoding="utf-8")
    updated = re.sub(re.escape(old) + r"""(?=$|[/\s"'\],;])""", lambda _: new, original)
    if action == "check" or updated == original:
        continue
    backup = path.with_name(f"{path.name}.root-migration-{stamp}")
    if not backup.exists():
        temp_backup = backup.with_suffix(".pending")
        shutil.copy2(path, temp_backup)
        os.replace(temp_backup, backup)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as handle:
        temporary = Path(handle.name)
        try:
            handle.write(updated.encode("utf-8"))
            handle.flush()
            os.fsync(handle.fileno())
            shutil.copymode(path, temporary)
            temporary.replace(path)
        finally:
            temporary.unlink(missing_ok=True)
PYTHON
