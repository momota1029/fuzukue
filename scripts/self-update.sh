#!/usr/bin/env bash
set -euo pipefail

repo=$(git -C "$(dirname -- "$0")" rev-parse --show-toplevel)
config="$repo/target/self-update/dogfood.toml"
if [[ ! -f $config ]]; then
    echo 'Enroll this checkout with scripts/install-self-update-windows.ps1 first.' >&2
    exit 1
fi
export PATH="$HOME/.cargo/bin:$PATH"
mkdir -p "$repo/target/self-update/tmp"
export TMPDIR="$repo/target/self-update/tmp" TMP="$repo/target/self-update/tmp" TEMP="$repo/target/self-update/tmp"
export CARGO_BUILD_JOBS=2
ulimit -n "$(ulimit -Hn)"
exec "$repo/target/self-update/bin/fuzukue-release" build "$config"
