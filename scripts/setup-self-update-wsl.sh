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

lock_enrollment() {
    mkdir -p "$local_dir"
    exec 8>"$local_dir/enrollment.lock"
    flock -n 8 || { echo 'An enrollment is already in progress for this checkout.' >&2; return 1; }
}

resolve_enrolled_ref() {
    enrolled_ref=$(git -C "$repo" symbolic-ref -q HEAD) ||
        { echo 'Enroll a named integration branch, with the changes already committed.' >&2; return 1; }
    if [[ -f $local_dir/enrolled-ref && $(<"$local_dir/enrolled-ref") != "$enrolled_ref" ]]; then
        echo 'This checkout was enrolled on a different branch.' >&2
        return 1
    fi
}

write_enrollment() {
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
    "windows_root": windows, "wsl_state": state, "channel": "dogfood",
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
    intended = {key: str(value) for key, value in config.items()}
    previous.setdefault("wsl_state", str(state))
    if previous != intended:
        raise SystemExit("This checkout is already enrolled in a different self-update installation.")
save(destination, config)
save(state / "supervise.toml", supervise)
PYTHON
    printf '%s\n' "$enrolled_ref" > "$local_dir/enrolled-ref.tmp"
    mv -T -- "$local_dir/enrolled-ref.tmp" "$local_dir/enrolled-ref"
}

