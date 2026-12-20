#!/usr/bin/env bash
set -euo pipefail

target=${FUZUKUE_WORKER_TARGET_DIR:-${CARGO_TARGET_DIR:-}}
if [[ -z $target ]]; then
    git_dir=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || :)
    repo=${git_dir%/.git}
    if [[ -z $repo || $git_dir == "$repo" ]]; then
        repo=$(cd -- "${BASH_SOURCE[0]%/*}/.." && pwd -P)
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
