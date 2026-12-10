#!/usr/bin/env bash
set -euo pipefail
umask 077
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

action=$1
repo=$2
state=$3
windows_root=$(wslpath -u "$4")
windows_repo=$(wslpath -u "$5")
local_dir="$repo/target/self-update"
tool="$local_dir/bin/fuzukue-release"
toryo="$state/update-bootstrap/toryo"
feed="$state/update-feed"
public="$state/keys/trusted-public-key"
[[ $state == /* && $state != *%* && $windows_root != *%* && $windows_repo != *%* ]]
[[ $(git -C "$repo" rev-parse --show-toplevel) == "$repo" ]]
[[ $(git -C "$windows_repo" rev-parse --show-toplevel) == "$windows_repo" ]]

lock_enrollment() {
    mkdir -p "$local_dir"
    exec 8>"$local_dir/enrollment.lock"
    flock -n 8 || { echo 'An enrollment is already in progress for this checkout.' >&2; return 1; }
}

write_enrollment() {
    python3 - "$repo" "$state" "$windows_root" "$windows_repo" "$port" <<'PYTHON'
import json
import sys
import tomllib
from pathlib import Path

repo, state, windows, windows_repo = map(Path, sys.argv[1:5])
config = {
    "repository": repo, "windows_repository": windows_repo, "feed": windows / "update-feed",
    "signing_key": state / "keys/signing.pk8",
    "build_management": state / "release-work",
    "windows_root": windows, "wsl_state": state,
}
supervise = {
    "install": state / "update-install", "state": state / "standalone",
    "address": f"127.0.0.1:{sys.argv[5]}",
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
    for key in ("feed", "signing_key", "build_management", "windows_root", "wsl_state"):
        if previous.get(key, intended[key]) != intended[key]:
            raise SystemExit("This checkout already uses a different self-update installation.")
save(destination, config)
save(state / "supervise.toml", supervise)
PYTHON
}

case "$action" in
    prepare)
        port=$6
        lock_enrollment
        export GIT_NO_REPLACE_OBJECTS=1 GIT_NO_LAZY_FETCH=1
        revision=${7:-}
        if [[ -n $revision ]]; then
            [[ $revision =~ ^[0-9a-f]{40}$ ]]
            remote=$(GIT_TERMINAL_PROMPT=0 git -C "$repo" ls-remote --exit-code origin refs/heads/main)
            if [[ $remote != "$revision"$'\t'refs/heads/main ]]; then
                echo 'The requested bootstrap SHA must equal origin main.' >&2
                exit 1
            fi
            if ! git -C "$repo" cat-file -e "$revision^{commit}"; then
                git -C "$repo" fetch --no-tags --no-write-fetch-head --no-recurse-submodules origin refs/heads/main
            fi
        else
            revision=$(git -C "$repo" rev-parse --verify 'refs/heads/main^{commit}')
        fi
        mkdir -p "$state/tmp" "$state/update-bootstrap" "$state/bin" "$local_dir/bin"
        export TMPDIR="$state/tmp" TMP="$state/tmp" TEMP="$state/tmp"
        export CARGO_TARGET_DIR="$state/release-work/cargo-target" CARGO_INCREMENTAL=0
        linux_revision=
        if [[ -f $local_dir/bootstrap-revision ]]; then
            linux_revision=$(<"$local_dir/bootstrap-revision")
        fi
        linux_policy=
        if [[ -n ${7:-} && -x $tool ]]; then
            linux_policy=$("$tool" publication-policy 2>/dev/null) || linux_policy=
        fi
        if [[ ! -x $tool || ! -x $toryo || ! -x $state/bin/toryo-server ]] ||
           [[ $linux_revision != "$revision" ]] ||
           [[ -n ${7:-} && $linux_policy != remote-main-paired-build-v1 ]]; then
            bootstrap=$(mktemp -d "$state/bootstrap-source.XXXXXXXX")
            trap 'rm -rf -- "$bootstrap"' EXIT
            git -C "$repo" archive "$revision" | tar -x -C "$bootstrap"
            FUZUKUE_CLIENT_BUILD_ID="$revision" cargo build --manifest-path "$bootstrap/Cargo.toml" --locked --offline --release -j2 \
                -p toryo-core --features developer-release --bin fuzukue-release --bin toryo --bin toryo-server
            rm -rf -- "$bootstrap"
            trap - EXIT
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

        install -m 600 "$repo/scripts/self-update-state.sh" "$state/update-bootstrap/self-update-state.sh"
        windows_bootstrap="$windows_root/update-bootstrap"
        windows_revision=
        if [[ -f $windows_bootstrap/revision ]]; then
            windows_revision=$(<"$windows_bootstrap/revision")
        fi
        windows_policy=
        if [[ -n ${7:-} && -f $windows_bootstrap/fuzukue-release.exe ]]; then
            windows_policy=$("$windows_bootstrap/fuzukue-release.exe" publication-policy 2>/dev/null | tr -d '\r') || windows_policy=
        fi
        if [[ ! -f $windows_bootstrap/fuzukue-release.exe || ! -f $windows_bootstrap/toryo.exe ||
              ! -f $windows_bootstrap/toryo-server.exe ]] ||
           [[ $windows_revision != "$revision" ]] ||
           [[ -n ${7:-} && $windows_policy != remote-main-paired-build-v1 ]]; then
            if ! git -C "$windows_repo" cat-file -e "$revision^{commit}"; then
                git -C "$windows_repo" -c protocol.file.allow=always fetch --no-tags --no-write-fetch-head \
                    --no-auto-maintenance --no-recurse-submodules "$repo" "$revision"
            fi
            git -C "$windows_repo" archive --format=tar "$revision" > "$windows_root/bootstrap-source.tar"
            printf '%s\n' "$revision" > "$windows_root/bootstrap-source.revision"
        fi
        ;;
    bootstrap-build)
        revision=${6:?Initial publication requires the full SHA of origin main}
        [[ $revision =~ ^[0-9a-f]{40}$ ]]
        run_id="release-bootstrap-$$"
        wsl_worker=(bash "$state/update-bootstrap/dogfood-wsl.sh" --state "$state" --workspace "$repo" --local-workspace)
        "${wsl_worker[@]}" start "$run_id" &
        worker_pid=$!
        trap '"${wsl_worker[@]}" stop; wait "$worker_pid" || true' EXIT
        for ((attempt=0; attempt<300; attempt++)); do
            if ! kill -0 "$worker_pid" 2>/dev/null; then break; fi
            if jq -e --arg id "$run_id" '.run == $id' "$state/ready.json" >/dev/null 2>&1; then
                "$repo/scripts/self-update.sh" --require-commit "$revision" --wait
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
            install_feed=$feed
            if [[ ! -f $feed/channels/dogfood/manifest.json ]]; then
                install_feed="$windows_root/update-feed"
            fi
            "$toryo" update init "$state/update-install" "$install_feed" "$public" dogfood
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
