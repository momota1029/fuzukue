#!/usr/bin/env bash
set -euo pipefail

script_dir=$(realpath -- "$(dirname -- "$0")")
case "$script_dir" in
    /workspace|/workspace/*)
        echo 'Self-update must run on the WSL host. A Toryo job cannot wait for another job in its own slot.' >&2
        exit 1
        ;;
esac
repo=$(git -C "$script_dir" rev-parse --show-toplevel)
config="$repo/target/self-update/dogfood.toml"
enrollment="$repo/target/self-update/enrolled-ref"
if [[ ! -f $config || ! -f $enrollment ]]; then
    echo 'Enroll this checkout with scripts/install-self-update-windows.ps1 first.' >&2
    exit 1
fi
recorded=$(<"$enrollment")
if [[ $(git -C "$repo" symbolic-ref -q HEAD || true) != "$recorded" ]]; then
    echo "The enrolled branch is ${recorded#refs/heads/}. Integrate the intended changes there before building." >&2
    exit 1
fi
dirty=$(git -C "$repo" status --porcelain --untracked-files=all)
if [[ -n $dirty ]]; then
    echo 'The enrolled checkout has uncommitted changes. Commit and verify them explicitly before building.' >&2
    printf '%s\n' "$dirty" >&2
    exit 1
fi
export PATH="$HOME/.cargo/bin:$PATH"
mkdir -p "$repo/target/self-update/tmp"
export TMPDIR="$repo/target/self-update/tmp" TMP="$repo/target/self-update/tmp" TEMP="$repo/target/self-update/tmp"
export CARGO_BUILD_JOBS=2
ulimit -n "$(ulimit -Hn)"
exec "$repo/target/self-update/bin/fuzukue-release" build "$config"