case "$action" in
    prepare)
        port=$5
        lock_enrollment
        resolve_enrolled_ref
        dirty=$(git -C "$repo" status --porcelain --untracked-files=no)
        if [[ -n $dirty ]]; then
            echo 'Commit and integrate the intended release before enrolling this checkout.' >&2
            exit 1
        fi
        mkdir -p "$state/tmp" "$state/update-bootstrap" "$state/bin" "$local_dir/bin"
        clone="$windows_root/workspace-windows"
        if [[ ! -d $clone/.git ]]; then
            git init --quiet --initial-branch=dogfood-work "$clone"
            git -C "$clone" config core.filemode false
            git -C "$clone" config core.autocrlf false
            git -C "$clone" config core.longpaths true
        fi
        git -C "$clone" -c protocol.file.allow=always fetch --no-tags "$repo" HEAD:refs/heads/dogfood
        export TMPDIR="$state/tmp" TMP="$state/tmp" TEMP="$state/tmp"
        export CARGO_TARGET_DIR="$state/release-work/cargo-target" CARGO_INCREMENTAL=0
        revision=$(git -C "$repo" rev-parse --verify HEAD)
        linux_revision=
        if [[ -f $local_dir/bootstrap-revision ]]; then
            linux_revision=$(<"$local_dir/bootstrap-revision")
        fi
        if [[ ! -x $tool || ! -x $toryo || ! -x $state/bin/toryo-server ]] ||
           [[ ! -f $state/update-install/state.json && $linux_revision != "$revision" ]]; then
            cargo build --manifest-path "$repo/Cargo.toml" --locked --offline --release -j2 \
                -p toryo-core --features developer-release --bin fuzukue-release --bin toryo --bin toryo-server
            install -m 700 "$CARGO_TARGET_DIR/release/fuzukue-release" "$tool"
            install -m 700 "$CARGO_TARGET_DIR/release/toryo" "$toryo"
            install -m 700 "$CARGO_TARGET_DIR/release/toryo" "$CARGO_TARGET_DIR/release/toryo-server" "$state/bin/"
            printf '%s\n' "$revision" > "$local_dir/bootstrap-revision"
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
        write_enrollment

        windows_bootstrap="$windows_root/update-bootstrap"
        windows_revision=
        if [[ -f $windows_bootstrap/revision ]]; then
            windows_revision=$(<"$windows_bootstrap/revision")
        fi
        if [[ ! -f $windows_bootstrap/fuzukue-release.exe || ! -f $windows_bootstrap/toryo.exe ||
              ! -f $windows_bootstrap/toryo-server.exe ]] ||
           [[ ! -f $windows_root/update-install/state.json && $windows_revision != "$revision" ]]; then
            git -C "$repo" archive --format=tar "$revision" > "$windows_root/bootstrap-source.tar"
            printf '%s\n' "$revision" > "$windows_root/bootstrap-source.revision"
        fi
        ;;
    reenroll)
        port=$5
        previous_repo=$6
        lock_enrollment
        resolve_enrolled_ref
        dirty=$(git -C "$repo" status --porcelain --untracked-files=no)
        if [[ -n $dirty ]]; then
            echo 'Commit tracked changes to the destination before re-enrolling.' >&2
            exit 1
        fi
        exec 9>"$state/worker.lock"
        flock -n 9 || { echo 'Close the disposable WSL Toryo before re-enrolling.' >&2; exit 1; }
        registered_repo=
        if [[ -f $state/workspace-repository ]]; then
            registered_repo=$(<"$state/workspace-repository")
            if [[ $registered_repo != "$previous_repo" && $registered_repo != "$repo" ]]; then
                echo 'The WSL state belongs to a different enrollment.' >&2
                exit 1
            fi
        fi

        # Reuse the existing release coordinator and keep the signed install and feed in place.
        mkdir -p "$local_dir/bin"
        if [[ ! -x $tool ]]; then
            install -m 700 "$previous_repo/target/self-update/bin/fuzukue-release" "$tool.tmp"
            mv -T -- "$tool.tmp" "$tool"
        fi
        write_enrollment
        clone="$windows_root/workspace-windows"
        git -C "$clone" -c protocol.file.allow=always fetch --no-tags "$repo" +HEAD:refs/heads/dogfood
        runner="$state/update-bootstrap/dogfood-wsl.sh"
        install -m 700 "$(dirname -- "$0")/dogfood-wsl.sh" "$runner.tmp"
        mv -T -- "$runner.tmp" "$runner"

        # Linked worktrees share a Git repository identity. Keep the old Toryo store
        # and let the normal start path register the replacement in its own store.
        if [[ $registered_repo != "$repo" ]]; then
            rm -f -- "$state/workspace-id"
            printf '%s\n' "$repo" > "$state/workspace-repository.tmp"
            mv -T -- "$state/workspace-repository.tmp" "$state/workspace-repository"
        fi
        ;;
    bootstrap-build)
        run_id="release-bootstrap-$$"
        wsl_worker=(bash "$state/update-bootstrap/dogfood-wsl.sh" --state "$state" --workspace "$repo" --local-workspace)
        "${wsl_worker[@]}" start "$run_id" &
        worker_pid=$!
        trap '"${wsl_worker[@]}" stop; wait "$worker_pid" || true' EXIT
        for ((attempt=0; attempt<300; attempt++)); do
            if ! kill -0 "$worker_pid" 2>/dev/null; then break; fi
            if jq -e --arg id "$run_id" '.run == $id' "$state/ready.json" >/dev/null 2>&1; then
                "$repo/scripts/self-update.sh" --wait
                exit
            fi
            sleep 0.2
        done
        echo 'The temporary WSL Toryo did not become ready.' >&2
        exit 1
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
    remote-client)
        remote="$windows_root/remote-client"
        if [[ ! -f $remote/linux-x64.tar.gz ]]; then
            install_state="$state/update-install/state.json"
            revision=$(jq -er '.current.client.revision' "$install_state")
            sequence=$(jq -er '.sequence' "$install_state")
            staging=$(mktemp -d "$state/remote-client.XXXXXXXX")
            archive=$(mktemp "$remote/linux-x64.XXXXXXXX")
            trap 'rm -rf -- "$staging"; rm -f -- "$archive"' EXIT
            install -m 755 "$state/update-install/versions/$revision/client/fuzukue-client" "$staging/fuzukue-client"
            env -u FUZUKUE_UPDATE_INSTALL "$staging/fuzukue-client" --initialize-client-update dogfood "$sequence" "$public"
            tar -czf "$archive" -C "$staging" fuzukue-client update-install
            mv -T -- "$archive" "$remote/linux-x64.tar.gz"
        fi
        ;;
    *)
        echo "Unknown setup action: $action" >&2
        exit 2
        ;;
esac
