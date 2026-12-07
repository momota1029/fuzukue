#!/usr/bin/env bash
set -euo pipefail
umask 077
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

action=$1
repo=$2
state=$3
windows_root=$(wslpath -u "$4")
local_dir="$repo/target/self-update"
tool="$local_dir/bin/fuzukue-release"
toryo="$state/update-bootstrap/toryo"
feed="$windows_root/update-feed"
public="$state/keys/trusted-public-key"
[[ $state == /* && $state != *%* && $windows_root != *%* ]]
[[ $(git -C "$repo" rev-parse --show-toplevel) == "$repo" ]]

case "$action" in
    prepare)
        port=$5
        mkdir -p "$state/tmp" "$state/update-bootstrap" "$local_dir/bin" "$windows_root/release-spool"
        export TMPDIR="$state/tmp" TMP="$state/tmp" TEMP="$state/tmp"
        export CARGO_TARGET_DIR="$state/release-work/cargo-target" CARGO_INCREMENTAL=0
        if [[ ! -x $tool || ! -x $toryo ]]; then
            cargo build --manifest-path "$repo/Cargo.toml" --locked --offline --release -j2 \
                -p toryo-core --features developer-release --bin fuzukue-release --bin toryo
            install -m 700 "$CARGO_TARGET_DIR/release/fuzukue-release" "$tool"
            install -m 700 "$CARGO_TARGET_DIR/release/toryo" "$toryo"
        fi
        if [[ ! -d $state/keys ]]; then
            staging=$(mktemp -d "$state/keygen.XXXXXXXX")
            trap 'rm -rf -- "$staging"' EXIT
            "$tool" keygen "$staging/signing.pk8" "$staging/trusted-public-key"
            mv -T -- "$staging" "$state/keys"
            trap - EXIT
        fi
        install -m 644 "$public" "$windows_root/trusted-public-key"
        install -m 700 "$repo/scripts/dogfood-wsl.sh" "$state/update-bootstrap/dogfood-wsl.sh"
        python3 - "$repo" "$state" "$windows_root" "$port" <<'PYTHON'
import json
import sys
import tomllib
from pathlib import Path

repo, state, windows = map(Path, sys.argv[1:4])
config = {
    "repository": repo, "feed": windows / "update-feed",
    "signing_key": state / "keys/signing.pk8",
    "build_management": state / "release-work",
    "windows_spool": windows / "release-spool", "channel": "dogfood",
}
supervise = {
    "install": state / "update-install", "state": state / "standalone",
    "address": f"127.0.0.1:{sys.argv[4]}",
}

def save(path, values):
    temp = path.with_suffix(".tmp")
    temp.write_text("".join(f"{key} = {json.dumps(str(value), ensure_ascii=False)}\n"
                            for key, value in values.items()), encoding="utf-8")
    temp.replace(path)

destination = repo / "target/self-update/dogfood.toml"
if destination.exists():
    with destination.open("rb") as handle:
        previous = tomllib.load(handle)
    if previous != {key: str(value) for key, value in config.items()}:
        raise SystemExit("This checkout is already enrolled in a different self-update installation.")
save(destination, config)
save(state / "supervise.toml", supervise)
PYTHON
        if [[ ! -f $windows_root/update-bootstrap/fuzukue-release.exe || ! -f $windows_root/update-bootstrap/toryo.exe ]]; then
            git -C "$repo" archive --format=tar HEAD > "$windows_root/bootstrap-source.tar"
        fi
        ;;
    snapshot)
        python3 - "$windows_root/migration" <<'PYTHON'
import contextlib
import os
import sqlite3
import sys
from pathlib import Path

directory = Path(sys.argv[1])
source = directory / "incoming.sqlite3"
temporary = directory / "snapshot.tmp"
temporary.unlink(missing_ok=True)
with contextlib.closing(sqlite3.connect(source)) as old, \
     contextlib.closing(sqlite3.connect(temporary)) as snapshot:
    if old.execute("PRAGMA application_id").fetchone()[0] != 0x5445424B:
        raise SystemExit("The previous installation has an unrecognized conversation database.")
    old.backup(snapshot)
    if snapshot.execute("PRAGMA quick_check").fetchall() != [("ok",)]:
        raise SystemExit("The conversation database backup failed its integrity check.")
with temporary.open("rb") as handle:
    os.fsync(handle.fileno())
temporary.replace(directory / "conversations.pre-enrollment.sqlite3")
for suffix in ("", "-journal", "-wal", "-shm"):
    source.with_name(source.name + suffix).unlink(missing_ok=True)
PYTHON
        ;;
    install)
        if [[ ! -f $state/update-install/state.json ]]; then
            "$toryo" update init "$state/update-install" "$feed" "$public" dogfood
        fi
        ;;
    *)
        echo "Unknown setup action: $action" >&2
        exit 2
        ;;
esac
