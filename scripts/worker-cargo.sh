#!/usr/bin/env bash
set -euo pipefail

target=${FUZUKUE_WORKER_TARGET_DIR:-${CARGO_TARGET_DIR:-}}
if [[ -z $target ]]; then
    git_dir=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || :)
    repo=${git_dir%/.git}
    if [[ -z $repo || $git_dir == "$repo" ]]; then
        repo=$(cd -- "${BASH_SOURCE[0]%/*}/.." && pwd -P)
    fi
    if [[ $(uname -s) == Linux ]]; then
        candidates=()
        if [[ -n ${TORYO_MANAGEMENT_DIR:-} ]]; then
            candidates+=("$TORYO_MANAGEMENT_DIR")
        elif [[ -n ${XDG_STATE_HOME:-${HOME:-}} ]]; then
            state_parent=${XDG_STATE_HOME:-$HOME/.local/state}
            source "${BASH_SOURCE[0]%/*}/self-update-state.sh"
            state=$(resolve_self_update_state "$state_parent")
            if [[ -s $state/environment-management ]]; then
                candidates+=("$(<"$state/environment-management")")
            fi
            candidates+=("$state/toryo" "$state_parent/fuzukue-dogfood/toryo")
        fi
        for management in "${candidates[@]}"; do
            [[ -d $management ]] || continue
            key=$(realpath --zero -- "$repo" | tr -d '\000' | sha256sum)
            candidate=$management/build-cache/repo-${key%% *}
            # An explicit management root also works before Toryo starts.
            if [[ -d $candidate || -n ${TORYO_MANAGEMENT_DIR:-} ]]; then
                target=$candidate/target
                break
            fi
        done
    fi
    target=${target:-$repo/target/worker-shared}
fi
if [[ $target != /* ]]; then
    target=$PWD/$target
fi
if [[ -L $target ]]; then
    echo "worker-cargo needs a local target directory, without symlinks" >&2
    exit 2
fi
if [[ ${1:-} == --target-path ]]; then
    printf '%s\n' "$target"
    exit 0
fi

export CARGO_TARGET_DIR=$target CARGO_BUILD_BUILD_DIR=$target
exec cargo "$@"
